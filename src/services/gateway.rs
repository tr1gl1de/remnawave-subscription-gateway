//! The shared gateway state used by both listeners and the console commands.
//!
//! CONTRACT (coordinator-owned): management handlers take `Inject<Gateway>`; the subscription
//! listener resolves the same instance once with `app.resolve::<Gateway>()`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use laravel::container::singleton;
use laravel::db::DatabaseManager;
use laravel::prelude::*;
use laravel::redis::RedisManager;

use crate::attempts::{AttemptJournal, QUEUE_CAPACITY};
use crate::clock::{Clock, SystemClock};
use crate::config::{ConfigErrors, GatewayConfig};
use crate::metrics::Metrics;
use crate::policy::{BlockSource, DecisionCache, PolicyEngine, PolicySettings};
use crate::proxy::Upstream;
use crate::render::Resolver;
use crate::settings::snapshot::SettingsStore;
use crate::storage::pg::Pg;
use crate::storage::valkey::Valkey;

/// The parsed gateway configuration, stored in the framework config by `src/app.rs`.
#[derive(Clone)]
pub struct LoadedConfig(pub Result<GatewayConfig, ConfigErrors>);

/// Background-initialisation state. The management API is only served when `management_ready`.
#[derive(Debug, Default)]
pub struct Readiness {
    /// PostgreSQL reachable and every gateway table present.
    pub schema_ready: AtomicBool,
    /// Global settings loaded from PostgreSQL (built-in defaults until then).
    pub settings_loaded: AtomicBool,
    /// The decision epoch was confirmed by PostgreSQL.
    pub epoch_authoritative: AtomicBool,
    /// The subscription listener is bound and serving. Added by G12: `/readyz` on the management
    /// listener reports proxy capability, which only the process that bound the subscription
    /// port knows.
    pub subscription_listening: AtomicBool,
}

impl Readiness {
    pub fn management_ready(&self) -> bool {
        self.schema_ready.load(Ordering::Acquire) && self.settings_loaded.load(Ordering::Acquire)
    }
}

pub struct Gateway {
    pub config: Arc<GatewayConfig>,
    pub clock: Arc<dyn Clock>,
    pub metrics: Arc<Metrics>,
    /// `None` when `DATABASE_URL` is unset: management stays unavailable, decisions are unknown.
    pub pg: Option<Pg>,
    /// `None` when `REDIS_URL` is unset: L2 is skipped.
    pub valkey: Option<Arc<Valkey>>,
    pub policy: Arc<PolicyEngine>,
    pub settings: Arc<SettingsStore>,
    pub resolver: Arc<Resolver>,
    pub upstream: Arc<Upstream>,
    pub readiness: Arc<Readiness>,
    /// Connection attempts refused by locked subscriptions.
    pub attempts: Arc<AttemptJournal>,
}

impl Gateway {
    /// Assemble the state from parts (used by the singleton and by tests).
    pub fn assemble(
        config: GatewayConfig,
        clock: Arc<dyn Clock>,
        pg: Option<Pg>,
        valkey: Option<Arc<Valkey>>,
    ) -> Self {
        let metrics = Arc::new(Metrics::default());
        let source = pg.clone().map(|p| Arc::new(p) as Arc<dyn BlockSource>);
        let cache = valkey.clone().map(|v| v as Arc<dyn DecisionCache>);
        let policy = Arc::new(PolicyEngine::new(
            PolicySettings::from_config(&config),
            Arc::clone(&clock),
            source,
            cache,
            Arc::clone(&metrics),
        ));
        let upstream = Arc::new(Upstream::new(
            config.upstream_url.clone(),
            config.upstream_connect_timeout,
            config.upstream_request_timeout,
            config.upstream_max_body_bytes,
        ));
        // The rules already compiled once while the configuration was validated.
        let resolver = Arc::new(
            Resolver::with_rules(&config.client_format_rules)
                .expect("CLIENT_FORMAT_RULES validated with the configuration"),
        );
        let attempts = Arc::new(AttemptJournal::new(
            QUEUE_CAPACITY,
            Arc::clone(&clock),
            Arc::clone(&metrics),
        ));
        Self {
            config: Arc::new(config),
            clock,
            metrics,
            pg,
            valkey,
            policy,
            settings: Arc::new(SettingsStore::default()),
            resolver,
            upstream,
            readiness: Arc::new(Readiness::default()),
            attempts,
        }
    }
}

#[singleton]
async fn gateway(
    databases: Inject<DatabaseManager>,
    redis: Inject<RedisManager>,
) -> laravel::Result<Gateway> {
    let loaded = laravel::config()
        .get::<LoadedConfig>()
        .cloned()
        .ok_or_else(|| laravel::Error::msg("gateway configuration missing"))?;
    let config = loaded.0.map_err(|e| laravel::Error::msg(e.to_string()))?;
    let pg = match &config.database_url {
        Some(_) => Some(Pg::new(databases.default_connection()?)),
        None => None,
    };
    let valkey = match &config.redis_url {
        Some(_) => Some(Arc::new(Valkey::from_connection(
            redis.default_connection()?,
        ))),
        None => None,
    };
    Ok(Gateway::assemble(
        config,
        Arc::new(SystemClock::default()),
        pg,
        valkey,
    ))
}
