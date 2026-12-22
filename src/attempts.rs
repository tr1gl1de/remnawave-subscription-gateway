//! The journal of connection attempts refused by a locked subscription.
//!
//! The hot path only puts an attempt on a bounded queue and never waits; one background worker
//! writes the queue to PostgreSQL. A full queue or a failed write loses the attempt and counts it
//! in a metric. Nothing here is logged: attempts consist of identifiers.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use laravel::axum::http::{HeaderMap, header};
use laravel::time::{SignedDuration, Timestamp};
use tokio::sync::mpsc;

use crate::clock::Clock;
use crate::domain::DeviceKey;
use crate::metrics::Metrics;
use crate::policy::StoreError;

/// Attempts waiting to be written.
pub const QUEUE_CAPACITY: usize = 1024;
/// Repeats of one device are written at most this often.
pub const REPEAT_INTERVAL: Duration = Duration::from_secs(60);
/// Devices remembered for [`REPEAT_INTERVAL`].
const REPEAT_ENTRIES: u64 = 10_000;
/// Most devices kept per subscription; the one seen longest ago is dropped first.
pub const MAX_PER_SUBSCRIPTION: i64 = 20;
/// Attempts not repeated for this long are deleted.
pub const RETENTION: SignedDuration = SignedDuration::from_hours(30 * 24);
const PURGE_EVERY: Duration = Duration::from_secs(3600);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// What a refused device said about itself. Every field is client-controlled, and cleaned.
#[derive(Debug, Clone, PartialEq)]
pub struct Attempt {
    pub key: DeviceKey,
    pub device_model: Option<String>,
    pub platform: Option<String>,
    pub os_version: Option<String>,
    pub user_agent: Option<String>,
    pub at: Timestamp,
}

impl Attempt {
    pub fn from_headers(key: DeviceKey, headers: &HeaderMap, at: Timestamp) -> Self {
        let field = |name: &str, max: usize| {
            headers
                .get(name)
                .and_then(|v| clean(&String::from_utf8_lossy(v.as_bytes()), max))
        };
        Self {
            key,
            device_model: field("x-device-model", 128),
            platform: field("x-device-os", 64),
            os_version: field("x-ver-os", 64),
            user_agent: field(header::USER_AGENT.as_str(), 256),
            at,
        }
    }
}

/// Drop control, bidirectional and zero-width characters, trim, and cut to `max` characters.
fn clean(value: &str, max: usize) -> Option<String> {
    let kept: String = value
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                    | '\u{2060}'..='\u{206f}' | '\u{feff}')
        })
        .collect();
    let cut: String = kept.trim().chars().take(max).collect();
    let cut = cut.trim_end();
    (!cut.is_empty()).then(|| cut.to_owned())
}

/// Where attempts are written. Implemented by [`Pg`](crate::storage::pg::Pg).
#[async_trait]
pub trait AttemptStore: Send + Sync + 'static {
    /// Insert the attempt or count a repeat, keeping at most [`MAX_PER_SUBSCRIPTION`] devices.
    async fn record_attempt(&self, attempt: &Attempt) -> Result<(), StoreError>;
    /// Delete attempts last seen before `before`.
    async fn purge_attempts(&self, before: Timestamp) -> Result<(), StoreError>;
}

pub struct AttemptJournal {
    queue: mpsc::Sender<Attempt>,
    /// Taken by the worker.
    pending: Mutex<Option<mpsc::Receiver<Attempt>>>,
    recent: moka::future::Cache<[u8; 32], ()>,
    clock: Arc<dyn Clock>,
    metrics: Arc<Metrics>,
}

impl AttemptJournal {
    pub fn new(capacity: usize, clock: Arc<dyn Clock>, metrics: Arc<Metrics>) -> Self {
        let (queue, pending) = mpsc::channel(capacity);
        Self {
            queue,
            pending: Mutex::new(Some(pending)),
            recent: moka::future::Cache::builder()
                .max_capacity(REPEAT_ENTRIES)
                .time_to_live(REPEAT_INTERVAL)
                .build(),
            clock,
            metrics,
        }
    }

