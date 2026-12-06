//! `/healthz`, `/readyz` and `/metrics` on the management application.

use std::sync::atomic::Ordering;

use app::services::gateway::Gateway;
use laravel::config::Env;
use laravel::testing::prelude::*;

fn app_with(env: &[(&'static str, &'static str)]) -> Application {
    app::configure()
        .replace_env(Env::from_iter(env.iter().copied()))
        .create()
}

#[tokio::test]
async fn healthz_is_live_without_storage() {
    let app = app_with(&[]);
    app.get("/healthz")
        .await
        .assert_ok()
        .assert_see("ok")
        .assert_header_contains("cache-control", "no-store");
}

#[tokio::test]
async fn readyz_follows_the_subscription_listener_not_storage() {
    let app = app_with(&[(
        "DATABASE_URL",
        "postgres://gateway:secret-password@unreachable.invalid:5432/gateway",
    )]);
    let gw = app.resolve::<Gateway>().await;
    app.get("/readyz")
        .await
        .assert_status(503)
        .assert_json(json!({
            "ready": false,
            "subscriptionListener": false,
        }));

    gw.readiness
        .subscription_listening
        .store(true, Ordering::Release);
    let r = app.get("/readyz").await;
    let r = r.assert_ok().assert_json(json!({
        "ready": true,
        "upstreamConfigured": true,
        "schemaReady": false,
        "settingsLoaded": false,
        "epochAuthoritative": false,
        "managementReady": false,
        "failOpen": true,
        "databaseConfigured": true,
        "cacheConfigured": false,
        "dbCircuit": "closed",
        "cacheCircuit": "closed",
    }));
    let text = r.text();
    assert!(!text.contains("secret-password"), "{text}");
    assert!(!text.contains("unreachable.invalid"), "{text}");
}

#[tokio::test]
async fn metrics_render_counters_and_readiness_gauges() {
    let app = app_with(&[]);
    let gw = app.resolve::<Gateway>().await;
    gw.metrics.decisions_block.inc();
    gw.readiness.schema_ready.store(true, Ordering::Release);
    let r = app.get("/metrics").await;
    let r = r
        .assert_ok()
        .assert_header_contains("content-type", "text/plain");
    let text = r.text();
    assert!(text.contains("gateway_decisions_block_total 1"), "{text}");
    assert!(text.contains("gateway_schema_ready 1"), "{text}");
    assert!(text.contains("gateway_l1_entries 0"), "{text}");
    assert!(text.contains("gateway_db_circuit_state 0"), "{text}");
    for histogram in ["policy_lookup_seconds", "upstream_seconds"] {
        assert!(
            text.contains(&format!("# TYPE gateway_{histogram} histogram")),
            "{text}"
        );
        assert!(
            text.contains(&format!("gateway_{histogram}_bucket{{le=\"+Inf\"}} 0")),
            "{text}"
        );
    }
}

#[tokio::test]
async fn metrics_can_be_disabled() {
    let app = app_with(&[("METRICS_ENABLED", "false")]);
    app.get("/metrics").await.assert_status(404);
}

#[tokio::test]
async fn production_host_check_accepts_loopback_and_trusted_hosts() {
    use laravel::config::Env;
    use laravel::testing::prelude::*;
    let app = app::configure()
        .replace_env(Env::from_iter([
            ("APP_ENV", "production"),
            ("APP_URL", "http://localhost"),
            ("MANAGEMENT_TRUSTED_HOSTS", "gateway-api.example.com"),
        ]))
        .create();
    app.get("/healthz")
        .header("host", "127.0.0.1:3021")
        .await
        .assert_ok();
    app.get("/healthz")
        .header("host", "gateway-api.example.com")
        .await
        .assert_ok();
    app.get("/healthz")
        .header("host", "evil.example.net")
        .await
        .assert_status(400);
}
