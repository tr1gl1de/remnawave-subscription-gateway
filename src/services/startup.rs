//! Background initialisation. The proxy serves from the first moment; this task brings storage,
//! schema, the auth bootstrap, global settings and the decision epoch up behind it, retrying with
//! capped, jittered exponential backoff (1 s to 30 s) and never blocking serving.
//!
//! Order, once PostgreSQL answers: run migrations in a child process (`AUTO_MIGRATE=true`), check
//! the schema, bootstrap the management token, load the global blocked-response settings, confirm
//! the decision epoch and load the access policies. Each step sets its [`Readiness`](super::gateway::Readiness) flag. Before
//! PostgreSQL answers, each attempt still tries to learn the epoch from Valkey, so L2 can serve
//! during a PostgreSQL outage. After readiness, a slow periodic refresh of settings and epoch
//! recovers from missed updates.
//!
//! Nothing here logs secrets: error texts are passed through [`sanitize`] first.

use std::collections::hash_map::RandomState;
use std::ffi::OsString;
use std::hash::{BuildHasher as _, Hasher as _};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use async_trait::async_trait;
use laravel::Application;
use laravel::time::Timestamp;
use serde_json::Value;

use crate::auth::service::{BootstrapOutcome, bootstrap_from_env};
use crate::services::gateway::Gateway;
use crate::storage::pg::Pg;

/// The `app_settings` key holding the global blocked-response layer.
pub const SETTINGS_KEY: &str = "blocked_response";

/// What the startup task needs from PostgreSQL. Implemented by [`Pg`]; tests use fakes.
#[async_trait]
pub trait StartupStore: Send + Sync + 'static {
    async fn ping(&self) -> Result<(), String>;
    async fn schema_ready(&self) -> Result<bool, String>;
    async fn bootstrap(
        &self,
        token: Option<&str>,
        now: Timestamp,
    ) -> Result<BootstrapOutcome, String>;
    /// The global settings layer and its version, `None` when no row exists.
    async fn global_settings(&self) -> Result<Option<(Value, i64)>, String>;
}

#[async_trait]
impl StartupStore for Pg {
    async fn ping(&self) -> Result<(), String> {
        Pg::ping(self).await.map_err(|e| e.to_string())
    }

    async fn schema_ready(&self) -> Result<bool, String> {
        Pg::schema_ready(self).await.map_err(|e| e.to_string())
    }

    async fn bootstrap(
        &self,
        token: Option<&str>,
        now: Timestamp,
    ) -> Result<BootstrapOutcome, String> {
        bootstrap_from_env(self, token, now)
            .await
            .map_err(|e| e.to_string())
    }

    async fn global_settings(&self) -> Result<Option<(Value, i64)>, String> {
        self.get_setting(SETTINGS_KEY)
            .await
            .map_err(|e| e.to_string())
    }
}

/// Applies pending migrations.
#[async_trait]
pub trait Migrator: Send + Sync + 'static {
    /// A sanitized one-line summary on success, a sanitized reason on failure.
    async fn migrate(&self) -> Result<String, String>;
}

/// Runs `<program> migrate --force --no-interaction` as a child process with the framework's
/// process API, inheriting the environment, so migrations use exactly the code and configuration
/// of the console command.
pub struct ChildProcessMigrator {
    app: Application,
    program: PathBuf,
    timeout: Duration,
    envs: Vec<(OsString, OsString)>,
}

impl ChildProcessMigrator {
    pub fn new(app: Application, program: PathBuf, timeout: Duration) -> Self {
        Self {
            app,
            program,
            timeout,
            envs: Vec::new(),
        }
    }

    /// Set an extra environment variable for the child (tests).
    pub fn env(mut self, name: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.envs.push((name.into(), value.into()));
        self
    }
}

