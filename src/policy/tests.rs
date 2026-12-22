use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize};

use laravel::str::Uuid;
use laravel::time::SignedDuration;

use super::*;
use crate::clock::ManualClock;

fn start() -> Timestamp {
    "2026-01-01T00:00:00Z".parse().expect("valid timestamp")
}

#[derive(Default)]
struct FakeSource {
    blocks: Mutex<HashMap<DeviceKey, ActiveBlock>>,
    policies: Mutex<HashMap<String, AccessPolicy>>,
    epoch: AtomicU64,
    down: AtomicBool,
    calls: AtomicUsize,
    policy_calls: AtomicUsize,
    /// When set, lookups wait for the barrier before reading, to interleave with writes.
    gate: Mutex<Option<Arc<tokio::sync::Barrier>>>,
}

#[async_trait]
impl BlockSource for FakeSource {
    async fn find_active(
        &self,
        key: &DeviceKey,
        now: Timestamp,
    ) -> Result<Option<ActiveBlock>, StoreError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.down.load(Ordering::SeqCst) {
            return Err(StoreError::Unavailable("down".into()));
        }
        let snapshot = self.blocks.lock().unwrap().get(key).cloned();
        let gate = self.gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            gate.wait().await; // reached the read; let the writer commit
            gate.wait().await; // writer has committed and bumped the epoch
        }
        Ok(snapshot.filter(|b| b.is_active_at(now)))
    }

    async fn decision_epoch(&self) -> Result<u64, StoreError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(StoreError::Unavailable("down".into()));
        }
        Ok(self.epoch.load(Ordering::SeqCst))
    }

    async fn find_access_policy(&self, short_id: &str) -> Result<Option<AccessPolicy>, StoreError> {
        self.policy_calls.fetch_add(1, Ordering::SeqCst);
        if self.down.load(Ordering::SeqCst) {
            return Err(StoreError::Unavailable("down".into()));
        }
        Ok(self.policies.lock().unwrap().get(short_id).cloned())
    }

    async fn load_access_policies(
        &self,
        _known: Option<AccessFingerprint>,
    ) -> Result<Option<AccessSnapshot>, StoreError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(StoreError::Unavailable("down".into()));
        }
        Ok(Some(AccessSnapshot {
            epoch: self.epoch.load(Ordering::SeqCst),
            fingerprint: AccessFingerprint::default(),
            locked: self.policies.lock().unwrap().values().cloned().collect(),
        }))
    }
}

#[derive(Default)]
struct FakeCache {
    entries: Mutex<HashMap<(u64, String), CachedDecision>>,
    epoch: Mutex<Option<u64>>,
    down: AtomicBool,
}

#[async_trait]
impl DecisionCache for FakeCache {
    async fn get(&self, epoch: u64, digest: &str) -> Result<Option<CachedDecision>, StoreError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(StoreError::Unavailable("down".into()));
        }
        Ok(self
            .entries
            .lock()
            .unwrap()
            .get(&(epoch, digest.to_owned()))
            .cloned())
    }

    async fn put(
        &self,
        epoch: u64,
        digest: &str,
        decision: &CachedDecision,
        _ttl: Duration,
    ) -> Result<(), StoreError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(StoreError::Unavailable("down".into()));
        }
        self.entries
            .lock()
            .unwrap()
            .insert((epoch, digest.to_owned()), decision.clone());
        Ok(())
    }

    async fn epoch(&self) -> Result<Option<u64>, StoreError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(StoreError::Unavailable("down".into()));
        }
        Ok(*self.epoch.lock().unwrap())
    }

    async fn set_epoch(&self, epoch: u64) -> Result<(), StoreError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(StoreError::Unavailable("down".into()));
        }
        *self.epoch.lock().unwrap() = Some(epoch);
        Ok(())
    }
}

impl ActiveBlock {
    fn synthetic(expires_at: Option<Timestamp>) -> Self {
        Self {
            id: Uuid::nil(),
            expires_at,
            response_override: None,
            version: 1,
        }
    }
}

struct Harness {
    clock: Arc<ManualClock>,
    source: Arc<FakeSource>,
    cache: Arc<FakeCache>,
    engine: PolicyEngine,
}

