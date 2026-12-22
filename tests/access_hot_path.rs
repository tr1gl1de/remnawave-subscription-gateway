//! Locked subscriptions on the subscription listener: the real router and policy engine over
//! loopback, a mock upstream, fake storage and a manual clock.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use app::attempts::{Attempt, AttemptStore};
use app::clock::{Clock, ManualClock};
use app::config::GatewayConfig;
use app::domain::{ActiveBlock, DeviceKey};
use app::policy::access::{AccessFingerprint, AccessPolicy, AccessSnapshot, normalize_hwids};
use app::policy::{BlockSource, PolicyEngine, PolicySettings, StoreError};
use app::services::gateway::Gateway;
use async_trait::async_trait;
use base64::Engine as _;
use laravel::axum::Router;
use laravel::axum::http::{StatusCode, header};
use laravel::http::client::reqwest;
use laravel::str::Uuid;
use laravel::time::{SignedDuration, Timestamp};
use serde_json::json;

const SHORT: &str = "synthetic123";
const KNOWN: &str = "synthetic-device-01";
const STRANGER: &str = "synthetic-device-02";
const UPSTREAM_BODY: &str = "real-upstream-subscription";
const BROWSER: &str = "Mozilla/5.0 (X11; Linux x86_64)";

#[derive(Default)]
struct FakeSource {
    blocks: Mutex<HashMap<DeviceKey, ActiveBlock>>,
    epoch: AtomicU64,
    down: AtomicBool,
}

impl FakeSource {
    fn up(&self) -> Result<(), StoreError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(StoreError::Unavailable("down".into()));
        }
        Ok(())
    }
}

#[async_trait]
impl BlockSource for FakeSource {
    async fn find_active(
        &self,
        key: &DeviceKey,
        now: Timestamp,
    ) -> Result<Option<ActiveBlock>, StoreError> {
        self.up()?;
        let block = self.blocks.lock().unwrap().get(key).cloned();
        Ok(block.filter(|b| b.is_active_at(now)))
    }

    async fn decision_epoch(&self) -> Result<u64, StoreError> {
        self.up()?;
        Ok(self.epoch.load(Ordering::SeqCst))
    }

    async fn find_access_policy(&self, _: &str) -> Result<Option<AccessPolicy>, StoreError> {
        self.up()?;
        Ok(None)
    }

    async fn load_access_policies(
        &self,
        _: Option<AccessFingerprint>,
    ) -> Result<Option<AccessSnapshot>, StoreError> {
        self.up()?;
        Ok(Some(AccessSnapshot::default()))
    }
}

#[derive(Default)]
struct FakeJournal(Mutex<Vec<Attempt>>);

#[async_trait]
impl AttemptStore for FakeJournal {
    async fn record_attempt(&self, attempt: &Attempt) -> Result<(), StoreError> {
        self.0.lock().unwrap().push(attempt.clone());
        Ok(())
    }

    async fn purge_attempts(&self, _: Timestamp) -> Result<(), StoreError> {
        Ok(())
    }
}

struct Harness {
    clock: Arc<ManualClock>,
    source: Arc<FakeSource>,
    gateway: Arc<Gateway>,
    hits: Arc<AtomicUsize>,
    base: String,
    client: reqwest::Client,
}

impl Harness {
    async fn new(env: &[(&str, &str)]) -> Self {
        let h = Self::unloaded(env).await;
        h.gateway.policy.refresh_epoch().await.unwrap();
        h
    }