#[async_trait]
impl Migrator for ChildProcessMigrator {
    async fn migrate(&self) -> Result<String, String> {
        let command = [
            self.program.clone().into_os_string(),
            "migrate".into(),
            "--force".into(),
            "--no-interaction".into(),
        ];
        let timeout =
            laravel::time::SignedDuration::try_from(self.timeout).map_err(|e| e.to_string())?;
        let envs = self.envs.clone();
        let result = self
            .app
            .scope(async move || {
                laravel::process::Process::new(command)
                    .timeout(timeout)
                    .envs(envs)
                    .run()
                    .await
            })
            .await
            .map_err(|e| sanitize(&format!("{e:#}")))?;
        let summary = summarize(&result.output(), &result.error_output());
        if result.successful() {
            Ok(summary)
        } else {
            Err(format!(
                "exit code {}: {summary}",
                result
                    .exit_code()
                    .map_or_else(|| "none".to_owned(), |c| c.to_string())
            ))
        }
    }
}

/// The last non-empty output line, sanitized, as a short log summary.
fn summarize(stdout: &str, stderr: &str) -> String {
    let last = stderr
        .lines()
        .chain(stdout.lines())
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("no output");
    sanitize(last)
}

/// Remove anything that could carry a secret from a log text: URL credentials are masked and the
/// text is truncated.
pub fn sanitize(text: &str) -> String {
    const MAX: usize = 300;
    let mut out = String::with_capacity(text.len().min(MAX));
    let mut rest = text;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let end = tail
            .find(|c: char| c.is_whitespace() || c == '/' || c == '"' || c == '\'')
            .unwrap_or(tail.len());
        let authority = &tail[..end];
        match authority.rfind('@') {
            Some(at) => {
                out.push_str("***");
                out.push_str(&authority[at..]);
            }
            None => out.push_str(authority),
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    let out: String = out.chars().filter(|c| !c.is_control()).collect();
    if out.chars().count() > MAX {
        let mut t: String = out.chars().take(MAX).collect();
        t.push('…');
        t
    } else {
        out
    }
}

/// Capped exponential backoff with equal jitter: each delay is uniform in `[d/2, d]`.
#[derive(Debug, Clone)]
pub struct Backoff {
    initial: Duration,
    max: Duration,
    current: Duration,
}

impl Backoff {
    pub fn new(initial: Duration, max: Duration) -> Self {
        Self {
            initial,
            max,
            current: initial,
        }
    }

    pub fn reset(&mut self) {
        self.current = self.initial;
    }

    /// The next delay, then doubles the base up to the cap.
    pub fn next_delay(&mut self) -> Duration {
        let base = self.current;
        self.current = (self.current * 2).min(self.max);
        let half = base / 2;
        let jitter = random_u64() % (half.as_millis() as u64 + 1);
        half + Duration::from_millis(jitter)
    }
}

fn random_u64() -> u64 {
    RandomState::new().build_hasher().finish()
}

/// Startup knobs (tests shorten them).
#[derive(Debug, Clone)]
pub struct StartupOptions {
    pub backoff_initial: Duration,
    pub backoff_max: Duration,
    /// Upper bound for each storage step.
    pub step_timeout: Duration,
    /// Periodic settings and epoch refresh after readiness.
    pub refresh_every: Duration,
}

impl Default for StartupOptions {
    fn default() -> Self {
        Self {
            backoff_initial: Duration::from_secs(1),
            backoff_max: Duration::from_secs(30),
            step_timeout: Duration::from_secs(15),
            refresh_every: Duration::from_secs(30),
        }
    }
}

/// Timeout for the migration child process.
pub const MIGRATE_TIMEOUT: Duration = Duration::from_secs(300);

pub struct Startup {
    gateway: Arc<Gateway>,
    store: Option<Arc<dyn StartupStore>>,
    migrator: Option<Arc<dyn Migrator>>,
    options: StartupOptions,
}

/// The outcome of one initialisation attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Ready,
    /// Not ready yet; the reason is sanitized and safe to log.
    Retry(String),
}