fn settings() -> PolicySettings {
    PolicySettings {
        l1_ttl: Duration::from_secs(5),
        l1_max_entries: 1000,
        l2_ttl: Duration::from_secs(60),
        valkey_timeout: Duration::from_millis(100),
        database_timeout: Duration::from_millis(200),
        lookup_deadline: Duration::from_millis(300),
        breaker_failures: 3,
        breaker_cooldown: Duration::from_secs(5),
    }
}

fn harness() -> Harness {
    harness_with(settings())
}

fn harness_with(s: PolicySettings) -> Harness {
    let clock = Arc::new(ManualClock::new(start()));
    let source = Arc::new(FakeSource::default());
    let cache = Arc::new(FakeCache::default());
    let engine = PolicyEngine::new(
        s,
        clock.clone(),
        Some(source.clone() as Arc<dyn BlockSource>),
        Some(cache.clone() as Arc<dyn DecisionCache>),
        Arc::new(Metrics::default()),
    );
    Harness {
        clock,
        source,
        cache,
        engine,
    }
}

fn key() -> DeviceKey {
    DeviceKey::new("synthetic123", "synthetic-device-01")
}

fn block(h: &Harness, exp: Option<Timestamp>) {
    h.source
        .blocks
        .lock()
        .unwrap()
        .insert(key(), ActiveBlock::synthetic(exp));
}

async fn commit(h: &Harness) {
    let e = h.source.epoch.fetch_add(1, Ordering::SeqCst) + 1;
    h.engine.committed(e, &[key()]).await;
}

/// Let detached L2 writes run.
async fn settle() {
    for _ in 0..5 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn allow_is_cached_in_l1_then_served_without_storage() {
    let h = harness();
    h.engine.refresh_epoch().await.unwrap();
    assert_eq!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Allow, DecisionSource::Database)
    );
    assert_eq!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Allow, DecisionSource::L1)
    );
    assert_eq!(h.source.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn l1_expires_and_l2_serves_within_its_ttl() {
    let h = harness();
    h.engine.refresh_epoch().await.unwrap();
    block(&h, None);
    assert!(matches!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Block(_), DecisionSource::Database)
    ));
    settle().await;
    h.clock.advance(Duration::from_secs(6));
    h.source.down.store(true, Ordering::SeqCst);
    assert!(matches!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Block(_), DecisionSource::L2)
    ));
}

#[tokio::test]
async fn block_expiry_is_respected_on_every_hit() {
    let h = harness();
    h.engine.refresh_epoch().await.unwrap();
    let exp = h.clock.now() + SignedDuration::from_secs(2);
    block(&h, Some(exp));
    assert!(matches!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Block(_), _)
    ));
    h.clock.advance(Duration::from_secs(3));
    // L1 TTL was capped to the expiry, so the next decision goes back to storage and allows.
    assert_eq!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Allow, DecisionSource::Database)
    );
}

#[tokio::test]
async fn outage_is_unknown_and_never_cached_as_allow() {
    let h = harness();
    h.engine.refresh_epoch().await.unwrap();
    h.source.down.store(true, Ordering::SeqCst);
    h.cache.down.store(true, Ordering::SeqCst);
    assert_eq!(
        h.engine.decide(&key()).await,
        Outcome::Unknown(UnknownReason::StorageUnavailable)
    );
    h.source.down.store(false, Ordering::SeqCst);
    h.cache.down.store(false, Ordering::SeqCst);
    block(&h, None);
    assert!(matches!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Block(_), DecisionSource::Database)
    ));
}

#[tokio::test]
async fn circuit_breaker_opens_and_recovers() {
    let h = harness();
    h.engine.refresh_epoch().await.unwrap();
    h.source.down.store(true, Ordering::SeqCst);
    for _ in 0..3 {
        assert_eq!(
            h.engine.decide(&key()).await,
            Outcome::Unknown(UnknownReason::StorageUnavailable)
        );
    }
    let calls = h.source.calls.load(Ordering::SeqCst);
    assert_eq!(
        h.engine.decide(&key()).await,
        Outcome::Unknown(UnknownReason::CircuitOpen)
    );
    assert_eq!(
        h.source.calls.load(Ordering::SeqCst),
        calls,
        "open breaker must not call storage"
    );
    h.source.down.store(false, Ordering::SeqCst);
    h.clock.advance(Duration::from_secs(6));
    assert_eq!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Allow, DecisionSource::Database)
    );
}

