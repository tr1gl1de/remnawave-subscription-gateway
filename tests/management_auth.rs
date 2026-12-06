//! Management token lifecycle against real PostgreSQL: bootstrap, rotation, grace, revocation,
//! reset and their concurrency, through the service and through the HTTP API.
//!
//! Every test changes the auth singleton, so each holds `AUTH_LOCK`. Needs
//! `GATEWAY_TEST_DATABASE_URL`; skipped (with a note) otherwise.

mod management_support;

use std::sync::Arc;

use app::auth::service::{self, Actor, AuthError, Authentication, BootstrapOutcome, TokenSlot};
use app::auth::token;
use app::storage::pg::Pg;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use management_support::*;
use serde_json::json;

fn app() -> Application {
    application()
}

async fn slot(pg: &Pg, token: &str) -> Authentication {
    service::authenticate(pg, token, Timestamp::now())
        .await
        .unwrap()
}

#[laravel::test]
async fn bootstrap_initialises_only_absent_state_and_never_resurrects() {
    let Some(url) = database_url("bootstrap_initialises_only_absent_state_and_never_resurrects")
    else {
        return;
    };
    let _guard = AUTH_LOCK.lock().await;
    let pg = pg(&url);
    clear_auth(&pg).await;
    let env_token = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    assert_eq!(
        service::bootstrap_from_env(&pg, None, Timestamp::now())
            .await
            .unwrap(),
        BootstrapOutcome::NotConfigured
    );
    assert_eq!(slot(&pg, env_token).await, Authentication::NotConfigured);
    assert_eq!(
        service::bootstrap_from_env(&pg, Some(env_token), Timestamp::now())
            .await
            .unwrap(),
        BootstrapOutcome::Initialised
    );
    assert_eq!(
        slot(&pg, env_token).await,
        Authentication::Valid(TokenSlot::Current)
    );

    // Rotate (immediate), then restart with the same ENV: the old token stays dead.
    let env_hash = token::hash(env_token);
    let rotated = service::rotate(&pg, Actor::Token(&env_hash), 0, Timestamp::now())
        .await
        .unwrap();
    assert_eq!(
        service::bootstrap_from_env(&pg, Some(env_token), Timestamp::now())
            .await
            .unwrap(),
        BootstrapOutcome::IgnoredExistingState
    );
    assert_eq!(slot(&pg, env_token).await, Authentication::Invalid);
    assert_eq!(
        slot(&pg, &rotated.token).await,
        Authentication::Valid(TokenSlot::Current)
    );

    // Reset, then restart with the ENV again: still ignored.
    let reset = service::reset(&pg, Timestamp::now()).await.unwrap();
    assert_eq!(
        service::bootstrap_from_env(&pg, Some(env_token), Timestamp::now())
            .await
            .unwrap(),
        BootstrapOutcome::IgnoredExistingState
    );
    assert_eq!(slot(&pg, env_token).await, Authentication::Invalid);
    assert_eq!(slot(&pg, &rotated.token).await, Authentication::Invalid);
    assert_eq!(
        slot(&pg, &reset.token).await,
        Authentication::Valid(TokenSlot::Current)
    );

    // create refuses existing state.
    assert!(matches!(
        service::create(&pg, Timestamp::now()).await,
        Err(AuthError::AlreadyExists)
    ));
}

#[laravel::test]
async fn concurrent_rotations_serialize() {
    let Some(url) = database_url("concurrent_rotations_serialize") else {
        return;
    };
    let _guard = AUTH_LOCK.lock().await;
    let pg = pg(&url);
    let start = service::reset(&pg, Timestamp::now()).await.unwrap();
    let digest = Arc::new(token::hash(&start.token));

    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let (pg, digest) = (pg.clone(), Arc::clone(&digest));
        tasks.spawn(async move {
            service::rotate(&pg, Actor::Token(&digest), 600, Timestamp::now()).await
        });
    }
    let mut winners = Vec::new();
    while let Some(r) = tasks.join_next().await {
        match r.unwrap() {
            Ok(issued) => winners.push(issued.token),
            Err(AuthError::CurrentTokenRequired) => {}
            Err(e) => panic!("unexpected error {e:?}"),
        }
    }
    assert_eq!(winners.len(), 1, "exactly one rotation per current token");
    // At most current + previous are valid.
    assert_eq!(
        slot(&pg, &winners[0]).await,
        Authentication::Valid(TokenSlot::Current)
    );
    assert_eq!(
        slot(&pg, &start.token).await,
        Authentication::Valid(TokenSlot::Previous)
    );
    let meta = service::status(&pg, Timestamp::now())
        .await
        .unwrap()
        .unwrap();
    assert!(meta.has_previous);
    assert_eq!(meta.version, start.metadata.version + 1);

    // The previous token can't rotate or revoke.
    assert!(matches!(
        service::rotate(&pg, Actor::Token(&digest), 0, Timestamp::now()).await,
        Err(AuthError::CurrentTokenRequired)
    ));
    assert!(matches!(
        service::revoke_previous(&pg, Actor::Token(&digest), Timestamp::now()).await,
        Err(AuthError::CurrentTokenRequired)
    ));

    // A rotation with grace 0 revokes the old token immediately.
    let current = token::hash(&winners[0]);
    let next = service::rotate(&pg, Actor::Token(&current), 0, Timestamp::now())
        .await
        .unwrap();
    assert_eq!(slot(&pg, &winners[0]).await, Authentication::Invalid);
    assert_eq!(slot(&pg, &start.token).await, Authentication::Invalid);
    assert!(!next.metadata.has_previous);
    assert!(matches!(
        service::rotate(&pg, Actor::Token(&current), 0, Timestamp::now()).await,
        Err(AuthError::InvalidToken)
    ));
}

