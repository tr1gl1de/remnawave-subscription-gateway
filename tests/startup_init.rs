//! The background initialisation loop: fake storage with paused time, plus a real-PostgreSQL run
//! (gated on `GATEWAY_TEST_DATABASE_URL`) that applies migrations through the child process.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use app::auth::service::BootstrapOutcome;
use app::clock::SystemClock;
use app::config::GatewayConfig;
use app::domain::{ActiveBlock, DeviceKey};
use app::policy::{BlockSource, PolicyEngine, PolicySettings, StoreError};
use app::services::gateway::Gateway;
use app::services::startup::{
    ChildProcessMigrator, Migrator, Startup, StartupOptions, StartupStore, Step,
};
use async_trait::async_trait;
use laravel::time::Timestamp;
use serde_json::{Value, json};

fn install_tls_provider() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = laravel::Application::configure()
            .replace_env(laravel::config::Env::default())
            .try_create();
    });
}

/// PostgreSQL as the startup task sees it, switchable between down and up.
#[derive(Default)]
struct FakeDb {
    up: AtomicBool,
    migrated: AtomicBool,
    pings: AtomicUsize,
    bootstraps: AtomicUsize,
    epoch: AtomicU64,
    settings: Mutex<Option<(Value, i64)>>,
}

#[async_trait]
impl StartupStore for FakeDb {
    async fn ping(&self) -> Result<(), String> {
        self.pings.fetch_add(1, Ordering::SeqCst);
        if self.up.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err("connection refused (postgres://gateway:pw@db:5432/gateway)".into())
        }
    }

    async fn schema_ready(&self) -> Result<bool, String> {
        Ok(self.migrated.load(Ordering::SeqCst))
    }

    async fn bootstrap(&self, _: Option<&str>, _: Timestamp) -> Result<BootstrapOutcome, String> {
        self.bootstraps.fetch_add(1, Ordering::SeqCst);
        Ok(BootstrapOutcome::NotConfigured)
    }

    async fn global_settings(&self) -> Result<Option<(Value, i64)>, String> {
        Ok(self.settings.lock().unwrap().clone())
    }
}

#[async_trait]
impl BlockSource for FakeDb {
    async fn find_active(
        &self,
        _: &DeviceKey,
        _: Timestamp,
    ) -> Result<Option<ActiveBlock>, StoreError> {
        Ok(None)
    }

    async fn decision_epoch(&self) -> Result<u64, StoreError> {
        if self.up.load(Ordering::SeqCst) && self.migrated.load(Ordering::SeqCst) {
            Ok(self.epoch.load(Ordering::SeqCst))
        } else {
            Err(StoreError::Unavailable("down".into()))
        }
    }
}

struct FakeMigrator {
    db: Arc<FakeDb>,
    runs: AtomicUsize,
}

#[async_trait]
impl Migrator for FakeMigrator {
    async fn migrate(&self) -> Result<String, String> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        self.db.migrated.store(true, Ordering::SeqCst);
        Ok("Migrated".into())
    }
}

fn gateway(db: &Arc<FakeDb>) -> Arc<Gateway> {
    install_tls_provider();
    let config = GatewayConfig::for_tests("http://upstream.invalid:3010");
    let clock = Arc::new(SystemClock::default());
    let base = Gateway::assemble(config.clone(), clock.clone(), None, None);
    let policy = Arc::new(PolicyEngine::new(
        PolicySettings::from_config(&config),
        clock,
        Some(db.clone() as Arc<dyn BlockSource>),
        None,
        Arc::clone(&base.metrics),
    ));
    Arc::new(Gateway { policy, ..base })
}

fn options() -> StartupOptions {
    StartupOptions {
        backoff_initial: Duration::from_secs(1),
        backoff_max: Duration::from_secs(30),
        step_timeout: Duration::from_secs(5),
        refresh_every: Duration::from_secs(30),
    }
}

#[tokio::test(start_paused = true)]
async fn retries_with_backoff_without_blocking_then_becomes_ready() {
    let db = Arc::new(FakeDb::default());
    *db.settings.lock().unwrap() = Some((json!({"announce": {"text": "stored"}}), 3));
    db.epoch.store(7, Ordering::SeqCst);
    let gw = gateway(&db);
    let migrator = Arc::new(FakeMigrator {
        db: Arc::clone(&db),
        runs: AtomicUsize::new(0),
    });
    let startup = Startup::new(
        Arc::clone(&gw),
        Some(db.clone() as Arc<dyn StartupStore>),
        Some(migrator.clone() as Arc<dyn Migrator>),
        options(),
    );
    let task = tokio::spawn(startup.run());

    // Down for a simulated minute: retries are spaced by a growing, capped backoff.
    tokio::time::sleep(Duration::from_secs(60)).await;
    let pings = db.pings.load(Ordering::SeqCst);
    // 1 s, 2 s, 4 s, 8 s, 16 s, 30 s... with jitter in [d/2, d]: between 5 and 9 attempts.
    assert!((5..=9).contains(&pings), "{pings} attempts in 60 s");
    assert!(!gw.readiness.schema_ready.load(Ordering::SeqCst));
    assert!(!gw.readiness.management_ready());
    assert_eq!(migrator.runs.load(Ordering::SeqCst), 0);

    db.up.store(true, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_secs(31)).await;
    assert!(gw.readiness.schema_ready.load(Ordering::SeqCst));
    assert!(gw.readiness.settings_loaded.load(Ordering::SeqCst));
    assert!(gw.readiness.epoch_authoritative.load(Ordering::SeqCst));
    assert!(gw.readiness.management_ready());
    assert_eq!(migrator.runs.load(Ordering::SeqCst), 1);
    assert_eq!(db.bootstraps.load(Ordering::SeqCst), 1);
    assert_eq!(gw.settings.load().version, 3);
    assert_eq!(gw.settings.load().effective.announce.text, "stored");
    assert_eq!(gw.policy.epoch().get(), Some(7));

    // The periodic refresh picks up missed updates.
    *db.settings.lock().unwrap() = Some((json!({"announce": {"text": "newer"}}), 4));
    db.epoch.store(9, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_secs(31)).await;
    assert_eq!(gw.settings.load().effective.announce.text, "newer");
    assert_eq!(gw.policy.epoch().get(), Some(9));
    task.abort();
}

