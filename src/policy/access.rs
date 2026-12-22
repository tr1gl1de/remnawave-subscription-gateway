//! Access policies: closed ("locked") subscriptions that only serve approved HWIDs.
//!
//! Locked policies are held in memory, so a request for a subscription without one costs a hash
//! lookup and nothing else, and the verdict is computed from the policy and the clock on every
//! request. The L1 and L2 decision caches only ever say "no device block": they never store that
//! a lock let a device through, so an enrollment window cannot outlive `enrollment_until` in them.
//!
//! Every policy carries the decision epoch of the commit that wrote it. Epochs order commits
//! totally, which is what keeps [`AccessIndex`] correct when a full reload races a local commit.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use laravel::str::Uuid;
use laravel::time::Timestamp;

/// A subscription's access policy as stored in PostgreSQL.
#[derive(Debug, Clone, PartialEq)]
pub struct AccessPolicy {
    /// New for every created policy, so `(id, revision)` identifies the content.
    pub id: Uuid,
    pub short_id: String,
    pub locked: bool,
    /// Sorted and without duplicates (see [`normalize_hwids`]).
    pub allowed_hwids: Vec<String>,
    /// While this is in the future, any device may enroll.
    pub enrollment_until: Option<Timestamp>,
    /// Chosen by the client; only moves forward.
    pub revision: i64,
    pub response_override: Option<serde_json::Value>,
    /// The decision epoch of the commit that wrote this version.
    pub epoch: u64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl AccessPolicy {
    /// Whether a device may pass at `now`. `None` is a request without a usable HWID.
    pub fn admits(&self, hwid: Option<&str>, now: Timestamp) -> bool {
        !self.locked
            || self.enrollment_until.is_some_and(|until| until > now)
            || hwid.is_some_and(|h| {
                self.allowed_hwids
                    .binary_search_by(|a| a.as_str().cmp(h))
                    .is_ok()
            })
    }
}

/// The canonical form of an allowlist: sorted, without duplicates.
pub fn normalize_hwids(mut hwids: Vec<String>) -> Vec<String> {
    hwids.sort_unstable();
    hwids.dedup();
    hwids
}

/// Changes whenever the stored set of policies changes: a write raises the highest epoch, and a
/// removal lowers the count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AccessFingerprint {
    pub max_epoch: i64,
    pub count: i64,
}

/// Every locked policy, as of one decision epoch.
#[derive(Debug, Clone, Default)]
pub struct AccessSnapshot {
    pub epoch: u64,
    pub fingerprint: AccessFingerprint,
    pub locked: Vec<AccessPolicy>,
}

/// The answer for one request.
#[derive(Debug, Clone, PartialEq)]
pub enum AccessVerdict {
    /// The subscription is not locked.
    Open,
    /// Locked, and this request may pass (an open window or an approved HWID).
    Admitted,
    /// Locked, and this request may not pass.
    Denied(Arc<AccessPolicy>),
    /// The policies were never read since the process started, and storage cannot answer now.
    Unknown,
}

#[derive(Debug)]
struct Entry {
    epoch: u64,
    /// `None` marks a policy that was removed or unlocked at `epoch`.
    policy: Option<Arc<AccessPolicy>>,
}

#[derive(Debug, Default)]
struct State {
    /// Epoch and fingerprint of the last full load.
    loaded: Option<(u64, AccessFingerprint)>,
    entries: HashMap<String, Entry>,
}

/// The locked policies known to this process.
#[derive(Debug, Default)]
pub struct AccessIndex {
    state: RwLock<State>,
}

impl AccessIndex {
    pub fn is_loaded(&self) -> bool {
        self.state.read().expect("access lock").loaded.is_some()
    }

    pub fn fingerprint(&self) -> Option<AccessFingerprint> {
        let state = self.state.read().expect("access lock");
        state.loaded.map(|(_, f)| f)
    }

    /// `Some(policy)` when the answer is known; the inner `None` means "not locked".
    pub fn get(&self, short_id: &str) -> Option<Option<Arc<AccessPolicy>>> {
        let state = self.state.read().expect("access lock");
        match state.entries.get(short_id) {
            Some(entry) => Some(entry.policy.clone()),
            None => state.loaded.map(|_| None),
        }
    }

    /// Whether the subscription is known to have no locked policy.
    pub fn is_known_open(&self, short_id: &str) -> bool {
        matches!(self.get(short_id), Some(None))
    }

