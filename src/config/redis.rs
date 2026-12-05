//! The framework's `redis` section, with the gateway's Valkey URL scheme and timeouts.

use laravel::config::redis::{Redis, Source};
use laravel::config::{self, Env};

use super::GatewayConfig;

#[config::section]
fn redis(env: &Env) -> Redis {
    let mut redis = Redis::from_env(env);
    if let Ok(gateway) = GatewayConfig::from_lookup(&|name| env.get::<String>(name)) {
        apply(&mut redis, &gateway);
    }
    redis
}

pub(super) fn apply(redis: &mut Redis, gateway: &GatewayConfig) {
    if gateway.redis_url.is_none() {
        return;
    }
    for connection in redis.connections.values_mut() {
        if let Source::Url(url) = &mut connection.source {
            *url = crate::storage::valkey::normalize_url(url);
        }
        let fresh = crate::storage::valkey::connection_config("redis://", gateway.valkey_timeout);
        connection.connect_timeout = fresh.connect_timeout;
        connection.response_timeout = fresh.response_timeout;
    }
}
