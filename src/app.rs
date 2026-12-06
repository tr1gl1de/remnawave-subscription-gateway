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
            let loaded = crate::config::GatewayConfig::from_lookup(&|name| env.get::<String>(name));
            // The management listener uses the gateway's own defaults (3021, 127.0.0.1).
            if let Ok(gw) = &loaded {
                config.server.port = gw.management_port;
                config.server.host = gw.bind_host.clone();
            }
            config.set(crate::services::gateway::LoadedConfig(loaded));
            crate::openapi::configure(config);
        })
        .with_providers(|providers| {
            providers.add(crate::openapi::provider());
        })
        .with_errors(|errors, _| {
            // Framework errors under /api/v1 use the management error envelope.
            errors.respond(crate::http::framework_errors::respond);
        })
        .with_middleware(|middleware, config| {
            // Production rejects Host values other than APP_URL's. Loopback probes (/healthz,
            // /readyz, /metrics) and the configured API domain must pass.
            let mut hosts: Vec<String> = ["127.0.0.1", "localhost", "[::1]"]
                .map(String::from)
                .to_vec();
            if let Some(Ok(gw)) = config
                .get::<crate::services::gateway::LoadedConfig>()
                .map(|l| &l.0)
            {
                hosts.extend(gw.management_trusted_hosts.iter().cloned());
            }
            if let Ok(url) = laravel::http::client::reqwest::Url::parse(&config.app.url)
                && let Some(app_host) = url.host_str()
            {
                hosts.push(app_host.to_owned());
            }
            middleware.trust_hosts(hosts);
        })
        .with_routing(|routing, config| {
            routing
                .api(crate::routes::api::routes)
                .api_prefix("/api/v1")
                .routes(crate::routes::ops::routes);
            // The interactive docs are opt-in, never in production, and outside /api/v1.
            let requested = config
                .get::<crate::services::gateway::LoadedConfig>()
                .and_then(|l| l.0.as_ref().ok())
                .is_some_and(|gw| gw.openapi_ui_enabled);
            if crate::openapi::ui_enabled(requested, config) {
                routing.routes(crate::openapi::docs_routes);
            }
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
