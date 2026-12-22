//! The block decision engine: bounded L1, Valkey L2, then the authoritative PostgreSQL lookup.
//!
//! Consistency model (single instance):
//! - Every committed block mutation bumps a durable *decision epoch* in PostgreSQL inside the same
//!   transaction. Cache entries are tagged with the epoch that was current *before* their source
//!   lookup started, and are only trusted while that epoch is still current. A reader racing a
//!   writer therefore can never re-populate a stale decision under the new epoch.
//! - L2 keys are namespaced by epoch, so a failed Valkey invalidation, a Valkey restart or a stale
//!   AOF restore can only surface entries of an epoch the gateway no longer trusts.
//! - When the epoch is unknown (PostgreSQL and Valkey both unreachable since startup) L2 is skipped.
//! - Outages are never cached: an unknown decision is returned as such and the caller applies
//!   `FAIL_OPEN_ENABLED`, except that a block already confirmed under the current epoch stays
//!   enforced from L1 past its TTL (allows never are); see [`PolicyEngine::decide`].
//! - Access policies (locked subscriptions) are evaluated separately, from memory; see [`access`]
//!   and [`PolicyEngine::access`]. An allow is only written to L2 for a subscription known to be
//!   open, so an L2 allow also vouches that the subscription was not locked under its epoch.

pub mod access;
pub mod breaker;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::clock::Clock;
use crate::domain::{ActiveBlock, DeviceKey};
use crate::metrics::Metrics;
use access::{AccessFingerprint, AccessIndex, AccessPolicy, AccessSnapshot, AccessVerdict};
use breaker::CircuitBreaker;

#[derive(Debug, Clone, thiserror::Error)]
pub enum StoreError {
    #[error("storage unavailable: {0}")]
    Unavailable(String),
    #[error("storage timed out")]
    Timeout,
}

/// The authoritative source of active blocks.
#[async_trait]
pub trait BlockSource: Send + Sync + 'static {
    async fn find_active(
        &self,
        key: &DeviceKey,
        now: Timestamp,
    ) -> Result<Option<ActiveBlock>, StoreError>;
    async fn decision_epoch(&self) -> Result<u64, StoreError>;

    /// The access policy of one subscription, used until the first full load succeeded.
    async fn find_access_policy(
        &self,
        _short_id: &str,
    ) -> Result<Option<AccessPolicy>, StoreError> {
        Ok(None)
    }

    /// Every locked policy, or `None` when the stored set still has the `known` fingerprint.
    async fn load_access_policies(
        &self,
        _known: Option<AccessFingerprint>,
    ) -> Result<Option<AccessSnapshot>, StoreError> {
        Ok(Some(AccessSnapshot::default()))
    }
}

/// The shared decision cache (Valkey).
#[async_trait]
pub trait DecisionCache: Send + Sync + 'static {
    async fn get(&self, epoch: u64, digest: &str) -> Result<Option<CachedDecision>, StoreError>;
    async fn put(
        &self,
        epoch: u64,
        digest: &str,
        decision: &CachedDecision,
        ttl: Duration,
    ) -> Result<(), StoreError>;
    async fn epoch(&self) -> Result<Option<u64>, StoreError>;
    async fn set_epoch(&self, epoch: u64) -> Result<(), StoreError>;
}