#[tokio::test]
async fn commit_invalidates_l1_and_l2_namespaces() {
    let h = harness();
    h.engine.refresh_epoch().await.unwrap();
    assert_eq!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Allow, DecisionSource::Database)
    );
    settle().await;
    block(&h, None);
    commit(&h).await;
    assert!(matches!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Block(_), DecisionSource::Database)
    ));
    // and unblock
    h.source.blocks.lock().unwrap().clear();
    commit(&h).await;
    assert_eq!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Allow, DecisionSource::Database)
    );
}

#[tokio::test]
async fn failed_valkey_invalidation_cannot_resurrect_old_decision() {
    let h = harness();
    h.engine.refresh_epoch().await.unwrap();
    assert_eq!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Allow, DecisionSource::Database)
    );
    settle().await;
    // Valkey is down during the write: the epoch update in Valkey fails.
    h.cache.down.store(true, Ordering::SeqCst);
    block(&h, None);
    commit(&h).await;
    h.cache.down.store(false, Ordering::SeqCst);
    // The old allow is still in Valkey under the previous epoch, and must be ignored.
    assert!(matches!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Block(_), DecisionSource::Database)
    ));
}

#[tokio::test]
async fn stale_valkey_epoch_after_restart_is_superseded_by_database() {
    let h = harness();
    // Valkey restored from an old AOF: it claims epoch 1 with an allow entry.
    *h.cache.epoch.lock().unwrap() = Some(1);
    h.cache
        .entries
        .lock()
        .unwrap()
        .insert((1, key().digest_hex()), CachedDecision { block: None });
    h.source.epoch.store(2, Ordering::SeqCst);
    block(&h, None);
    assert_eq!(h.engine.refresh_epoch().await.unwrap(), 2);
    assert!(matches!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Block(_), DecisionSource::Database)
    ));
}

#[tokio::test]
async fn known_block_survives_database_outage_after_restart_via_valkey() {
    let h = harness();
    h.engine.refresh_epoch().await.unwrap();
    block(&h, None);
    assert!(matches!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Block(_), _)
    ));
    settle().await;
    // A new process starts while PostgreSQL is down: the epoch comes from Valkey.
    let metrics = Arc::new(Metrics::default());
    let fresh = PolicyEngine::new(
        settings(),
        h.clock.clone(),
        Some(h.source.clone() as Arc<dyn BlockSource>),
        Some(h.cache.clone() as Arc<dyn DecisionCache>),
        metrics,
    );
    h.source.down.store(true, Ordering::SeqCst);
    assert_eq!(fresh.refresh_epoch().await.unwrap(), 0);
    assert!(!fresh.epoch().is_authoritative());
    assert!(matches!(
        fresh.decide(&key()).await,
        Outcome::Decided(Decision::Block(_), DecisionSource::L2)
    ));
}

#[tokio::test]
async fn unknown_epoch_skips_valkey() {
    let h = harness();
    h.source.down.store(true, Ordering::SeqCst);
    h.cache
        .entries
        .lock()
        .unwrap()
        .insert((0, key().digest_hex()), CachedDecision { block: None });
    assert!(h.engine.refresh_epoch().await.is_err());
    assert_eq!(
        h.engine.decide(&key()).await,
        Outcome::Unknown(UnknownReason::StorageUnavailable)
    );
}

#[tokio::test]
async fn concurrent_read_cannot_repopulate_stale_decision_after_block() {
    let h = harness();
    h.engine.refresh_epoch().await.unwrap();
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    *h.source.gate.lock().unwrap() = Some(barrier.clone());
    let engine = &h.engine;
    let reader = async { engine.decide(&key()).await };
    let writer = async {
        barrier.wait().await; // reader has taken its (pre-block) snapshot
        *h.source.gate.lock().unwrap() = None;
        block(&h, None);
        commit(&h).await;
        barrier.wait().await;
    };
    let (read, ()) = tokio::join!(reader, writer);
    // The racing reader may return its old answer once...
    assert_eq!(
        read,
        Outcome::Decided(Decision::Allow, DecisionSource::Database)
    );
    settle().await;
    // ...but must not have cached it under the new epoch.
    assert!(matches!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Block(_), DecisionSource::Database)
    ));
}