    /// Before anything was read from storage.
    async fn unloaded(env: &[(&str, &str)]) -> Self {
        // Building a Laravel application installs the process's rustls provider.
        let _ = laravel::Application::configure()
            .replace_env(laravel::config::Env::default())
            .try_create();
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&hits);
        let upstream = serve(Router::new().fallback(async move || {
            counter.fetch_add(1, Ordering::SeqCst);
            UPSTREAM_BODY
        }))
        .await;
        let mut map: std::collections::BTreeMap<&str, &str> = env.iter().copied().collect();
        map.insert("REMNAWAVE_SUBSCRIPTION_URL", &upstream);
        let config = GatewayConfig::from_map(&map).unwrap();
        let clock = Arc::new(ManualClock::new("2026-01-01T00:00:00Z".parse().unwrap()));
        let base = Gateway::assemble(config.clone(), clock.clone(), None, None);
        let source = Arc::new(FakeSource::default());
        let policy = Arc::new(PolicyEngine::new(
            PolicySettings::from_config(&config),
            clock.clone(),
            Some(source.clone() as Arc<dyn BlockSource>),
            None,
            Arc::clone(&base.metrics),
        ));
        let gateway = Arc::new(Gateway { policy, ..base });
        let base = serve(app::subscription::router(Arc::clone(&gateway))).await;
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        Self {
            clock,
            source,
            gateway,
            hits,
            base,
            client,
        }
    }

    /// Commit a policy approving [`KNOWN`], as the management API does.
    async fn commit(&self, locked: bool, enrollment_until: Option<Timestamp>) {
        let epoch = self.source.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let policy = AccessPolicy {
            id: Uuid::nil(),
            short_id: SHORT.into(),
            locked,
            allowed_hwids: normalize_hwids(vec![KNOWN.into()]),
            enrollment_until,
            revision: i64::try_from(epoch).unwrap(),
            response_override: Some(json!({"announce": {"text": "locked text"}})),
            epoch,
            created_at: self.clock.now(),
            updated_at: self.clock.now(),
        };
        self.gateway
            .policy
            .access_committed(epoch, SHORT, Some(policy))
            .await;
    }

    fn window(&self) -> Option<Timestamp> {
        Some(self.clock.now() + SignedDuration::from_secs(900))
    }

    fn get(&self, user_agent: &str, hwid: Option<&str>) -> reqwest::RequestBuilder {
        let r = self
            .client
            .get(format!("{}/{SHORT}", self.base))
            .header(header::USER_AGENT, user_agent);
        match hwid {
            Some(h) => r.header("x-hwid", h),
            None => r,
        }
    }

    async fn assert_real(&self, r: reqwest::RequestBuilder) {
        let before = self.hits.load(Ordering::SeqCst);
        let r = r.send().await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.text().await.unwrap(), UPSTREAM_BODY);
        assert_eq!(self.hits.load(Ordering::SeqCst), before + 1);
    }

    /// A placeholder with `text`, without contacting the upstream.
    async fn assert_placeholder(&self, r: reqwest::RequestBuilder, text: &str) {
        let before = self.hits.load(Ordering::SeqCst);
        let r = r.send().await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.headers()["x-device-blocked"], "true");
        let encoded = base64::engine::general_purpose::STANDARD.encode(text);
        assert_eq!(
            r.headers()["announce"],
            format!("base64:{encoded}").as_str()
        );
        assert_eq!(self.hits.load(Ordering::SeqCst), before);
    }

    /// Everything journaled so far.
    async fn journaled(&self) -> Vec<Attempt> {
        let store = Arc::new(FakeJournal::default());
        let run = self.gateway.attempts.run(store.clone());
        let _ = tokio::time::timeout(Duration::from_millis(100), run).await;
        std::mem::take(&mut store.0.lock().unwrap())
    }
}