/// A cached decision: `block: None` means an explicit allow (negative cache).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CachedDecision {
    pub block: Option<ActiveBlock>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    Allow,
    Block(Arc<ActiveBlock>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecisionSource {
    L1,
    /// A block confirmed earlier under the current epoch, served because storage could not
    /// answer now (see [`PolicyEngine::decide`]).
    StaleL1,
    L2,
    Database,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnknownReason {
    StorageUnavailable,
    CircuitOpen,
    DeadlineExceeded,
    NotConfigured,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Decided(Decision, DecisionSource),
    Unknown(UnknownReason),
}

#[derive(Debug, Clone)]
pub struct PolicySettings {
    pub l1_ttl: Duration,
    pub l1_max_entries: u64,
    pub l2_ttl: Duration,
    pub valkey_timeout: Duration,
    pub database_timeout: Duration,
    pub lookup_deadline: Duration,
    pub breaker_failures: u32,
    pub breaker_cooldown: Duration,
}

impl PolicySettings {
    pub fn from_config(c: &crate::config::GatewayConfig) -> Self {
        Self {
            l1_ttl: c.l1_ttl,
            l1_max_entries: c.l1_max_entries,
            l2_ttl: c.l2_ttl,
            valkey_timeout: c.valkey_timeout,
            database_timeout: c.database_timeout,
            lookup_deadline: c.lookup_deadline,
            breaker_failures: c.breaker_failure_threshold,
            breaker_cooldown: c.breaker_cooldown,
        }
    }
}

/// Bound on reading every locked policy at once. Waiting for a connection is bounded separately.
const ACCESS_LOAD_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
struct L1Entry {
    epoch: Option<u64>,
    fresh_until: Duration,
    /// Copied from L2, so an allow also says that the subscription was open under `epoch`.
    from_l2: bool,
    block: Option<Arc<ActiveBlock>>,
}

/// Real-time eviction of L1 entries: allows after their TTL, blocks only by size.
struct L1Eviction {
    allow_ttl: Duration,
}

impl L1Eviction {
    fn ttl(&self, entry: &L1Entry) -> Option<Duration> {
        entry.block.is_none().then_some(self.allow_ttl)
    }
}

impl moka::Expiry<[u8; 32], L1Entry> for L1Eviction {
    fn expire_after_create(
        &self,
        _: &[u8; 32],
        entry: &L1Entry,
        _: std::time::Instant,
    ) -> Option<Duration> {
        self.ttl(entry)
    }

    fn expire_after_update(
        &self,
        _: &[u8; 32],
        entry: &L1Entry,
        _: std::time::Instant,
        _: Option<Duration>,
    ) -> Option<Duration> {
        self.ttl(entry)
    }
}

/// The decision epoch known to this process.
#[derive(Debug, Default)]
pub struct Epoch {
    value: AtomicU64,
    known: AtomicBool,
    /// Whether the value was confirmed by PostgreSQL (as opposed to read from Valkey).
    authoritative: AtomicBool,
}

impl Epoch {
    pub fn get(&self) -> Option<u64> {
        self.known
            .load(Ordering::Acquire)
            .then(|| self.value.load(Ordering::Acquire))
    }

    pub fn is_authoritative(&self) -> bool {
        self.authoritative.load(Ordering::Acquire)
    }

    /// Epochs only move forward, so commits finishing out of order or a periodic refresh racing
    /// a commit can never re-trust older cache entries. The one exception is the first
    /// authoritative value from PostgreSQL, which replaces a provisional Valkey value.
    fn set(&self, value: u64, authoritative: bool) {
        if authoritative && !self.authoritative.swap(true, Ordering::AcqRel) {
            self.value.store(value, Ordering::Release);
        } else {
            self.value.fetch_max(value, Ordering::AcqRel);
        }
        self.known.store(true, Ordering::Release);
    }
}

pub struct PolicyEngine {
    settings: PolicySettings,
    clock: Arc<dyn Clock>,
    source: Option<Arc<dyn BlockSource>>,
    cache: Option<Arc<dyn DecisionCache>>,
    l1: moka::future::Cache<[u8; 32], L1Entry>,
    epoch: Epoch,
    access: AccessIndex,
    access_breaker: CircuitBreaker,
    pub db_breaker: CircuitBreaker,
    pub cache_breaker: CircuitBreaker,
    metrics: Arc<Metrics>,
}

impl PolicyEngine {
    pub fn new(
        settings: PolicySettings,
        clock: Arc<dyn Clock>,
        source: Option<Arc<dyn BlockSource>>,
        cache: Option<Arc<dyn DecisionCache>>,
        metrics: Arc<Metrics>,
    ) -> Self {
        // Freshness is decided with the injected clock. Eviction: allows leave after their TTL,
        // blocks stay until evicted by size, so a confirmed block can still be enforced while
        // storage is down (see `decide`).
        let l1 = moka::future::Cache::builder()
            .max_capacity(settings.l1_max_entries)
            .expire_after(L1Eviction {
                allow_ttl: settings.l1_ttl.max(Duration::from_millis(1)),
            })
            .build();
        Self {
            db_breaker: CircuitBreaker::new(settings.breaker_failures, settings.breaker_cooldown),
            access_breaker: CircuitBreaker::new(
                settings.breaker_failures,
                settings.breaker_cooldown,
            ),
            cache_breaker: CircuitBreaker::new(
                settings.breaker_failures,
                settings.breaker_cooldown,
            ),
            settings,
            clock,
            source,
            cache,
            l1,
            epoch: Epoch::default(),
            access: AccessIndex::default(),
            metrics,
        }
    }

    pub fn epoch(&self) -> &Epoch {
        &self.epoch
    }

    pub fn has_cache(&self) -> bool {
        self.cache.is_some()
    }

    /// Whether every locked policy was read from PostgreSQL at least once.
    pub fn access_loaded(&self) -> bool {
        self.access.is_loaded()
    }

    /// Reload the locked policies when the stored set changed.
    async fn refresh_access(&self, source: &dyn BlockSource) {
        let known = self.access.fingerprint();
        let load = source.load_access_policies(known);
        match tokio::time::timeout(ACCESS_LOAD_TIMEOUT, load).await {
            Ok(Ok(Some(snapshot))) => self.access.install(snapshot),
            Ok(Ok(None)) => {}
            Ok(Err(_)) | Err(_) => self.metrics.access_load_errors.inc(),
        }
    }

    /// Learn the epoch from PostgreSQL (authoritative) or, failing that, from Valkey, and refresh
    /// the locked policies. The policies come first: once an epoch is trusted, the policies known
    /// here are at least as new.
    pub async fn refresh_epoch(&self) -> Result<u64, StoreError> {
        if let Some(source) = &self.source {
            self.refresh_access(source.as_ref()).await;
            match tokio::time::timeout(self.settings.database_timeout * 5, source.decision_epoch())
                .await
            {
                Ok(Ok(e)) => {
                    self.epoch.set(e, true);
                    if let Some(cache) = &self.cache {
                        let _ =
                            tokio::time::timeout(self.settings.valkey_timeout, cache.set_epoch(e))
                                .await;
                    }
                    return Ok(e);
                }
                Ok(Err(err)) => {
                    if let Some(e) = self.epoch_from_cache().await {
                        return Ok(e);
                    }
                    return Err(err);
                }
                Err(_) => {
                    if let Some(e) = self.epoch_from_cache().await {
                        return Ok(e);
                    }
                    return Err(StoreError::Timeout);
                }
            }
        }
        Err(StoreError::Unavailable("no database configured".into()))
    }

    async fn epoch_from_cache(&self) -> Option<u64> {
        if self.epoch.is_authoritative() {
            return self.epoch.get();
        }
        let cache = self.cache.as_ref()?;
        match tokio::time::timeout(self.settings.valkey_timeout, cache.epoch()).await {
            Ok(Ok(Some(e))) => {
                self.epoch.set(e, false);
                Some(e)
            }
            _ => None,
        }
    }

    /// Called after a block mutation committed with the new durable epoch.
    pub async fn committed(&self, new_epoch: u64, touched: &[DeviceKey]) {
        self.epoch.set(new_epoch, true);
        for key in touched {
            self.l1.invalidate(&key.digest()).await;
        }
        if let Some(cache) = &self.cache {
            let ok = matches!(
                tokio::time::timeout(self.settings.valkey_timeout, cache.set_epoch(new_epoch))
                    .await,
                Ok(Ok(()))
            );
            if !ok {
                self.metrics.cache_invalidation_failures.inc();
            }
        }
    }

    /// Called after an access policy change committed with the new durable epoch. `None` means the
    /// policy was removed. The policy is applied before the epoch is trusted (see
    /// [`refresh_epoch`](Self::refresh_epoch)).
    pub async fn access_committed(
        &self,
        new_epoch: u64,
        short_id: &str,
        policy: Option<AccessPolicy>,
    ) {
        self.access.apply(new_epoch, short_id, policy);
        self.committed(new_epoch, &[]).await;
    }

    /// Whether this process still enforces a lock on the subscription.
    pub fn is_locked_here(&self, short_id: &str) -> bool {
        matches!(self.access.get(short_id), Some(Some(_)))
    }

    /// Whether the subscription's access policy lets a request pass. `hwid` is `None` for a
    /// request without a usable HWID.
    ///
    /// Answered from memory, also during an outage: policies cannot change while PostgreSQL is
    /// down, and the window is compared with the clock each time. Only until the policies were
    /// read once does this query PostgreSQL, and only then can the verdict be unknown.
    pub async fn access(&self, short_id: &str, hwid: Option<&str>) -> AccessVerdict {
        let policy = match self.access.get(short_id) {
            Some(policy) => policy,
            None => match self.find_access(short_id).await {
                Some(policy) => policy.map(Arc::new),
                None => return AccessVerdict::Unknown,
            },
        };
        match policy {
            Some(p) if !p.locked => AccessVerdict::Open,
            None => AccessVerdict::Open,
            Some(p) if p.admits(hwid, self.clock.now()) => AccessVerdict::Admitted,
            Some(p) => AccessVerdict::Denied(p),
        }
    }

    async fn find_access(&self, short_id: &str) -> Option<Option<AccessPolicy>> {
        // Without a database no policy can exist.
        let Some(source) = &self.source else {
            return Some(None);
        };
        if !self.access_breaker.allow(self.clock.mono()) {
            return None;
        }
        let lookup = source.find_access_policy(short_id);
        match tokio::time::timeout(self.settings.database_timeout, lookup).await {
            Ok(Ok(policy)) => {
                self.access_breaker.success();
                Some(policy)
            }
            Ok(Err(_)) | Err(_) => {
                self.access_breaker.failure(self.clock.mono());
                None
            }
        }
    }

    /// Whether an allow for `key` came from L2 under the current epoch, which proves that the
    /// subscription was not locked. Only needed while the policies are unknown.
    pub async fn vouched_open(&self, key: &DeviceKey) -> bool {
        let epoch = self.epoch.get();
        self.l1
            .get(&key.digest())
            .await
            .is_some_and(|e| e.from_l2 && e.block.is_none() && epoch.is_some() && e.epoch == epoch)
    }

    /// Decide for `key` within the total lookup deadline.
    ///
    /// When no source can answer (storage error, open circuit, deadline), a block this process
    /// confirmed earlier under the *current* epoch is still enforced from L1, past its TTL and
    /// for as long as the entry stays in the bounded L1. This is safe because every committed
    /// mutation bumps the epoch, and while PostgreSQL is down no block can be removed. Allows are
    /// never served stale: an unknown decision still follows `FAIL_OPEN_ENABLED`.
    pub async fn decide(&self, key: &DeviceKey) -> Outcome {
        let started = std::time::Instant::now();
        let outcome = self.decide_within_deadline(key).await;
        self.metrics
            .policy_lookup_seconds
            .observe(started.elapsed());
        outcome
    }

    async fn decide_within_deadline(&self, key: &DeviceKey) -> Outcome {
        let deadline = self.settings.lookup_deadline;
        let outcome = match tokio::time::timeout(deadline, self.decide_inner(key)).await {
            Ok(outcome) => outcome,
            Err(_) => {
                self.metrics.lookup_deadline_exceeded.inc();
                Outcome::Unknown(UnknownReason::DeadlineExceeded)
            }
        };
        match outcome {
            Outcome::Unknown(reason) => match self.stale_block(key).await {
                Some(block) => {
                    self.metrics.l1_stale_blocks.inc();
                    Outcome::Decided(Decision::Block(block), DecisionSource::StaleL1)
                }
                None => Outcome::Unknown(reason),
            },
            decided => decided,
        }
    }

    /// A block held in L1 under the current epoch that has not reached its `expires_at`.
    async fn stale_block(&self, key: &DeviceKey) -> Option<Arc<ActiveBlock>> {
        let epoch = self.epoch.get()?;
        let entry = self.l1.get(&key.digest()).await?;
        let block = entry.block?;
        let now = self.clock.now();
        (entry.epoch == Some(epoch) && block.expires_at.is_none_or(|e| e > now)).then_some(block)
    }

    async fn decide_inner(&self, key: &DeviceKey) -> Outcome {
        let digest = key.digest();
        let epoch = self.epoch.get();
        let now_mono = self.clock.mono();
        let now = self.clock.now();

        // L1
        if let Some(entry) = self.l1.get(&digest).await
            && entry.epoch == epoch
            && now_mono < entry.fresh_until
            && entry
                .block
                .as_ref()
                .is_none_or(|b| b.expires_at.is_none_or(|e| e > now))
        {
            self.metrics.l1_hits.inc();
            return Outcome::Decided(to_decision(entry.block), DecisionSource::L1);
        }
        self.metrics.l1_misses.inc();

        // L2, only under a known epoch.
        let digest_hex = crate::domain::to_hex(&digest);
        if let (Some(cache), Some(ep)) = (&self.cache, epoch)
            && self.cache_breaker.allow(now_mono)
        {
            match tokio::time::timeout(self.settings.valkey_timeout, cache.get(ep, &digest_hex))
                .await
            {
                Ok(Ok(Some(cached))) => {
                    self.cache_breaker.success();
                    if cached.block.as_ref().is_none_or(|b| b.is_active_at(now)) {
                        self.metrics.l2_hits.inc();
                        let block = cached.block.map(Arc::new);
                        self.store_l1(digest, epoch, block.clone(), now, true).await;
                        return Outcome::Decided(to_decision(block), DecisionSource::L2);
                    }
                }
                Ok(Ok(None)) => {
                    self.cache_breaker.success();
                    self.metrics.l2_misses.inc();
                }
                Ok(Err(_)) | Err(_) => {
                    self.cache_breaker.failure(self.clock.mono());
                    self.metrics.l2_errors.inc();
                }
            }
        }

        // PostgreSQL
        let Some(source) = &self.source else {
            return Outcome::Unknown(UnknownReason::NotConfigured);
        };
        if !self.db_breaker.allow(self.clock.mono()) {
            self.metrics.db_circuit_open.inc();
            return Outcome::Unknown(UnknownReason::CircuitOpen);
        }
        match tokio::time::timeout(self.settings.database_timeout, source.find_active(key, now))
            .await
        {
            Ok(Ok(found)) => {
                self.db_breaker.success();
                self.metrics.db_lookups.inc();
                let block = found
                    .filter(|b| b.expires_at.is_none_or(|e| e > now))
                    .map(Arc::new);
                self.store_l1(digest, epoch, block.clone(), now, false)
                    .await;
                if let (Some(cache), Some(ep)) = (&self.cache, epoch)
                    && (block.is_some() || self.access.is_known_open(&key.short_id))
                    && let Some(ttl) = self.ttl_for(self.settings.l2_ttl, block.as_deref(), now)
                {
                    let cache = Arc::clone(cache);
                    let decision = CachedDecision {
                        block: block.as_deref().cloned(),
                    };
                    let timeout = self.settings.valkey_timeout;
                    tokio::spawn(async move {
                        let _ = tokio::time::timeout(
                            timeout,
                            cache.put(ep, &digest_hex, &decision, ttl),
                        )
                        .await;
                    });
                }
                Outcome::Decided(to_decision(block), DecisionSource::Database)
            }
            Ok(Err(_)) | Err(_) => {
                self.db_breaker.failure(self.clock.mono());
                self.metrics.db_errors.inc();
                Outcome::Unknown(UnknownReason::StorageUnavailable)
            }
        }
    }

    fn ttl_for(
        &self,
        base: Duration,
        block: Option<&ActiveBlock>,
        now: Timestamp,
    ) -> Option<Duration> {
        let mut ttl = base;
        if let Some(exp) = block.and_then(|b| b.expires_at) {
            let left = exp.duration_since(now);
            if !left.is_positive() {
                return None;
            }
            ttl = ttl.min(left.unsigned_abs());
        }
        (!ttl.is_zero()).then_some(ttl)
    }

    async fn store_l1(
        &self,
        digest: [u8; 32],
        epoch: Option<u64>,
        block: Option<Arc<ActiveBlock>>,
        now: Timestamp,
        from_l2: bool,
    ) {
        // Only cache under the epoch observed before the lookup, and only if it is still current.
        if self.epoch.get() != epoch {
            return;
        }
        if let Some(ttl) = self.ttl_for(self.settings.l1_ttl, block.as_deref(), now) {
            let fresh_until = self.clock.mono() + ttl;
            self.l1
                .insert(
                    digest,
                    L1Entry {
                        epoch,
                        fresh_until,
                        from_l2,
                        block,
                    },
                )
                .await;
        }
    }

    pub fn l1_entry_count(&self) -> u64 {
        self.l1.entry_count()
    }

    pub async fn l1_sync(&self) {
        self.l1.run_pending_tasks().await;
    }
}

fn to_decision(block: Option<Arc<ActiveBlock>>) -> Decision {
    match block {
        Some(b) => Decision::Block(b),
        None => Decision::Allow,
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod epoch_tests {
    use super::Epoch;

    #[test]
    fn epoch_never_moves_backwards_once_authoritative() {
        let e = Epoch::default();
        e.set(9, false); // provisional, from Valkey
        e.set(4, true); // first authoritative value replaces it
        assert_eq!(e.get(), Some(4));
        e.set(6, true);
        e.set(5, true); // a commit finishing out of order
        assert_eq!(e.get(), Some(6));
        e.set(2, false);
        assert_eq!(e.get(), Some(6));
    }
}