#[tokio::test(start_paused = true)]
async fn total_deadline_bounds_lookup() {
    struct Slow;
    #[async_trait]
    impl BlockSource for Slow {
        async fn find_active(
            &self,
            _: &DeviceKey,
            _: Timestamp,
        ) -> Result<Option<ActiveBlock>, StoreError> {
            std::future::pending().await
        }
        async fn decision_epoch(&self) -> Result<u64, StoreError> {
            Ok(0)
        }
    }
    let mut s = settings();
    s.lookup_deadline = Duration::from_millis(50);
    let engine = PolicyEngine::new(
        s,
        Arc::new(ManualClock::new(start())),
        Some(Arc::new(Slow)),
        None,
        Arc::new(Metrics::default()),
    );
    assert_eq!(
        engine.decide(&key()).await,
        Outcome::Unknown(UnknownReason::DeadlineExceeded)
    );
}

#[tokio::test]
async fn l1_is_bounded() {
    let mut s = settings();
    s.l1_max_entries = 10;
    let h = harness_with(s);
    h.engine.refresh_epoch().await.unwrap();
    for i in 0..100 {
        h.engine
            .decide(&DeviceKey::new(format!("short{i}"), "synthetic-device-01"))
            .await;
    }
    h.engine.l1_sync().await;
    assert!(h.engine.l1_entry_count() <= 10);
}

/// Simulate a Valkey restart that lost its data (no AOF, or entries written while it was down).
fn valkey_restarted_empty(h: &Harness, epoch: Option<u64>) {
    h.cache.entries.lock().unwrap().clear();
    *h.cache.epoch.lock().unwrap() = epoch;
    h.cache.down.store(false, Ordering::SeqCst);
}

#[tokio::test]
async fn valkey_restart_during_database_outage_keeps_the_epoch_and_warm_l1() {
    let h = harness();
    h.source.epoch.store(7, Ordering::SeqCst);
    assert_eq!(h.engine.refresh_epoch().await.unwrap(), 7);
    block(&h, None);
    assert!(matches!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Block(_), DecisionSource::Database)
    ));
    settle().await;
    h.source.down.store(true, Ordering::SeqCst);
    h.cache.down.store(true, Ordering::SeqCst);
    let _ = h.engine.refresh_epoch().await;
    // Valkey comes back with no epoch key, with 0, and with an unrelated value; the periodic
    // refresh runs after each while PostgreSQL stays down.
    for restored in [None, Some(0), Some(99)] {
        valkey_restarted_empty(&h, restored);
        assert_eq!(h.engine.refresh_epoch().await.unwrap(), 7);
        assert_eq!(h.engine.epoch().get(), Some(7));
        assert!(h.engine.epoch().is_authoritative());
        assert!(matches!(
            h.engine.decide(&key()).await,
            Outcome::Decided(Decision::Block(_), DecisionSource::L1)
        ));
    }
}

#[tokio::test]
async fn known_block_stays_enforced_for_the_whole_database_outage() {
    let h = harness();
    h.engine.refresh_epoch().await.unwrap();
    block(&h, None);
    assert!(matches!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Block(_), DecisionSource::Database)
    ));
    settle().await;
    h.source.down.store(true, Ordering::SeqCst);
    // Valkey restarts and loses the L2 entry; then both L1 (5 s) and L2 (60 s) TTLs pass.
    h.cache.down.store(true, Ordering::SeqCst);
    let _ = h.engine.refresh_epoch().await;
    valkey_restarted_empty(&h, None);
    h.clock.advance(Duration::from_secs(120));
    let _ = h.engine.refresh_epoch().await;
    // Storage errors, then the open circuit breaker: the last confirmed block still holds.
    for _ in 0..5 {
        assert!(matches!(
            h.engine.decide(&key()).await,
            Outcome::Decided(Decision::Block(_), DecisionSource::StaleL1)
        ));
    }
    assert_eq!(h.engine.metrics.l1_stale_blocks.get(), 5);
    // Once PostgreSQL answers again, the authoritative answer replaces the stale one.
    h.source.down.store(false, Ordering::SeqCst);
    h.source.blocks.lock().unwrap().clear();
    h.clock.advance(Duration::from_secs(6));
    assert_eq!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Allow, DecisionSource::Database)
    );
}