impl Startup {
    pub fn new(
        gateway: Arc<Gateway>,
        store: Option<Arc<dyn StartupStore>>,
        migrator: Option<Arc<dyn Migrator>>,
        options: StartupOptions,
    ) -> Self {
        Self {
            gateway,
            store,
            migrator,
            options,
        }
    }

    /// Production wiring: the gateway's PostgreSQL, and the current executable as migrator when
    /// `AUTO_MIGRATE=true`.
    pub fn for_gateway(gateway: Arc<Gateway>, app: Application) -> Self {
        let store = gateway
            .pg
            .clone()
            .map(|pg| Arc::new(pg) as Arc<dyn StartupStore>);
        let migrator = if gateway.config.auto_migrate {
            match std::env::current_exe() {
                Ok(exe) => Some(
                    Arc::new(ChildProcessMigrator::new(app, exe, MIGRATE_TIMEOUT))
                        as Arc<dyn Migrator>,
                ),
                Err(e) => {
                    tracing::error!(error = %e, "cannot locate the gateway executable; AUTO_MIGRATE is skipped");
                    None
                }
            }
        } else {
            None
        };
        Self::new(gateway, store, migrator, StartupOptions::default())
    }

    /// Initialise, then refresh periodically. Runs until the task is dropped.
    pub async fn run(self) {
        if !self.initialise().await {
            return;
        }
        let mut tick = tokio::time::interval(self.options.refresh_every);
        tick.tick().await;
        loop {
            tick.tick().await;
            self.refresh().await;
        }
    }

    /// Retry [`attempt`](Self::attempt) with backoff until everything is ready. Returns `false`
    /// at once when no database is configured (nothing to initialise; management stays
    /// unavailable and decisions are unknown).
    pub async fn initialise(&self) -> bool {
        if self.store.is_none() {
            tracing::warn!(
                "DATABASE_URL is not set: blocks cannot be decided and the management API stays unavailable"
            );
            return false;
        }
        let mut backoff = Backoff::new(self.options.backoff_initial, self.options.backoff_max);
        let mut attempts: u32 = 0;
        loop {
            attempts += 1;
            match self.attempt().await {
                Step::Ready => {
                    tracing::info!(attempts, "storage initialised; management API ready");
                    return true;
                }
                Step::Retry(reason) => {
                    let delay = backoff.next_delay();
                    tracing::warn!(
                        attempts,
                        retry_in_ms = delay.as_millis() as u64,
                        reason = %reason,
                        "storage not ready; serving with fallback behaviour"
                    );
                    tokio::time::sleep(delay).await;
                }
            }
        }
    }

