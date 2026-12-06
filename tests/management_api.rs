//! HTTP contract tests of the management API (`/api/v1`) through the framework test client.
//!
//! Tests without PostgreSQL always run; the others need `GATEWAY_TEST_DATABASE_URL` (see
//! `management_support`). Tests here never change the auth state after the shared token is set,
//! so they may run in parallel; the token lifecycle lives in `management_auth.rs`.

mod management_support;

use std::sync::atomic::Ordering;

use app::auth::service;
use app::domain::DeviceKey;
use app::policy::{BlockSource, Decision, Outcome};
use app::storage::pg::Pg;
use laravel::http::Method;
use laravel::testing::prelude::*;
use management_support::*;
use serde_json::{Value, json};

fn app() -> Application {
    application()
}

/// The token every test in this binary uses, created once per process.
static TOKEN: tokio::sync::Mutex<Option<String>> = tokio::sync::Mutex::const_new(None);

async fn token(pg: &Pg) -> String {
    let mut guard = TOKEN.lock().await;
    if guard.is_none() {
        let issued = service::reset(pg, laravel::time::Timestamp::now())
            .await
            .expect("reset token");
        *guard = Some(issued.token);
    }
    guard.clone().unwrap()
}

/// A ready gateway on the test database and a valid token, or `None` when offline.
async fn setup(
    app: &Application,
    test: &str,
) -> Option<(std::sync::Arc<app::services::gateway::Gateway>, String)> {
    let url = database_url(test)?;
    let pg = pg(&url);
    let token = token(&pg).await;
    let gw = app.swap(gateway(Some(pg), true));
    Some((gw, token))
}

fn send(app: &Application, method: &str, path: &str) -> laravel::testing::TestRequest {
    app.request(method.parse::<Method>().unwrap(), path)
}

fn assert_error(response: &laravel::testing::TestResponse, status: u16, code: &str) {
    let body = response.json();
    assert_eq!(
        response.status().as_u16(),
        status,
        "{} -> {}",
        code,
        response.text()
    );
    assert_eq!(body["error"]["code"], code, "{}", response.text());
    assert!(body["error"]["message"].is_string());
}

// ---- without PostgreSQL -------------------------------------------------------------------

#[laravel::test(app = app)]
async fn every_route_requires_a_bearer_token(app: Application) {
    app.swap(gateway(None, true));
    for (method, path) in routes() {
        let r = send(&app, method, path).json(json!({})).await;
        assert_error(&r, 401, "unauthorized");
        r.assert_header("www-authenticate", "Bearer");
        let r = send(&app, method, path)
            .header("authorization", "Basic abc")
            .json(json!({}))
            .await;
        assert_error(&r, 401, "unauthorized");
    }
}

#[laravel::test(app = app)]
async fn without_storage_or_schema_management_is_unavailable(app: Application) {
    app.swap(gateway(None, true));
    for (method, path) in routes() {
        let r = send(&app, method, path)
            .token("x".repeat(40))
            .json(json!({}))
            .await;
        assert_error(&r, 503, "management_unavailable");
    }
    // Storage configured but the schema is not ready yet.
    app.swap(gateway(Some(dead_pg()), false));
    let r = app.get("/api/v1/health").token("x".repeat(40)).await;
    assert_error(&r, 503, "management_unavailable");
}

#[laravel::test(app = app)]
async fn unreachable_database_answers_503_on_every_route(app: Application) {
    app.swap(gateway(Some(dead_pg()), true));
    for (method, path) in routes() {
        let r = send(&app, method, path)
            .token("rsgw_anything-at-least-32-characters-long")
            .json(json!({"shortId": "synthetic123", "hwid": "synthetic-device-01"}))
            .await;
        assert_error(&r, 503, "storage_unavailable");
        assert!(!r.text().contains("127.0.0.1"), "leaks connection details");
    }
}

#[laravel::test(app = app)]
async fn unknown_routes_use_the_envelope(app: Application) {
    app.swap(gateway(None, true));
    let r = app.get("/api/v1/nope").await;
    assert_error(&r, 404, "route_not_found");
}