#[tokio::test(start_paused = true)]
async fn known_block_is_enforced_when_the_lookup_deadline_is_exceeded() {
    struct Hanging(AtomicBool);
    #[async_trait]
    impl BlockSource for Hanging {
        async fn find_active(
            &self,
            _: &DeviceKey,
            _: Timestamp,
        ) -> Result<Option<ActiveBlock>, StoreError> {
            if self.0.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            Ok(Some(ActiveBlock::synthetic(None)))
        }
        async fn decision_epoch(&self) -> Result<u64, StoreError> {
            Ok(0)
        }
    }
    let clock = Arc::new(ManualClock::new(start()));
    let source = Arc::new(Hanging(AtomicBool::new(false)));
    let mut s = settings();
    s.database_timeout = Duration::from_secs(10);
    s.lookup_deadline = Duration::from_millis(50);
    let engine = PolicyEngine::new(
        s,
        clock.clone(),
        Some(source.clone() as Arc<dyn BlockSource>),
        None,
        Arc::new(Metrics::default()),
    );
    engine.refresh_epoch().await.unwrap();
    assert!(matches!(
        engine.decide(&key()).await,
        Outcome::Decided(Decision::Block(_), DecisionSource::Database)
    ));
    source.0.store(true, Ordering::SeqCst);
    clock.advance(Duration::from_secs(30));
    assert!(matches!(
        engine.decide(&key()).await,
        Outcome::Decided(Decision::Block(_), DecisionSource::StaleL1)
    ));
}

#[tokio::test]
async fn stale_allow_is_never_served_during_an_outage() {
    let h = harness();
    h.engine.refresh_epoch().await.unwrap();
    assert_eq!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Allow, DecisionSource::Database)
    );
    settle().await;
    h.source.down.store(true, Ordering::SeqCst);
    h.cache.down.store(true, Ordering::SeqCst);
    h.clock.advance(Duration::from_secs(10));
    assert_eq!(
        h.engine.decide(&key()).await,
        Outcome::Unknown(UnknownReason::StorageUnavailable)
    );
}

#[tokio::test]
async fn stale_block_respects_its_expiry_during_an_outage() {
    let h = harness();
    h.engine.refresh_epoch().await.unwrap();
    let exp = h.clock.now() + SignedDuration::from_secs(30);
    block(&h, Some(exp));
    assert!(matches!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Block(_), DecisionSource::Database)
    ));
    settle().await;
    h.source.down.store(true, Ordering::SeqCst);
    h.cache.down.store(true, Ordering::SeqCst);
    h.clock.advance(Duration::from_secs(10));
    assert!(matches!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Block(_), DecisionSource::StaleL1)
    ));
    h.clock.advance(Duration::from_secs(25));
    assert!(matches!(h.engine.decide(&key()).await, Outcome::Unknown(_)));
}

#[tokio::test]
async fn stale_block_of_an_older_epoch_is_never_served() {
    let h = harness();
    h.engine.refresh_epoch().await.unwrap();
    block(&h, None);
    assert!(matches!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Block(_), DecisionSource::Database)
    ));
    settle().await;
    // An unblock this process did not see (missed update) is learned by the periodic refresh.
    h.source.blocks.lock().unwrap().clear();
    h.source.epoch.store(1, Ordering::SeqCst);
    assert_eq!(h.engine.refresh_epoch().await.unwrap(), 1);
    h.source.down.store(true, Ordering::SeqCst);
    h.cache.down.store(true, Ordering::SeqCst);
    h.clock.advance(Duration::from_secs(10));
    assert_eq!(
        h.engine.decide(&key()).await,
        Outcome::Unknown(UnknownReason::StorageUnavailable)
    );
}

// ---- access policies ------------------------------------------------------------------------

/// Commit a locked policy without approved devices, as the management API does.
async fn lock(h: &Harness, enrollment_until: Option<Timestamp>) {
    let epoch = h.source.epoch.fetch_add(1, Ordering::SeqCst) + 1;
    let policy = AccessPolicy {
        id: Uuid::nil(),
        short_id: key().short_id,
        locked: true,
        allowed_hwids: vec![],
        enrollment_until,
        revision: i64::try_from(epoch).unwrap(),
        response_override: None,
        epoch,
        created_at: start(),
        updated_at: start(),
    };
    h.source
        .policies
        .lock()
        .unwrap()
        .insert(policy.short_id.clone(), policy.clone());
    h.engine
        .access_committed(epoch, &key().short_id, Some(policy))
        .await;
}

async fn verdict(h: &Harness) -> AccessVerdict {
    let k = key();
    h.engine.access(&k.short_id, Some(&k.hwid)).await
}