async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { laravel::axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn a_device_block_wins_over_the_allowlist_and_an_open_window() {
    let h = Harness::new(&[]).await;
    h.source.blocks.lock().unwrap().insert(
        DeviceKey::new(SHORT, KNOWN),
        ActiveBlock {
            id: Uuid::new_v4(),
            expires_at: None,
            response_override: Some(json!({"announce": {"text": "blocked text"}})),
            version: 1,
        },
    );
    h.commit(true, h.window()).await;
    h.assert_placeholder(h.get("Happ/3.0", Some(KNOWN)), "blocked text")
        .await;
    assert!(h.journaled().await.is_empty());
}

#[tokio::test]
async fn an_unlocked_policy_changes_nothing() {
    let h = Harness::new(&[]).await;
    h.commit(false, None).await;
    h.assert_real(h.get("Happ/3.0", Some(STRANGER))).await;
    h.assert_real(h.get("Happ/3.0", None)).await;
    h.assert_real(h.get(BROWSER, None)).await;
}

#[tokio::test]
async fn approved_devices_pass_and_others_get_the_placeholder_and_are_journaled() {
    let h = Harness::new(&[]).await;
    h.commit(true, None).await;
    h.assert_real(h.get("Happ/3.0", Some(KNOWN))).await;
    for _ in 0..2 {
        let r = h
            .get("Happ/3.0", Some(STRANGER))
            .header("x-device-os", "Android")
            .header("x-ver-os", "16")
            .header("x-device-model", "Synthetic Phone");
        h.assert_placeholder(r, "locked text").await;
    }
    assert_eq!(h.gateway.metrics.decisions_locked.get(), 2);
    let journaled = h.journaled().await;
    assert_eq!(journaled.len(), 1, "repeats within a minute are not queued");
    let a = &journaled[0];
    assert_eq!(a.key, DeviceKey::new(SHORT, STRANGER));
    assert_eq!(a.platform.as_deref(), Some("Android"));
    assert_eq!(a.os_version.as_deref(), Some("16"));
    assert_eq!(a.device_model.as_deref(), Some("Synthetic Phone"));
    assert_eq!(a.user_agent.as_deref(), Some("Happ/3.0"));
}

#[tokio::test]
async fn the_enrollment_window_admits_anyone_until_it_ends() {
    let h = Harness::new(&[]).await;
    h.commit(true, h.window()).await;
    h.assert_real(h.get("Happ/3.0", Some(STRANGER))).await;
    h.assert_real(h.get("Happ/3.0", None)).await;
    h.assert_real(h.get(BROWSER, None)).await;
    h.clock.advance(Duration::from_secs(900));
    h.assert_placeholder(h.get("Happ/3.0", Some(STRANGER)), "locked text")
        .await;
    h.assert_real(h.get("Happ/3.0", Some(KNOWN))).await;
}

#[tokio::test]
async fn a_missing_or_malformed_hwid_does_not_get_around_the_lock() {
    for env in [&[][..], &[("MALFORMED_HWID_POLICY", "enforce")][..]] {
        let h = Harness::new(env).await;
        h.commit(true, None).await;
        h.assert_placeholder(h.get("Happ/3.0", None), "locked text")
            .await;
        h.assert_placeholder(h.get("Happ/3.0", Some("short")), "locked text")
            .await;
        let twice = h.get("Happ/3.0", Some(KNOWN)).header("x-hwid", KNOWN);
        h.assert_placeholder(twice, "locked text").await;
        assert!(h.journaled().await.is_empty());
    }
}

#[tokio::test]
async fn browsers_get_a_page_instead_of_the_subscription() {
    let h = Harness::new(&[]).await;
    h.commit(true, None).await;
    let r = h.get(BROWSER, Some(KNOWN)).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(
        r.headers()[header::CONTENT_TYPE],
        "text/html; charset=utf-8"
    );
    assert_eq!(r.headers()[header::CACHE_CONTROL], "no-store");
    let page = r.text().await.unwrap();
    assert!(page.contains("Подключение новых устройств выключено"));
    assert!(!page.contains(SHORT));
    let url = format!("{}/{SHORT}", h.base);
    let head = h.client.head(url).header(header::USER_AGENT, BROWSER);
    let head = head.send().await.unwrap();
    assert_eq!(
        head.headers()[header::CONTENT_LENGTH],
        page.len().to_string().as_str()
    );
    assert_eq!(h.hits.load(Ordering::SeqCst), 0);
    // Other subscriptions and assets are untouched.
    for path in ["/othersub1", "/assets/app.js"] {
        let r = h.client.get(format!("{}{path}", h.base));
        h.assert_real(r.header(header::USER_AGENT, BROWSER)).await;
    }
    assert!(h.journaled().await.is_empty());
}

#[tokio::test]
async fn a_lock_stays_enforced_through_an_outage() {
    let h = Harness::new(&[]).await;
    h.commit(true, None).await;
    h.source.down.store(true, Ordering::SeqCst);
    h.assert_placeholder(h.get("Happ/3.0", Some(STRANGER)), "locked text")
        .await;
    h.assert_placeholder(h.get("Happ/3.0", None), "locked text")
        .await;
    // Whether an approved device is blocked is unknown: FAIL_OPEN_ENABLED decides.
    h.assert_real(h.get("Happ/3.0", Some(KNOWN))).await;
    assert_eq!(h.gateway.metrics.fail_open.get(), 1);
}

#[tokio::test]
async fn policies_never_read_follow_fail_open_enabled() {
    let h = Harness::unloaded(&[]).await;
    h.source.down.store(true, Ordering::SeqCst);
    h.assert_real(h.get("Happ/3.0", None)).await;

    let h = Harness::unloaded(&[("FAIL_OPEN_ENABLED", "false")]).await;
    h.source.down.store(true, Ordering::SeqCst);
    for r in [h.get("Happ/3.0", None), h.get("Happ/3.0", Some(KNOWN))] {
        let r = r.send().await.unwrap();
        assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
    // Once read, a subscription without a policy passes without an HWID, as before.
    h.source.down.store(false, Ordering::SeqCst);
    h.gateway.policy.refresh_epoch().await.unwrap();
    h.source.down.store(true, Ordering::SeqCst);
    h.assert_real(h.get("Happ/3.0", None)).await;
}