    /// Queue an attempt unless the same device was queued within [`REPEAT_INTERVAL`]. Never waits
    /// for storage and never fails.
    pub async fn record(&self, key: &DeviceKey, headers: &HeaderMap) {
        let digest = key.digest();
        if !self.recent.entry(digest).or_insert(()).await.is_fresh() {
            return;
        }
        let attempt = Attempt::from_headers(key.clone(), headers, self.clock.now());
        if self.queue.try_send(attempt).is_err() {
            // Not journaled, so the next attempt may try again.
            self.recent.invalidate(&digest).await;
            self.metrics.access_attempts_dropped.inc();
        }
    }

    /// Write queued attempts to `store` and purge old ones, until the journal is dropped. Only
    /// the first caller becomes the worker.
    pub async fn run(&self, store: Arc<dyn AttemptStore>) {
        let Some(mut pending) = self.pending.lock().expect("journal lock").take() else {
            return;
        };
        let mut purge = tokio::time::interval(PURGE_EVERY);
        purge.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                attempt = pending.recv() => {
                    let Some(attempt) = attempt else { return };
                    let write = store.record_attempt(&attempt);
                    match tokio::time::timeout(WRITE_TIMEOUT, write).await {
                        Ok(Ok(())) => self.metrics.access_attempts_recorded.inc(),
                        Ok(Err(_)) | Err(_) => self.metrics.access_attempts_errors.inc(),
                    }
                }
                _ = purge.tick() => {
                    let before = self.clock.now() - RETENTION;
                    let _ = tokio::time::timeout(WRITE_TIMEOUT, store.purge_attempts(before)).await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use laravel::axum::http::HeaderValue;

    use super::*;
    use crate::clock::SystemClock;

    fn key(n: usize) -> DeviceKey {
        DeviceKey::new("synthetic123", format!("synthetic-device-{n:02}"))
    }

    fn journal(capacity: usize) -> (AttemptJournal, Arc<Metrics>) {
        let metrics = Arc::new(Metrics::default());
        let clock = Arc::new(SystemClock::default());
        (
            AttemptJournal::new(capacity, clock, Arc::clone(&metrics)),
            metrics,
        )
    }

    fn queued(j: &AttemptJournal) -> Vec<Attempt> {
        let mut guard = j.pending.lock().unwrap();
        let rx = guard.as_mut().unwrap();
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    }

    #[test]
    fn fields_are_cleaned_and_cut() {
        assert_eq!(clean(" a\u{7}b\u{202e}c ", 10).as_deref(), Some("abc"));
        assert_eq!(clean("\t \u{200b}", 10), None);
        assert_eq!(clean(&"я".repeat(300), 256).unwrap().chars().count(), 256);

        let mut h = HeaderMap::new();
        h.insert("x-device-os", HeaderValue::from_static("iOS"));
        h.insert("x-ver-os", HeaderValue::from_static("26.1"));
        h.insert(
            "x-device-model",
            HeaderValue::from_bytes("Модель\t1".as_bytes()).unwrap(),
        );
        h.insert("user-agent", HeaderValue::from_static("Happ/3.0"));
        let a = Attempt::from_headers(key(1), &h, Timestamp::now());
        assert_eq!(a.platform.as_deref(), Some("iOS"));
        assert_eq!(a.os_version.as_deref(), Some("26.1"));
        assert_eq!(a.device_model.as_deref(), Some("Модель1"));
        assert_eq!(a.user_agent.as_deref(), Some("Happ/3.0"));
    }

    #[tokio::test]
    async fn repeats_within_a_minute_are_queued_once() {
        let (j, _) = journal(8);
        for _ in 0..5 {
            j.record(&key(1), &HeaderMap::new()).await;
        }
        j.record(&key(2), &HeaderMap::new()).await;
        assert_eq!(queued(&j).len(), 2);
    }

    #[tokio::test]
    async fn a_full_queue_drops_with_a_metric_and_allows_a_retry() {
        let (j, metrics) = journal(1);
        j.record(&key(1), &HeaderMap::new()).await;
        j.record(&key(2), &HeaderMap::new()).await;
        assert_eq!(metrics.access_attempts_dropped.get(), 1);
        assert_eq!(queued(&j)[0].key, key(1));
        j.record(&key(2), &HeaderMap::new()).await;
        assert_eq!(queued(&j)[0].key, key(2));
    }
}