// ---- with PostgreSQL ----------------------------------------------------------------------

#[laravel::test(app = app)]
async fn wrong_tokens_are_rejected_on_every_route(app: Application) {
    let Some(_) = setup(&app, "wrong_tokens_are_rejected_on_every_route").await else {
        return;
    };
    for (method, path) in routes() {
        let r = send(&app, method, path)
            .token("rsgw_0000000000000000000000000000000000000000000000000000000000000000")
            .json(json!({}))
            .await;
        assert_error(&r, 401, "unauthorized");
    }
}

#[laravel::test(app = app)]
async fn health_is_sanitized(app: Application) {
    let Some((_, token)) = setup(&app, "health_is_sanitized").await else {
        return;
    };
    let r = app.get("/api/v1/health").token(&token).await;
    r.assert_ok()
        .assert_json(json!({"status": "ok", "schemaReady": true}));
    assert!(!r.text().contains(&token));
    assert!(!r.text().contains("postgres"));
}

#[laravel::test(app = app)]
async fn block_check_unblock_lifecycle(app: Application) {
    let Some((gw, token)) = setup(&app, "block_check_unblock_lifecycle").await else {
        return;
    };
    let k = key();
    let mut body = identity(&k);
    body["reason"] = json!("internal only");
    body["responseOverride"] = json!({"announce": {"text": "Device paused"}});
    let epoch_before = gw.pg.as_ref().unwrap().decision_epoch().await.unwrap();

    let r = app
        .post("/api/v1/devices/block")
        .token(&token)
        .json(&body)
        .await;
    r.assert_created().assert_json(json!({
        "shortId": k.short_id, "hwid": k.hwid, "blocked": true, "reason": "internal only",
        "expiresAt": null, "responseOverride": {"announce": {"text": "Device paused"}}, "version": 1
    }));
    assert!(r.json()["id"].is_string());
    assert!(gw.policy.epoch().get().unwrap() > epoch_before);
    // The hot path sees the block right away.
    assert!(matches!(
        gw.policy.decide(&k).await,
        Outcome::Decided(Decision::Block(_), _)
    ));

    // Idempotent: repeating updates (200) and bumps the row version.
    let r = app
        .post("/api/v1/devices/block")
        .token(&token)
        .json(&body)
        .await;
    r.assert_ok()
        .assert_json(json!({"blocked": true, "version": 2}));

    let r = app
        .post("/api/v1/devices/check")
        .token(&token)
        .json(identity(&k))
        .await;
    r.assert_ok()
        .assert_json(json!({"blocked": true, "version": 2}));

    let r = app
        .post("/api/v1/devices/unblock")
        .token(&token)
        .json(identity(&k))
        .await;
    r.assert_ok().assert_exact_json(json!({
        "shortId": k.short_id, "hwid": k.hwid, "blocked": false, "removed": true
    }));
    let r = app
        .post("/api/v1/devices/unblock")
        .token(&token)
        .json(identity(&k))
        .await;
    r.assert_ok()
        .assert_json(json!({"blocked": false, "removed": false}));
    let r = app
        .post("/api/v1/devices/check")
        .token(&token)
        .json(identity(&k))
        .await;
    r.assert_ok()
        .assert_exact_json(json!({"shortId": k.short_id, "hwid": k.hwid, "blocked": false}));
    assert!(matches!(
        gw.policy.decide(&k).await,
        Outcome::Decided(Decision::Allow, _)
    ));
}