#[tokio::test]
async fn an_enrollment_window_ends_on_time_even_with_the_allow_cached() {
    let h = harness();
    h.engine.refresh_epoch().await.unwrap();
    // Cached in L1 and L2 before the lock, and again in L1 during the window.
    h.engine.decide(&key()).await;
    settle().await;
    assert_eq!(h.cache.entries.lock().unwrap().len(), 1);
    lock(&h, Some(h.clock.now() + SignedDuration::from_secs(2))).await;
    h.engine.decide(&key()).await;
    settle().await;
    assert_eq!(verdict(&h).await, AccessVerdict::Admitted);
    // A locked subscription's allow never reaches L2.
    assert_eq!(h.cache.entries.lock().unwrap().len(), 1);

    h.clock.advance(Duration::from_secs(2));
    // The allow is still fresh in L1, and nothing told the engine that the window ended.
    assert_eq!(
        h.engine.decide(&key()).await,
        Outcome::Decided(Decision::Allow, DecisionSource::L1)
    );
    assert!(matches!(verdict(&h).await, AccessVerdict::Denied(_)));
}

#[tokio::test]
async fn a_window_opened_before_an_outage_ends_a_denial_and_closes_during_it() {
    let h = harness();
    h.engine.refresh_epoch().await.unwrap();
    lock(&h, None).await;
    assert!(matches!(verdict(&h).await, AccessVerdict::Denied(_)));
    lock(&h, Some(h.clock.now() + SignedDuration::from_secs(60))).await;
    h.source.down.store(true, Ordering::SeqCst);
    assert_eq!(verdict(&h).await, AccessVerdict::Admitted);
    h.clock.advance(Duration::from_secs(61));
    assert!(matches!(verdict(&h).await, AccessVerdict::Denied(_)));
    assert_eq!(h.source.policy_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn before_the_first_load_the_policy_is_read_from_the_source() {
    let h = harness();
    lock(&h, None).await;
    // Another process: it knows nothing yet.
    let fresh = PolicyEngine::new(
        settings(),
        h.clock.clone(),
        Some(h.source.clone() as Arc<dyn BlockSource>),
        Some(h.cache.clone() as Arc<dyn DecisionCache>),
        Arc::new(Metrics::default()),
    );
    let k = key();
    let denied = fresh.access(&k.short_id, None).await;
    assert!(matches!(denied, AccessVerdict::Denied(_)));
    assert_eq!(fresh.access("other", None).await, AccessVerdict::Open);
    assert_eq!(h.source.policy_calls.load(Ordering::SeqCst), 2);

    h.source.down.store(true, Ordering::SeqCst);
    for _ in 0..10 {
        let unknown = fresh.access(&k.short_id, None).await;
        assert_eq!(unknown, AccessVerdict::Unknown);
    }
    // The breaker stops asking after three failures.
    assert_eq!(h.source.policy_calls.load(Ordering::SeqCst), 5);

    h.source.down.store(false, Ordering::SeqCst);
    fresh.refresh_epoch().await.unwrap();
    assert!(matches!(
        fresh.access(&k.short_id, None).await,
        AccessVerdict::Denied(_)
    ));
    assert_eq!(fresh.access("other", None).await, AccessVerdict::Open);
    assert_eq!(h.source.policy_calls.load(Ordering::SeqCst), 5);
}

#[tokio::test]
async fn after_a_restart_in_an_outage_an_l2_allow_vouches_for_an_open_subscription() {
    let h = harness();
    h.engine.refresh_epoch().await.unwrap();
    h.engine.decide(&key()).await;
    settle().await;
    h.source.down.store(true, Ordering::SeqCst);
    let fresh = PolicyEngine::new(
        settings(),
        h.clock.clone(),
        Some(h.source.clone() as Arc<dyn BlockSource>),
        Some(h.cache.clone() as Arc<dyn DecisionCache>),
        Arc::new(Metrics::default()),
    );
    let _ = fresh.refresh_epoch().await;
    assert!(!fresh.vouched_open(&key()).await);
    for source in [DecisionSource::L2, DecisionSource::L1] {
        assert_eq!(
            fresh.decide(&key()).await,
            Outcome::Decided(Decision::Allow, source)
        );
        assert!(fresh.vouched_open(&key()).await);
    }
}
