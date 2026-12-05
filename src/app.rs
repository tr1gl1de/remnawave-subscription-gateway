//! Laravel application: management API (port MANAGEMENT_PORT), migrations and console commands.
//!
//! The framework's `database` and `redis` sections get the gateway's pool size and timeouts from
//! the configuration files in `src/config/`.

use laravel::Application;
use laravel::foundation::ApplicationBuilder;

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_config(|config, env| {
            config.set(crate::services::gateway::LoadedConfig(
                crate::config::GatewayConfig::from_lookup(&|name| env.get::<String>(name)),
            ));
            if let Some(p) = env.get::<u16>("MANAGEMENT_PORT") {
                config.server.port = p;
            }
            if let Some(h) = env.get::<String>("BIND_HOST") {
                config.server.host = h;
            }
        })
        .with_routing(|routing, _| {
            routing
                .api(crate::routes::api::routes)
                .api_prefix("/api/v1")
                .routes(crate::routes::ops::routes);
        })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use laravel::config::Env;
    use laravel::config::redis::Source;

    use super::*;

    fn source_url(source: &Source) -> &str {
        match source {
            Source::Url(url) => url,
            _ => panic!("expected a URL source"),
        }
    }

    #[test]
    fn framework_connections_use_the_gateway_pool_and_timeouts() {
        let app = configure()
            .replace_env(Env::from_iter([
                ("DATABASE_URL", "postgres://gateway:gateway@db:5432/gateway"),
                ("DATABASE_TIMEOUT_MS", "250"),
                ("DATABASE_MAX_CONNECTIONS", "7"),
                ("REDIS_URL", "valkey://cache:6379"),
                ("VALKEY_TIMEOUT_MS", "80"),
                ("MANAGEMENT_PORT", "4021"),
            ]))
            .create();
        let config = app.config();
        assert_eq!(config.server.port, 4021);
        let db = &config.database.connections[&config.database.default];
        assert_eq!(db.max_connections, 7);
        assert_eq!(*db.acquire_timeout, Duration::from_millis(250));
        let redis = &config.redis.connections["default"];
        assert_eq!(source_url(&redis.source), "redis://cache:6379");
        assert_eq!(*redis.connect_timeout, Duration::from_millis(800));
        assert_eq!(
            redis.response_timeout.map(|t| *t),
            Some(Duration::from_millis(80))
        );
    }

    #[test]
    fn without_storage_settings_framework_defaults_stay() {
        let app = configure()
            .replace_env(Env::from_iter([("MANAGEMENT_PORT", "4021")]))
            .create();
        let config = app.config();
        assert!(config.database.connections.is_empty());
        let redis = &config.redis.connections["default"];
        assert_eq!(*redis.response_timeout.unwrap(), Duration::from_secs(5));
    }
}