#[tokio::test(start_paused = true)]
async fn absent_or_invalid_settings_still_count_as_loaded() {
    let db = Arc::new(FakeDb::default());
    db.up.store(true, Ordering::SeqCst);
    db.migrated.store(true, Ordering::SeqCst);
    let gw = gateway(&db);
    let startup = Startup::new(
        Arc::clone(&gw),
        Some(db.clone() as Arc<dyn StartupStore>),
        None,
        options(),
    );
    assert_eq!(startup.attempt().await, Step::Ready);
    assert!(gw.readiness.settings_loaded.load(Ordering::SeqCst));
    assert_eq!(gw.settings.load().version, 0);

    *db.settings.lock().unwrap() = Some((json!({"supportUrl": "ftp://bad"}), 5));
    startup.refresh().await;
    assert_eq!(
        gw.settings.load().version,
        0,
        "invalid layer is not installed"
    );
}

#[tokio::test(start_paused = true)]
async fn missing_schema_without_auto_migrate_is_reported_and_retried() {
    let db = Arc::new(FakeDb::default());
    db.up.store(true, Ordering::SeqCst);
    let gw = gateway(&db);
    let startup = Startup::new(
        Arc::clone(&gw),
        Some(db.clone() as Arc<dyn StartupStore>),
        None,
        options(),
    );
    match startup.attempt().await {
        Step::Retry(reason) => assert!(reason.contains("AUTO_MIGRATE=false"), "{reason}"),
        Step::Ready => panic!("schema is missing"),
    }
    assert!(!gw.readiness.schema_ready.load(Ordering::SeqCst));
}

#[tokio::test(start_paused = true)]
async fn retry_reasons_never_carry_credentials() {
    let db = Arc::new(FakeDb::default());
    let gw = gateway(&db);
    let startup = Startup::new(gw, Some(db as Arc<dyn StartupStore>), None, options());
    match startup.attempt().await {
        Step::Retry(reason) => assert!(!reason.contains(":pw@"), "{reason}"),
        Step::Ready => panic!("database is down"),
    }
}

#[tokio::test]
async fn unreachable_postgres_does_not_block_and_stays_unready() {
    install_tls_provider();
    let app = app::configure()
        .replace_env(laravel::config::Env::from_iter([
            (
                "DATABASE_URL",
                "postgres://gateway:gateway@127.0.0.1:1/gateway",
            ),
            ("DATABASE_TIMEOUT_MS", "200"),
            ("AUTO_MIGRATE", "false"),
        ]))
        .create();
    let gw: Arc<Gateway> = app.resolve::<Gateway>().await.into();
    let task = tokio::spawn(Startup::for_gateway(Arc::clone(&gw), app.clone()).run());
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!task.is_finished());
    assert!(!gw.readiness.schema_ready.load(Ordering::SeqCst));
    assert!(!gw.readiness.epoch_authoritative.load(Ordering::SeqCst));
    task.abort();
}

/// Requires a reachable, *empty or migrated* database in `GATEWAY_TEST_DATABASE_URL`.
#[tokio::test]
async fn real_postgres_is_migrated_by_the_child_process_and_becomes_ready() {
    let Ok(url) = std::env::var("GATEWAY_TEST_DATABASE_URL") else {
        return;
    };
    let app = app::configure()
        .replace_env(laravel::config::Env::from_iter([
            ("DATABASE_URL", url.as_str()),
            ("DATABASE_TIMEOUT_MS", "2000"),
        ]))
        .create();
    let gw: Arc<Gateway> = app.resolve::<Gateway>().await.into();
    let migrator = ChildProcessMigrator::new(
        app.clone(),
        env!("CARGO_BIN_EXE_gateway").into(),
        Duration::from_secs(120),
    )
    .env("DATABASE_URL", &url);
    let startup = Startup::new(
        Arc::clone(&gw),
        gw.pg.clone().map(|p| Arc::new(p) as Arc<dyn StartupStore>),
        Some(Arc::new(migrator) as Arc<dyn Migrator>),
        options(),
    );
    let ready = tokio::time::timeout(Duration::from_secs(120), startup.initialise())
        .await
        .expect("ready within 120 s");
    assert!(ready);
    assert!(gw.readiness.management_ready());
    assert!(gw.readiness.epoch_authoritative.load(Ordering::SeqCst));
    assert!(gw.pg.as_ref().unwrap().schema_ready().await.unwrap());
}