    async fn step<T>(
        &self,
        what: &str,
        fut: impl Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        match tokio::time::timeout(self.options.step_timeout, fut).await {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(e)) => Err(format!("{what}: {}", sanitize(&e))),
            Err(_) => Err(format!("{what}: timed out")),
        }
    }

    /// One pass over every initialisation step that has not completed yet.
    pub async fn attempt(&self) -> Step {
        let gw = &self.gateway;
        let readiness = &gw.readiness;
        let Some(store) = &self.store else {
            return Step::Retry("no database configured".into());
        };

        // A Valkey-sourced epoch enables L2 while PostgreSQL is still unreachable.
        if !readiness.epoch_authoritative.load(Ordering::Acquire) {
            self.refresh_epoch().await;
        }

        if let Err(e) = self.step("database ping", store.ping()).await {
            return Step::Retry(e);
        }

        if !readiness.schema_ready.load(Ordering::Acquire) {
            if let Some(migrator) = &self.migrator {
                match migrator.migrate().await {
                    Ok(summary) => tracing::info!(summary = %summary, "migrations applied"),
                    Err(e) => return Step::Retry(format!("migrations failed: {e}")),
                }
            }
            match self.step("schema check", store.schema_ready()).await {
                Ok(true) => readiness.schema_ready.store(true, Ordering::Release),
                Ok(false) => {
                    return Step::Retry(if self.migrator.is_some() {
                        "schema incomplete after migrations".into()
                    } else {
                        "schema missing: AUTO_MIGRATE=false, run `gateway migrate --force`".into()
                    });
                }
                Err(e) => return Step::Retry(e),
            }
        }

        if !readiness.settings_loaded.load(Ordering::Acquire) {
            let token = gw.config.management_api_token.as_deref();
            match self
                .step("auth bootstrap", store.bootstrap(token, gw.clock.now()))
                .await
            {
                Ok(outcome) => tracing::info!(outcome = ?outcome, "management token bootstrap"),
                Err(e) => return Step::Retry(e),
            }
            if let Err(e) = self.load_settings(store.as_ref()).await {
                return Step::Retry(e);
            }
            readiness.settings_loaded.store(true, Ordering::Release);
        }

        if !self.refresh_epoch().await {
            return Step::Retry("decision epoch not confirmed by PostgreSQL".into());
        }
        if !gw.policy.access_loaded() {
            return Step::Retry("access policies not loaded".into());
        }
        Step::Ready
    }

    /// Install the persisted global settings. An absent row keeps the built-in defaults; an
    /// invalid stored layer keeps the last valid snapshot. Both count as loaded.
    async fn load_settings(&self, store: &dyn StartupStore) -> Result<(), String> {
        match self.step("settings load", store.global_settings()).await? {
            None => {}
            Some((layer, version)) => {
                if self.gateway.settings.install(version, layer).is_err() {
                    tracing::warn!(
                        version,
                        "stored blocked-response settings are invalid; keeping the last valid settings"
                    );
                }
            }
        }
        Ok(())
    }

    /// Refresh the epoch and mirror its authority in readiness. Returns whether PostgreSQL
    /// confirmed it.
    async fn refresh_epoch(&self) -> bool {
        let policy = &self.gateway.policy;
        let _ = policy.refresh_epoch().await;
        let authoritative = policy.epoch().is_authoritative();
        self.gateway
            .readiness
            .epoch_authoritative
            .store(authoritative, Ordering::Release);
        authoritative
    }

    /// The periodic refresh: settings version and decision epoch.
    pub async fn refresh(&self) {
        if let Some(store) = &self.store
            && let Err(e) = self.load_settings(store.as_ref()).await
        {
            tracing::debug!(reason = %e, "periodic settings refresh failed");
        }
        self.refresh_epoch().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_masks_url_credentials_and_truncates() {
        let s = sanitize("connect postgres://gateway:s3cret@db:5432/gateway failed\nnext");
        assert_eq!(s, "connect postgres://***@db:5432/gateway failednext");
        assert!(!sanitize("redis://:pw@cache:6379").contains("pw"));
        assert_eq!(sanitize("http://host/x"), "http://host/x");
        assert!(sanitize(&"a".repeat(1000)).chars().count() <= 301);
    }

    #[test]
    fn backoff_doubles_with_jitter_up_to_the_cap() {
        let mut b = Backoff::new(Duration::from_secs(1), Duration::from_secs(30));
        let mut bases = Vec::new();
        for _ in 0..8 {
            let d = b.next_delay();
            bases.push(d);
        }
        let caps = [1, 2, 4, 8, 16, 30, 30, 30];
        for (d, cap) in bases.iter().zip(caps) {
            let cap = Duration::from_secs(cap);
            assert!(
                *d >= cap / 2 && *d <= cap,
                "{d:?} not in [{:?}, {cap:?}]",
                cap / 2
            );
        }
        b.reset();
        assert!(b.next_delay() <= Duration::from_secs(1));
    }

    #[test]
    fn summary_is_the_last_line() {
        assert_eq!(summarize("a\nMigrated\n\n", ""), "Migrated");
        assert_eq!(summarize("", ""), "no output");
    }
}
