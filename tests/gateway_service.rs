//! The `Gateway` singleton resolves from the container with and without storage settings.

use laravel::config::Env;

#[tokio::test]
async fn gateway_resolves_without_storage() {
    let app = app::configure()
        .replace_env(Env::from_iter([("MANAGEMENT_PORT", "4021")]))
        .create();
    let gw = app.resolve::<app::services::gateway::Gateway>().await;
    assert!(gw.pg.is_none());
    assert!(gw.valkey.is_none());
    assert!(gw.config.fail_open);
}

#[tokio::test]
async fn gateway_resolves_lazily_with_storage_urls() {
    let app = app::configure()
        .replace_env(Env::from_iter([
            (
                "DATABASE_URL",
                "postgres://gateway:gateway@unreachable.invalid:5432/gateway",
            ),
            ("REDIS_URL", "redis://unreachable.invalid:6379"),
        ]))
        .create();
    let gw = app.resolve::<app::services::gateway::Gateway>().await;
    assert!(gw.pg.is_some());
    assert!(gw.valkey.is_some());
}

#[test]
fn invalid_env_is_reported() {
    let app = app::configure()
        .replace_env(Env::from_iter([("FAIL_OPEN_ENABLED", "maybe")]))
        .create();
    let loaded = app
        .config()
        .get::<app::services::gateway::LoadedConfig>()
        .cloned()
        .unwrap();
    let err = loaded.0.unwrap_err();
    assert!(err.to_string().contains("FAIL_OPEN_ENABLED"));
}