#[laravel::test]
async fn grace_period_expires() {
    let Some(url) = database_url("grace_period_expires") else {
        return;
    };
    let _guard = AUTH_LOCK.lock().await;
    let pg = pg(&url);
    let start = service::reset(&pg, Timestamp::now()).await.unwrap();
    let rotated = service::rotate(&pg, Actor::Cli, 60, Timestamp::now())
        .await
        .unwrap();
    let later = Timestamp::now() + laravel::time::SignedDuration::from_secs(61);
    assert_eq!(
        service::authenticate(&pg, &start.token, later)
            .await
            .unwrap(),
        Authentication::Invalid
    );
    assert_eq!(
        service::authenticate(&pg, &rotated.token, later)
            .await
            .unwrap(),
        Authentication::Valid(TokenSlot::Current)
    );
    assert!(matches!(
        service::rotate(&pg, Actor::Cli, 86_401, Timestamp::now()).await,
        Err(AuthError::InvalidGracePeriod)
    ));
}

#[laravel::test(app = app)]
async fn api_rotation_revocation_and_reset(app: Application) {
    let Some(url) = database_url("api_rotation_revocation_and_reset") else {
        return;
    };
    let _guard = AUTH_LOCK.lock().await;
    let pg = pg(&url);
    app.swap(gateway(Some(pg.clone()), true));
    let first = service::reset(&pg, Timestamp::now()).await.unwrap().token;

    app.get("/api/v1/auth/token")
        .token(&first)
        .await
        .assert_ok()
        .assert_json(
            json!({"hasPrevious": false, "previousExpiresAt": null, "callerSlot": "current"}),
        )
        .assert_json_missing_path("token");

    for bad in [
        json!({"gracePeriodSeconds": 86_401}),
        json!({"gracePeriodSeconds": "1"}),
        json!({"gracePeriodSeconds": -1}),
        json!({"other": 1}),
    ] {
        app.post("/api/v1/auth/token/rotate")
            .token(&first)
            .json(bad)
            .await
            .assert_unprocessable();
    }

    // Rotation with the default grace period (empty body).
    let r = app.post("/api/v1/auth/token/rotate").token(&first).await;
    r.assert_ok()
        .assert_header_contains("cache-control", "no-store")
        .assert_json(json!({"gracePeriodSeconds": 3600, "hasPrevious": true}));
    let second = r.json()["token"].as_str().unwrap().to_owned();
    assert!(second.starts_with("rsgw_") && second.len() == 69);
    assert!(r.json()["previousExpiresAt"].is_string());

    // The previous token may still manage, but not rotate or revoke.
    app.get("/api/v1/auth/token")
        .token(&first)
        .await
        .assert_ok()
        .assert_json(json!({"callerSlot": "previous", "hasPrevious": true}));
    app.post("/api/v1/devices/check")
        .token(&first)
        .json(identity(&key()))
        .await
        .assert_ok();
    for path in [
        "/api/v1/auth/token/rotate",
        "/api/v1/auth/token/revoke-previous",
    ] {
        let r = app.post(path).token(&first).await;
        r.assert_forbidden()
            .assert_json(json!({"error": {"code": "current_token_required"}}));
    }

    // Revoke the previous token: it stops working at once.
    app.post("/api/v1/auth/token/revoke-previous")
        .token(&second)
        .await
        .assert_ok()
        .assert_json(json!({"hasPrevious": false}));
    app.get("/api/v1/auth/token")
        .token(&first)
        .await
        .assert_unauthorized();

    // Concurrent API rotations with the same current token: exactly one succeeds.
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..5 {
        let request = app
            .post("/api/v1/auth/token/rotate")
            .token(&second)
            .json(json!({"gracePeriodSeconds": 0}));
        tasks.spawn(async move { request.await.status().as_u16() });
    }
    let mut statuses = Vec::new();
    while let Some(s) = tasks.join_next().await {
        statuses.push(s.unwrap());
    }
    statuses.sort_unstable();
    assert_eq!(
        statuses.iter().filter(|s| **s == 200).count(),
        1,
        "{statuses:?}"
    );
    assert!(
        statuses.iter().all(|s| matches!(s, 200 | 401 | 403)),
        "{statuses:?}"
    );
    app.get("/api/v1/auth/token")
        .token(&second)
        .await
        .assert_unauthorized();

    // A CLI reset invalidates every API token for the next request.
    let current = service::status(&pg, Timestamp::now())
        .await
        .unwrap()
        .unwrap();
    assert!(!current.has_previous);
    let reset = service::reset(&pg, Timestamp::now()).await.unwrap().token;
    app.get("/api/v1/auth/token")
        .token(&second)
        .await
        .assert_unauthorized();
    app.get("/api/v1/auth/token")
        .token(&reset)
        .await
        .assert_ok();

    // No auth state at all: 401, management disabled.
    clear_auth(&pg).await;
    app.get("/api/v1/auth/token")
        .token(&reset)
        .await
        .assert_unauthorized();
    service::reset(&pg, Timestamp::now()).await.unwrap();
}
