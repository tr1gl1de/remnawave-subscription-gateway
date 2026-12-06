//! `token:*` console commands against real PostgreSQL, through the framework's command tester.
//! They resolve the same `Gateway` singleton the server uses, from `DATABASE_URL`.
//!
//! Needs `GATEWAY_TEST_DATABASE_URL`; skipped (with a note) otherwise.

mod management_support;

use app::auth::service::{self, Authentication, TokenSlot};
use laravel::config::Env;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use management_support::*;
use serde_json::Value;

fn app() -> Application {
    let url = std::env::var(DATABASE_ENV).unwrap_or_default();
    let mut env = vec![("MANAGEMENT_PORT", "4021".to_owned())];
    if !url.is_empty() {
        env.push(("DATABASE_URL", url));
        env.push(("DATABASE_TIMEOUT_MS", "5000".to_owned()));
    }
    app::configure()
        .replace_env(Env::from_iter(env.iter().map(|(k, v)| (*k, v.as_str()))))
        .create()
}

fn json_line(output: &str) -> Value {
    serde_json::from_str(output.trim()).expect("JSON output")
}

#[laravel::test(app = app)]
async fn token_commands_manage_the_lifecycle(app: Application) {
    let Some(url) = database_url("token_commands_manage_the_lifecycle") else {
        return;
    };
    let _guard = AUTH_LOCK.lock().await;
    let pg = pg(&url);
    clear_auth(&pg).await;

    let r = app.command("token:status --json").await;
    r.assert_successful();
    assert_eq!(json_line(r.output())["configured"], false);

    let r = app.command("token:create --json").await;
    r.assert_successful();
    let created = json_line(r.output());
    let first = created["token"].as_str().unwrap().to_owned();
    assert!(first.starts_with("rsgw_"));
    assert_eq!(
        service::authenticate(&pg, &first, Timestamp::now())
            .await
            .unwrap(),
        Authentication::Valid(TokenSlot::Current)
    );

    // A second create fails and changes nothing.
    let r = app.command("token:create").await;
    r.assert_exit_code(1)
        .assert_error_output_contains("already exists");
    assert_eq!(
        service::authenticate(&pg, &first, Timestamp::now())
            .await
            .unwrap(),
        Authentication::Valid(TokenSlot::Current)
    );

    // Status never prints a token.
    let r = app.command("token:status").await;
    r.assert_successful().assert_output_missing(&first);

    let r = app.command("token:rotate --grace-period 60 --json").await;
    r.assert_successful();
    let rotated = json_line(r.output());
    let second = rotated["token"].as_str().unwrap().to_owned();
    assert_eq!(rotated["hasPrevious"], true);
    assert_eq!(rotated["gracePeriodSeconds"], 60);
    assert_eq!(
        service::authenticate(&pg, &first, Timestamp::now())
            .await
            .unwrap(),
        Authentication::Valid(TokenSlot::Previous)
    );
    app.command("token:rotate --grace-period 86401")
        .await
        .assert_exit_code(1);

    let r = app.command("token:revoke-previous --json").await;
    r.assert_successful();
    assert_eq!(json_line(r.output())["hasPrevious"], false);
    assert_eq!(
        service::authenticate(&pg, &first, Timestamp::now())
            .await
            .unwrap(),
        Authentication::Invalid
    );

    // Reset needs confirmation: without --force (and no terminal) nothing changes.
    let version = service::status(&pg, Timestamp::now())
        .await
        .unwrap()
        .unwrap()
        .version;
    app.command("token:reset").await.assert_exit_code(1);
    app.command("token:reset")
        .expects_confirmation(
            "Revoke every management API token now and issue a new one?",
            false,
        )
        .await
        .assert_exit_code(1);
    assert_eq!(
        service::status(&pg, Timestamp::now())
            .await
            .unwrap()
            .unwrap()
            .version,
        version
    );
    let r = app.command("token:reset --force --json").await;
    r.assert_successful();
    let third = json_line(r.output())["token"].as_str().unwrap().to_owned();
    assert_eq!(
        service::authenticate(&pg, &second, Timestamp::now())
            .await
            .unwrap(),
        Authentication::Invalid
    );
    assert_eq!(
        service::authenticate(&pg, &third, Timestamp::now())
            .await
            .unwrap(),
        Authentication::Valid(TokenSlot::Current)
    );
    let r = app
        .command("token:reset")
        .expects_confirmation(
            "Revoke every management API token now and issue a new one?",
            true,
        )
        .await;
    r.assert_successful()
        .assert_error_output_contains("shown only once");
}
