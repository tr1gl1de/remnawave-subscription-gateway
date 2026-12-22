//! Shared helpers for the management API, auth and console tests.
//!
//! PostgreSQL tests run only when `GATEWAY_TEST_DATABASE_URL` points at a migrated database
//! (`gateway migrate --force`); otherwise they print a note and pass, so `cargo test` stays green
//! offline. The auth state is a singleton, so tests that change it hold [`AUTH_LOCK`].

#![allow(dead_code)]

use std::sync::atomic::Ordering;
use std::time::Duration;

use app::clock::SystemClock;
use app::config::GatewayConfig;
use app::domain::DeviceKey;
use app::services::gateway::Gateway;
use app::storage::pg::Pg;
use laravel::Application;
use laravel::config::Env;

pub const DATABASE_ENV: &str = "GATEWAY_TEST_DATABASE_URL";

/// Serializes tests that change the auth singleton.
pub static AUTH_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub fn database_url(test: &str) -> Option<String> {
    let url = std::env::var(DATABASE_ENV).ok().filter(|u| !u.is_empty());
    if url.is_none() {
        eprintln!("note: {test} skipped: set {DATABASE_ENV} to a migrated PostgreSQL database");
    }
    url
}

pub fn pg(url: &str) -> Pg {
    Pg::connect_lazy(url, 5, Duration::from_secs(5)).expect("lazy pool")
}

/// A Pg on an address nothing listens on: every query fails fast.
pub fn dead_pg() -> Pg {
    Pg::connect_lazy(
        "postgres://gateway:gateway@127.0.0.1:1/gateway",
        1,
        Duration::from_millis(200),
    )
    .expect("lazy pool")
}

/// The test application, without storage settings (the Gateway is swapped in by each test).
pub fn application() -> Application {
    app::configure()
        .replace_env(Env::from_iter([("MANAGEMENT_PORT", "4021")]))
        .create()
}

/// A gateway around `pg`, marked ready unless `ready` is false.
pub fn gateway(pg: Option<Pg>, ready: bool) -> Gateway {
    let gw = Gateway::assemble(
        GatewayConfig::for_tests("http://127.0.0.1:9"),
        std::sync::Arc::new(SystemClock::default()),
        pg,
        None,
    );
    gw.readiness.schema_ready.store(ready, Ordering::Release);
    gw.readiness.settings_loaded.store(ready, Ordering::Release);
    gw
}

/// A random synthetic device.
pub fn key() -> DeviceKey {
    DeviceKey::new(
        format!("mt-{}", laravel::str::random(12)),
        format!("mt-device-{}", laravel::str::random(12)),
    )
}

pub fn identity(k: &DeviceKey) -> serde_json::Value {
    serde_json::json!({ "shortId": k.short_id, "hwid": k.hwid })
}

/// Remove the auth state, as on a fresh database.
pub async fn clear_auth(pg: &Pg) {
    laravel::db::query!(pg.connection(), "DELETE FROM management_auth")
        .statement()
        .await
        .expect("clear auth");
}

/// Every management route with a plausible body.
pub fn routes() -> Vec<(&'static str, &'static str)> {
    vec![
        ("GET", "/api/v1/health"),
        ("POST", "/api/v1/devices/block"),
        ("POST", "/api/v1/devices/unblock"),
        ("POST", "/api/v1/devices/check"),
        ("GET", "/api/v1/devices/blocked"),
        ("POST", "/api/v1/devices/block/bulk"),
        ("POST", "/api/v1/devices/unblock/bulk"),
        ("PATCH", "/api/v1/devices/blocked-response"),
        ("DELETE", "/api/v1/devices/blocked-response"),
        ("PUT", "/api/v1/subscriptions/access-policy"),
        ("GET", "/api/v1/subscriptions/access-policy"),
        ("DELETE", "/api/v1/subscriptions/access-policy"),
        ("GET", "/api/v1/subscriptions/access-attempts"),
        ("DELETE", "/api/v1/subscriptions/access-attempts"),
        ("GET", "/api/v1/settings/blocked-response"),
        ("PATCH", "/api/v1/settings/blocked-response"),
        ("POST", "/api/v1/settings/blocked-response/preview"),
        ("GET", "/api/v1/auth/token"),
        ("POST", "/api/v1/auth/token/rotate"),
        ("POST", "/api/v1/auth/token/revoke-previous"),
    ]
}
