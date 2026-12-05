//! The framework's `database` section, with the gateway's pool size and acquire timeout.
//!
//! One pool serves the subscription hot path, the management API and migrations, as the
//! architecture's "PG 200ms inclusive acquisition, pool 5" knobs describe.

use laravel::config::database::Database;
use laravel::config::{self, Env};

use super::GatewayConfig;

#[config::section]
fn database(env: &Env) -> Database {
    let mut database = Database::from_env(env);
    // Invalid gateway settings are reported by `GatewayConfig::from_env` at startup; here they
    // only leave the framework's defaults in place.
    if let Ok(gateway) = GatewayConfig::from_lookup(&|name| env.get::<String>(name)) {
        apply(&mut database, &gateway);
    }
    database
}

pub(super) fn apply(database: &mut Database, gateway: &GatewayConfig) {
    let default = database.default.clone();
    if let Some(connection) = database.connections.get_mut(&default) {
        connection.max_connections = gateway.database_max_connections;
        connection.acquire_timeout = gateway.database_timeout.into();
    }
}