    /// Apply a change committed at `epoch`. `None`, or an unlocked policy, opens the subscription.
    /// A change older than what is already known is ignored.
    pub fn apply(&self, epoch: u64, short_id: &str, policy: Option<AccessPolicy>) {
        let mut state = self.state.write().expect("access lock");
        if state.loaded.is_some_and(|(at, _)| epoch <= at)
            || state.entries.get(short_id).is_some_and(|e| epoch < e.epoch)
        {
            return;
        }
        let policy = policy.filter(|p| p.locked).map(Arc::new);
        state
            .entries
            .insert(short_id.to_owned(), Entry { epoch, policy });
    }

    /// Replace everything with a full load, except changes committed after it was read.
    pub fn install(&self, snapshot: AccessSnapshot) {
        let mut state = self.state.write().expect("access lock");
        if state.loaded.is_some_and(|(at, _)| snapshot.epoch < at) {
            return;
        }
        state.entries.retain(|_, e| e.epoch > snapshot.epoch);
        for policy in snapshot.locked {
            state
                .entries
                .entry(policy.short_id.clone())
                .or_insert_with(|| Entry {
                    epoch: policy.epoch,
                    policy: Some(Arc::new(policy)),
                });
        }
        state.loaded = Some((snapshot.epoch, snapshot.fingerprint));
    }
}

#[cfg(test)]
mod tests {
    use laravel::time::SignedDuration;

    use super::*;

    fn now() -> Timestamp {
        "2026-01-01T00:00:00Z".parse().unwrap()
    }

    fn policy(short_id: &str, epoch: u64) -> AccessPolicy {
        AccessPolicy {
            id: Uuid::nil(),
            short_id: short_id.into(),
            locked: true,
            allowed_hwids: normalize_hwids(vec!["device-0002".into(), "device-0001".into()]),
            enrollment_until: None,
            revision: 1,
            response_override: None,
            epoch,
            created_at: now(),
            updated_at: now(),
        }
    }

    fn snapshot(epoch: u64, locked: Vec<AccessPolicy>) -> AccessSnapshot {
        AccessSnapshot {
            epoch,
            fingerprint: AccessFingerprint::default(),
            locked,
        }
    }

    #[test]
    fn admits_approved_devices_and_everyone_during_the_window() {
        let mut p = policy("s", 1);
        assert!(p.admits(Some("device-0001"), now()));
        assert!(p.admits(Some("device-0002"), now()));
        assert!(!p.admits(Some("device-0003"), now()));
        assert!(!p.admits(None, now()));

        let until = now() + SignedDuration::from_secs(60);
        p.enrollment_until = Some(until);
        assert!(p.admits(Some("device-0003"), now()));
        assert!(p.admits(None, now()));
        // The end is exclusive.
        assert!(!p.admits(Some("device-0003"), until));

        p.locked = false;
        assert!(p.admits(None, until));
    }

    #[test]
    fn nothing_is_known_before_the_first_load_except_local_commits() {
        let index = AccessIndex::default();
        assert_eq!(index.get("s"), None);
        assert!(!index.is_known_open("s"));
        index.apply(3, "s", Some(policy("s", 3)));
        assert!(index.get("s").unwrap().is_some());
        assert_eq!(index.get("other"), None);
        index.install(snapshot(2, vec![]));
        assert!(
            index.get("s").unwrap().is_some(),
            "committed after the load"
        );
        assert!(index.is_known_open("other"));
    }

    #[test]
    fn a_reload_racing_commits_keeps_the_newest_state() {
        let index = AccessIndex::default();
        index.install(snapshot(5, vec![policy("a", 4), policy("b", 5)]));
        // Removed at 7 and changed at 8, while a load read at 6 is still on its way.
        index.apply(7, "a", None);
        index.apply(8, "b", Some(policy("b", 8)));
        index.install(snapshot(6, vec![policy("a", 4), policy("b", 5)]));
        assert!(index.is_known_open("a"));
        assert_eq!(index.get("b").unwrap().unwrap().epoch, 8);
        // Late, older news changes nothing.
        index.apply(6, "a", Some(policy("a", 6)));
        assert!(index.is_known_open("a"));
        index.install(snapshot(9, vec![policy("b", 8)]));
        index.apply(7, "a", Some(policy("a", 7)));
        assert!(index.is_known_open("a"));
        index.install(snapshot(4, vec![]));
        assert!(!index.is_known_open("b"));
    }

    #[test]
    fn an_unlocked_policy_opens_the_subscription() {
        let index = AccessIndex::default();
        index.install(snapshot(1, vec![policy("a", 1)]));
        let mut p = policy("a", 2);
        p.locked = false;
        index.apply(2, "a", Some(p));
        assert!(index.is_known_open("a"));
    }
}