#[laravel::test(app = app)]
async fn expiry_is_authoritative_and_validated(app: Application) {
    let Some((gw, token)) = setup(&app, "expiry_is_authoritative_and_validated").await else {
        return;
    };
    let k = key();
    let mut body = identity(&k);
    body["expiresAt"] = json!("2000-01-01T00:00:00Z");
    let r = app
        .post("/api/v1/devices/block")
        .token(&token)
        .json(&body)
        .await;
    assert_error(&r, 422, "validation_failed");
    r.assert_json(json!({"error": {"details": {"issues": [{"field": "expiresAt"}]}}}));

    // An expired row (written directly) is reported as not blocked.
    let pg = gw.pg.as_ref().unwrap();
    let mut tx = pg.begin().await.unwrap();
    let past = laravel::time::Timestamp::now() - laravel::time::SignedDuration::from_hours(1);
    Pg::upsert_block(
        &mut tx,
        &app::storage::pg::BlockInput {
            key: k.clone(),
            reason: None,
            expires_at: Some(past),
            response_override: None,
        },
        past - laravel::time::SignedDuration::from_hours(1),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let r = app
        .post("/api/v1/devices/check")
        .token(&token)
        .json(identity(&k))
        .await;
    r.assert_ok()
        .assert_json(json!({"blocked": false, "version": 1}));
    assert!(r.json()["expiresAt"].is_string());

    body["expiresAt"] = json!("2999-01-01T00:00:00+03:00");
    let r = app
        .post("/api/v1/devices/block")
        .token(&token)
        .json(&body)
        .await;
    r.assert_ok()
        .assert_json(json!({"blocked": true, "expiresAt": "2998-12-31T21:00:00Z"}));
    app.post("/api/v1/devices/unblock")
        .token(&token)
        .json(identity(&k))
        .await
        .assert_ok();
}

#[laravel::test(app = app)]
async fn invalid_requests_are_rejected_without_echoing_values(app: Application) {
    let Some((_, token)) =
        setup(&app, "invalid_requests_are_rejected_without_echoing_values").await
    else {
        return;
    };
    let r = app
        .post("/api/v1/devices/block")
        .token(&token)
        .header("content-type", "application/json")
        .body("{not json")
        .await;
    assert_error(&r, 400, "invalid_json");

    let r = app
        .post("/api/v1/devices/block")
        .token(&token)
        .json(json!({
            "shortId": "has/slash", "hwid": "secret value!", "reason": 5,
            "responseOverride": {"supportUrl": "http://insecure.example.com"}, "extra": true
        }))
        .await;
    assert_error(&r, 422, "validation_failed");
    let fields: Vec<String> = r.json()["error"]["details"]["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["field"].as_str().unwrap().to_owned())
        .collect();
    for f in ["extra", "shortId", "reason", "responseOverride.supportUrl"] {
        assert!(fields.contains(&f.to_owned()), "{fields:?}");
    }
    assert!(!r.text().contains("secret value"));
    assert!(!r.text().contains("insecure.example.com"));

    // Oversized override (> 16 KiB).
    let k = key();
    let mut body = identity(&k);
    body["responseOverride"] = json!({"placeholderHosts": vec!["x".repeat(120); 10], "announce": {"text": "x".repeat(200)}, "clients": {"incy": {"profileDescription": "y".repeat(200)}}});
    let big: String = "z".repeat(17 * 1024);
    body["responseOverride"]["clients"]["happ"] = json!({"infoText": big});
    let r = app
        .post("/api/v1/devices/block")
        .token(&token)
        .json(&body)
        .await;
    assert_error(&r, 422, "validation_failed");
}

#[laravel::test(app = app)]
async fn listing_is_cursor_paginated_and_filtered(app: Application) {
    let Some((_, token)) = setup(&app, "listing_is_cursor_paginated_and_filtered").await else {
        return;
    };
    let short_id = format!("ls-{}", laravel::str::random(10));
    let keys: Vec<DeviceKey> = (0..5)
        .map(|i| DeviceKey::new(&short_id, format!("list-device-{i:02}")))
        .collect();
    let items: Vec<Value> = keys.iter().map(identity).collect();
    app.post("/api/v1/devices/block/bulk")
        .token(&token)
        .json(json!({"items": items}))
        .await
        .assert_ok();

    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut path = format!("/api/v1/devices/blocked?limit=2&shortId={short_id}");
        if let Some(c) = &cursor {
            path.push_str(&format!("&cursor={c}"));
        }
        let r = app.get(&path).token(&token).await;
        r.assert_ok();
        let body = r.json();
        let page = body["items"].as_array().unwrap();
        assert!(page.len() <= 2);
        seen.extend(page.iter().map(|i| i["hwid"].as_str().unwrap().to_owned()));
        match body["nextCursor"].as_str() {
            Some(c) => cursor = Some(c.to_owned()),
            None => break,
        }
    }
    seen.sort();
    let expected: Vec<String> = keys.iter().map(|k| k.hwid.clone()).collect();
    assert_eq!(seen, expected);

    assert_error(
        &app.get("/api/v1/devices/blocked?cursor=garbage!")
            .token(&token)
            .await,
        400,
        "invalid_cursor",
    );
    assert_error(
        &app.get("/api/v1/devices/blocked?limit=101")
            .token(&token)
            .await,
        422,
        "validation_failed",
    );
    assert_error(
        &app.get("/api/v1/devices/blocked?limit=0")
            .token(&token)
            .await,
        422,
        "validation_failed",
    );
    app.post("/api/v1/devices/unblock/bulk")
        .token(&token)
        .json(json!({"items": items}))
        .await
        .assert_ok()
        .assert_json(json!({"removed": 5}));
}

#[laravel::test(app = app)]
async fn bulk_validation_failure_mutates_nothing(app: Application) {
    let Some((gw, token)) = setup(&app, "bulk_validation_failure_mutates_nothing").await else {
        return;
    };
    let pg = gw.pg.as_ref().unwrap();
    let (a, b) = (key(), key());
    let r = app
        .post("/api/v1/devices/block/bulk")
        .token(&token)
        .json(json!({"items": [identity(&a), {"shortId": b.short_id, "hwid": "bad"}]}))
        .await;
    assert_error(&r, 422, "validation_failed");
    r.assert_json(json!({"error": {"details": {"issues": [{"field": "items[1].hwid"}]}}}));
    assert!(pg.get_block(&a).await.unwrap().is_none());

    // Duplicates and size limits.
    let r = app
        .post("/api/v1/devices/block/bulk")
        .token(&token)
        .json(json!({"items": [identity(&a), identity(&a)]}))
        .await;
    assert_error(&r, 422, "validation_failed");
    assert!(pg.get_block(&a).await.unwrap().is_none());
    let many: Vec<Value> = (0..101).map(|_| identity(&key())).collect();
    assert_error(
        &app.post("/api/v1/devices/block/bulk")
            .token(&token)
            .json(json!({"items": many}))
            .await,
        422,
        "validation_failed",
    );
    assert_error(
        &app.post("/api/v1/devices/unblock/bulk")
            .token(&token)
            .json(json!({"items": []}))
            .await,
        422,
        "validation_failed",
    );

    // A valid batch commits atomically with one epoch bump.
    let before = pg.decision_epoch().await.unwrap();
    let r = app
        .post("/api/v1/devices/block/bulk")
        .token(&token)
        .json(json!({"items": [identity(&a), identity(&b)]}))
        .await;
    r.assert_ok().assert_json(
        json!({"created": 2, "updated": 0, "items": [{"hwid": a.hwid}, {"hwid": b.hwid}]}),
    );
    assert!(pg.decision_epoch().await.unwrap() > before);
    assert!(pg.get_block(&a).await.unwrap().is_some());
    let r = app
        .post("/api/v1/devices/unblock/bulk")
        .token(&token)
        .json(json!({"items": [identity(&a), identity(&b), identity(&key())]}))
        .await;
    r.assert_ok().assert_json(json!({"removed": 2}));
    assert!(pg.get_block(&b).await.unwrap().is_none());
}

#[laravel::test(app = app)]
async fn concurrent_block_and_unblock_end_consistent(app: Application) {
    let Some((gw, token)) = setup(&app, "concurrent_block_and_unblock_end_consistent").await else {
        return;
    };
    let k = key();
    let mut tasks = tokio::task::JoinSet::new();
    for i in 0..20 {
        let request = if i % 2 == 0 {
            app.post("/api/v1/devices/block")
        } else {
            app.post("/api/v1/devices/unblock")
        }
        .token(&token)
        .json(identity(&k));
        tasks.spawn(async move { request.await.status().as_u16() });
    }
    while let Some(status) = tasks.join_next().await {
        assert!(matches!(status.unwrap(), 200 | 201));
    }
    let pg = gw.pg.as_ref().unwrap();
    let stored = pg.get_block(&k).await.unwrap().is_some();
    let r = app
        .post("/api/v1/devices/check")
        .token(&token)
        .json(identity(&k))
        .await;
    assert_eq!(r.json()["blocked"], json!(stored));
    // The in-process decision agrees with PostgreSQL after the last commit.
    let decided = matches!(
        gw.policy.decide(&k).await,
        Outcome::Decided(Decision::Block(_), _)
    );
    assert_eq!(decided, stored);
    assert!(gw.policy.epoch().get().unwrap() <= pg.decision_epoch().await.unwrap());
    app.post("/api/v1/devices/unblock")
        .token(&token)
        .json(identity(&k))
        .await
        .assert_ok();
}

#[laravel::test]
async fn concurrent_mutations_get_distinct_increasing_epochs() {
    let Some(url) = database_url("concurrent_mutations_get_distinct_increasing_epochs") else {
        return;
    };
    let pg = pg(&url);
    let k = key();
    let mut tasks = tokio::task::JoinSet::new();
    for i in 0..10 {
        let (pg, k) = (pg.clone(), k.clone());
        tasks.spawn(async move {
            let mut tx = pg.begin().await.unwrap();
            let epoch = Pg::bump_epoch(&mut tx).await.unwrap();
            if i % 2 == 0 {
                let input = app::storage::pg::BlockInput {
                    key: k,
                    reason: None,
                    expires_at: None,
                    response_override: None,
                };
                Pg::upsert_block(&mut tx, &input, laravel::time::Timestamp::now())
                    .await
                    .unwrap();
            } else {
                Pg::delete_block(&mut tx, &k).await.unwrap();
            }
            tx.commit().await.unwrap();
            epoch
        });
    }
    let mut epochs = Vec::new();
    while let Some(e) = tasks.join_next().await {
        epochs.push(e.unwrap());
    }
    let n = epochs.len();
    epochs.sort_unstable();
    epochs.dedup();
    assert_eq!(epochs.len(), n, "every commit got its own epoch");
    let mut tx = pg.begin().await.unwrap();
    Pg::delete_block(&mut tx, &k).await.unwrap();
    tx.commit().await.unwrap();
}

#[laravel::test(app = app)]
async fn device_overrides_merge_and_reset(app: Application) {
    let Some((_, token)) = setup(&app, "device_overrides_merge_and_reset").await else {
        return;
    };
    let k = key();
    let mut patch = identity(&k);
    patch["responseOverride"] = json!({"announce": {"text": "Paused"}});
    let r = app
        .patch("/api/v1/devices/blocked-response")
        .token(&token)
        .json(&patch)
        .await;
    assert_error(&r, 404, "block_not_found");
    let r = app
        .delete("/api/v1/devices/blocked-response")
        .token(&token)
        .json(identity(&k))
        .await;
    assert_error(&r, 404, "block_not_found");

    let mut block = identity(&k);
    block["responseOverride"] = json!({"supportUrl": "https://support.example.com"});
    app.post("/api/v1/devices/block")
        .token(&token)
        .json(&block)
        .await
        .assert_created();

    let r = app
        .patch("/api/v1/devices/blocked-response")
        .token(&token)
        .json(&patch)
        .await;
    r.assert_ok().assert_json(json!({"responseOverride": {
        "supportUrl": "https://support.example.com", "announce": {"text": "Paused"}
    }}));
    patch["responseOverride"] = json!({"supportUrl": null});
    let r = app
        .patch("/api/v1/devices/blocked-response")
        .token(&token)
        .json(&patch)
        .await;
    r.assert_ok()
        .assert_json(json!({"responseOverride": {"supportUrl": null}}));
    patch["responseOverride"] = json!({"supportUrl": "ftp://nope"});
    let r = app
        .patch("/api/v1/devices/blocked-response")
        .token(&token)
        .json(&patch)
        .await;
    assert_error(&r, 422, "validation_failed");

    // DELETE carries a JSON identity body.
    let r = app
        .delete("/api/v1/devices/blocked-response")
        .token(&token)
        .json(identity(&k))
        .await;
    r.assert_ok()
        .assert_json(json!({"blocked": true, "responseOverride": null}));
    app.post("/api/v1/devices/unblock")
        .token(&token)
        .json(identity(&k))
        .await
        .assert_ok();
}

#[laravel::test(app = app)]
async fn settings_are_versioned_previewed_and_installed(app: Application) {
    let Some((gw, token)) = setup(&app, "settings_are_versioned_previewed_and_installed").await
    else {
        return;
    };
    let r = app
        .get("/api/v1/settings/blocked-response")
        .token(&token)
        .await;
    r.assert_ok();
    let version = r.json()["version"].as_i64().unwrap();
    r.assert_header("etag", &format!("\"{version}\""));
    let layer = r.json()["layer"].clone();

    // Preview renders a candidate without persisting it.
    let r = app
        .post("/api/v1/settings/blocked-response/preview")
        .token(&token)
        .json(json!({"patch": {"placeholderHosts": ["Preview only"]}, "format": "raw", "client": "happ"}))
        .await;
    r.assert_ok()
        .assert_json(json!({"format": "raw", "client": "happ", "baseVersion": version}));
    assert!(
        r.json()["body"]
            .as_str()
            .unwrap()
            .contains("Preview%20only")
    );
    assert!(
        r.json()["headers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["name"] == "content-type")
    );
    let r = app
        .post("/api/v1/settings/blocked-response/preview")
        .token(&token)
        .json(json!({"format": "jpeg"}))
        .await;
    assert_error(&r, 422, "validation_failed");
    let r = app
        .get("/api/v1/settings/blocked-response")
        .token(&token)
        .await;
    r.assert_ok()
        .assert_json(json!({"version": version, "layer": layer}));

    // Invalid patches change nothing.
    let r = app
        .patch("/api/v1/settings/blocked-response")
        .token(&token)
        .json(json!({"supportUrl": "http://insecure.example.com"}))
        .await;
    assert_error(&r, 422, "validation_failed");

    // If-Match: the matching version wins, a stale one conflicts.
    let text = format!("Blocked {}", laravel::str::random(6));
    let r = app
        .patch("/api/v1/settings/blocked-response")
        .token(&token)
        .header("if-match", format!("\"{version}\""))
        .json(json!({"announce": {"text": text}}))
        .await;
    r.assert_ok()
        .assert_json(json!({"version": version + 1, "effective": {"announce": {"text": text}}}));
    assert_eq!(gw.settings.load().version, version + 1);
    assert_eq!(gw.settings.load().effective.announce.text, text);
    let r = app
        .patch("/api/v1/settings/blocked-response")
        .token(&token)
        .header("if-match", format!("\"{version}\""))
        .json(json!({"announce": {"text": "lost update"}}))
        .await;
    assert_error(&r, 409, "version_conflict");
    r.assert_json(json!({"error": {"details": {"currentVersion": version + 1}}}));
    assert_error(
        &app.patch("/api/v1/settings/blocked-response")
            .token(&token)
            .header("if-match", "soon")
            .json(json!({}))
            .await,
        400,
        "invalid_if_match",
    );

    // Concurrent writers with the same If-Match: exactly one succeeds.
    let mut tasks = tokio::task::JoinSet::new();
    for i in 0..5 {
        let request = app
            .patch("/api/v1/settings/blocked-response")
            .token(&token)
            .header("if-match", format!("\"{}\"", version + 1))
            .json(json!({"announce": {"text": format!("Writer {i}")}}));
        tasks.spawn(async move { request.await.status().as_u16() });
    }
    let mut statuses = Vec::new();
    while let Some(s) = tasks.join_next().await {
        statuses.push(s.unwrap());
    }
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 409, 409, 409, 409]);
    // Null on a required field re-inherits the default.
    app.patch("/api/v1/settings/blocked-response")
        .token(&token)
        .json(json!({"announce": {"text": null}}))
        .await
        .assert_ok();
    assert!(gw.readiness.settings_loaded.load(Ordering::Acquire));
}
