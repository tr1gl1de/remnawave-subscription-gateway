//! Integration tests for the PostgreSQL and Valkey adapters against real servers.
//!
//! They run only when `GATEWAY_TEST_DATABASE_URL` (a migrated database: `gateway migrate --force`)
//! or `GATEWAY_TEST_REDIS_URL` is set, so `cargo test` stays green without services. Every test
//! uses random synthetic identifiers and cleans up after itself, so tests may run in parallel.

use std::time::Duration;

use app::attempts::{Attempt, AttemptStore};
use app::clock::{Clock, ManualClock};
use app::config::GatewayConfig;
use app::domain::DeviceKey;
use app::policy::access::{AccessPolicy, AccessVerdict, normalize_hwids};
use app::policy::{
    BlockSource, CachedDecision, Decision, DecisionCache, DecisionSource, Outcome, PolicyEngine,
    PolicySettings,
};
use app::storage::pg::{AccessPolicyInput, BlockInput, Pg};
use app::storage::valkey::Valkey;
use laravel::time::{SignedDuration, Timestamp};
use serde_json::json;

fn pg() -> Option<Pg> {
    let url = std::env::var("GATEWAY_TEST_DATABASE_URL").ok()?;
    Some(Pg::connect_lazy(&url, 5, Duration::from_secs(5)).expect("lazy pool"))
}

fn valkey() -> Option<Valkey> {
    let url = std::env::var("GATEWAY_TEST_REDIS_URL").ok()?;
    Some(Valkey::new(&url, Duration::from_millis(500)).expect("lazy connection"))
}

fn key() -> DeviceKey {
    DeviceKey::new(
        format!("it-{}", laravel::str::random(12)),
        format!("it-device-{}", laravel::str::random(12)),
    )
}

/// Now, at the microsecond precision PostgreSQL stores.
fn now() -> Timestamp {
    let n = Timestamp::now().as_microsecond();
    Timestamp::from_microsecond(n).unwrap()
}

#[tokio::test]
async fn pg_schema_is_ready_and_epoch_is_readable() {
    let Some(pg) = pg() else { return };
    pg.ping().await.unwrap();
    assert!(pg.schema_ready().await.unwrap());
    pg.decision_epoch().await.unwrap();
}

#[tokio::test]
async fn pg_block_lifecycle_round_trips_every_column() {
    let Some(pg) = pg() else { return };
    let k = key();
    let t0 = now();
    let input = BlockInput {
        key: k.clone(),
        reason: Some("internal only".into()),
        expires_at: Some(t0 + SignedDuration::from_hours(1)),
        response_override: Some(json!({"announce": {"text": "x"}})),
    };

    let mut tx = pg.begin().await.unwrap();
    let bumped = Pg::bump_epoch(&mut tx).await.unwrap();
    let (created, inserted) = Pg::upsert_block(&mut tx, &input, t0).await.unwrap();
    Pg::audit(
        &mut tx,
        "block",
        Some(&k),
        Some(json!({"n": 1})),
        Some("current"),
        t0,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert!(inserted);
    assert_eq!(created.version, 1);
    assert_eq!(created.short_id, k.short_id);
    assert_eq!(created.hwid, k.hwid);
    assert_eq!(created.reason.as_deref(), Some("internal only"));
    assert_eq!(created.expires_at, input.expires_at);
    assert_eq!(created.response_override, input.response_override);
    assert_eq!(created.created_at, t0);
    assert!(bumped > 0);
    assert!(pg.decision_epoch().await.unwrap() >= bumped);

    // Upsert again: same row, new version, created_at kept.
    let t1 = t0 + SignedDuration::from_secs(5);
    let mut tx = pg.begin().await.unwrap();
    let (updated, inserted) = Pg::upsert_block(
        &mut tx,
        &BlockInput {
            reason: None,
            ..input.clone()
        },
        t1,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert!(!inserted);
    assert_eq!(updated.id, created.id);
    assert_eq!(updated.version, 2);
    assert_eq!(updated.reason, None);
    assert_eq!(updated.created_at, t0);
    assert_eq!(updated.updated_at, t1);

    assert_eq!(pg.get_block(&k).await.unwrap(), Some(updated.clone()));
    let active = pg.find_active(&k, t1).await.unwrap().expect("active");
    assert_eq!(active.id, created.id);
    assert_eq!(active.version, 2);
    // Expiry is respected by the authoritative lookup.
    let later = t0 + SignedDuration::from_hours(2);
    assert_eq!(pg.find_active(&k, later).await.unwrap(), None);

    let mut tx = pg.begin().await.unwrap();
    let locked = Pg::lock_block(&mut tx, &k).await.unwrap().expect("locked");
    assert_eq!(locked.version, 2);
    let o = Pg::set_override(&mut tx, &k, None, t1).await.unwrap();
    assert_eq!(o.response_override, None);
    assert_eq!(o.version, 3);
    let deleted = Pg::delete_block(&mut tx, &k)
        .await
        .unwrap()
        .expect("deleted");
    assert_eq!(deleted.id, created.id);
    assert_eq!(Pg::delete_block(&mut tx, &k).await.unwrap(), None);
    tx.commit().await.unwrap();
    assert_eq!(pg.get_block(&k).await.unwrap(), None);
}

#[tokio::test]
async fn pg_rollback_discards_writes() {
    let Some(pg) = pg() else { return };
    let k = key();
    let mut tx = pg.begin().await.unwrap();
    Pg::upsert_block(
        &mut tx,
        &BlockInput {
            key: k.clone(),
            reason: None,
            expires_at: None,
            response_override: None,
        },
        now(),
    )
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(pg.get_block(&k).await.unwrap(), None);
}

#[tokio::test]
async fn pg_list_pages_with_a_stable_cursor_and_filter() {
    let Some(pg) = pg() else { return };
    let short_id = format!("it-{}", laravel::str::random(12));
    let t0 = now();
    let mut tx = pg.begin().await.unwrap();
    for i in 0..5 {
        let input = BlockInput {
            key: DeviceKey::new(&short_id, format!("it-device-{i:04}")),
            reason: None,
            expires_at: None,
            response_override: None,
        };
        Pg::upsert_block(&mut tx, &input, t0 + SignedDuration::from_secs(i))
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();

    let first = pg.list_blocks(Some(&short_id), None, 2).await.unwrap();
    assert_eq!(first.items.len(), 2);
    let cursor = first.next_cursor.expect("more pages");
    let second = pg
        .list_blocks(Some(&short_id), Some(cursor), 2)
        .await
        .unwrap();
    let third = pg
        .list_blocks(Some(&short_id), second.next_cursor, 2)
        .await
        .unwrap();
    assert_eq!(third.items.len(), 1);
    assert!(third.next_cursor.is_none());
    let hwids: Vec<_> = [first.items, second.items, third.items]
        .concat()
        .into_iter()
        .map(|b| b.hwid)
        .collect();
    assert_eq!(
        hwids,
        (0..5)
            .map(|i| format!("it-device-{i:04}"))
            .collect::<Vec<_>>()
    );
    // Unfiltered listing works too.
    assert!(
        !pg.list_blocks(None, None, 1)
            .await
            .unwrap()
            .items
            .is_empty()
    );

    let mut tx = pg.begin().await.unwrap();
    for i in 0..5 {
        Pg::delete_block(
            &mut tx,
            &DeviceKey::new(&short_id, format!("it-device-{i:04}")),
        )
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn pg_settings_and_auth_round_trip_inside_a_transaction() {
    let Some(pg) = pg() else { return };
    let setting = format!("it-{}", laravel::str::random(12));
    let t0 = now();
    let mut tx = pg.begin().await.unwrap();
    assert_eq!(Pg::lock_setting(&mut tx, &setting).await.unwrap(), None);
    let v1 = Pg::put_setting(&mut tx, &setting, &json!({"a": 1}), t0)
        .await
        .unwrap();
    let v2 = Pg::put_setting(&mut tx, &setting, &json!({"a": 2}), t0)
        .await
        .unwrap();
    assert_eq!((v1, v2), (1, 2));
    assert_eq!(
        Pg::lock_setting(&mut tx, &setting).await.unwrap(),
        Some((json!({"a": 2}), 2))
    );

    // The auth singleton is shared, so this part always rolls back.
    let hash = [7u8; 32];
    let previous = [9u8; 32];
    let expires = t0 + SignedDuration::from_hours(1);
    let _ = Pg::insert_auth_if_absent(&mut tx, &hash, t0).await.unwrap();
    let row = Pg::write_auth(&mut tx, &hash, Some(&previous), Some(expires), t0)
        .await
        .unwrap();
    assert_eq!(row.current_token_hash, hash);
    assert_eq!(row.previous_token_hash.as_deref(), Some(&previous[..]));
    assert_eq!(row.previous_token_expires_at, Some(expires));
    assert!(!Pg::insert_auth_if_absent(&mut tx, &hash, t0).await.unwrap());
    let locked = Pg::lock_auth(&mut tx).await.unwrap().expect("auth row");
    assert_eq!(locked.version, row.version);
    tx.rollback().await.unwrap();
    assert_eq!(pg.get_setting(&setting).await.unwrap(), None);
}

#[tokio::test]
async fn valkey_round_trips_decisions_epochs_and_ttls() {
    let Some(v) = valkey() else { return };
    v.ping().await.unwrap();
    let digest = DeviceKey::new(laravel::str::random(12), "it-device-01").digest_hex();
    let epoch = 1_000_000;

    assert_eq!(v.get(epoch, &digest).await.unwrap(), None);
    let allow = CachedDecision { block: None };
    v.put(epoch, &digest, &allow, Duration::from_secs(30))
        .await
        .unwrap();
    assert_eq!(v.get(epoch, &digest).await.unwrap(), Some(allow));
    // Epoch namespacing: another epoch never sees it.
    assert_eq!(v.get(epoch + 1, &digest).await.unwrap(), None);

    // A short TTL expires.
    let short = DeviceKey::new(laravel::str::random(12), "it-device-02").digest_hex();
    v.put(
        epoch,
        &short,
        &CachedDecision { block: None },
        Duration::from_millis(50),
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(v.get(epoch, &short).await.unwrap(), None);

    let e = v.epoch().await.unwrap().unwrap_or(0);
    v.set_epoch(e).await.unwrap();
    assert_eq!(v.epoch().await.unwrap(), Some(e));
}

#[tokio::test]
async fn policy_decides_through_real_postgres_and_valkey() {
    use std::sync::Arc;

    use app::clock::SystemClock;
    use app::metrics::Metrics;
    use app::policy::{Decision, DecisionSource, Outcome, PolicyEngine, PolicySettings};

    let (Some(pg), Some(v)) = (pg(), valkey()) else {
        return;
    };
    let k = key();
    let mut tx = pg.begin().await.unwrap();
    Pg::upsert_block(
        &mut tx,
        &BlockInput {
            key: k.clone(),
            reason: None,
            expires_at: None,
            response_override: None,
        },
        now(),
    )
    .await
    .unwrap();
    let epoch = Pg::bump_epoch(&mut tx).await.unwrap();
    tx.commit().await.unwrap();

    let settings = PolicySettings {
        l1_ttl: Duration::ZERO,
        l1_max_entries: 100,
        l2_ttl: Duration::from_secs(60),
        valkey_timeout: Duration::from_millis(100),
        database_timeout: Duration::from_millis(200),
        lookup_deadline: Duration::from_millis(300),
        breaker_failures: 5,
        breaker_cooldown: Duration::from_secs(5),
    };
    let engine = PolicyEngine::new(
        settings,
        Arc::new(SystemClock::default()),
        Some(Arc::new(pg.clone())),
        Some(Arc::new(v)),
        Arc::new(Metrics::default()),
    );
    assert!(engine.refresh_epoch().await.unwrap() >= epoch);
    let first = engine.decide(&k).await;
    assert!(
        matches!(
            first,
            Outcome::Decided(Decision::Block(_), DecisionSource::Database)
        ),
        "{first:?}"
    );
    // The L2 write is asynchronous; the next lookup finds it in Valkey.
    let mut second = engine.decide(&k).await;
    for _ in 0..20 {
        if matches!(second, Outcome::Decided(_, DecisionSource::L2)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
        second = engine.decide(&k).await;
    }
    assert!(
        matches!(
            second,
            Outcome::Decided(Decision::Block(_), DecisionSource::L2)
        ),
        "{second:?}"
    );

    let mut tx = pg.begin().await.unwrap();
    Pg::delete_block(&mut tx, &k).await.unwrap();
    let epoch = Pg::bump_epoch(&mut tx).await.unwrap();
    tx.commit().await.unwrap();
    engine.committed(epoch, std::slice::from_ref(&k)).await;
    let after = engine.decide(&k).await;
    assert!(
        matches!(
            after,
            Outcome::Decided(Decision::Allow, DecisionSource::Database)
        ),
        "{after:?}"
    );
}

// ---- access policies and connection attempts ------------------------------------------------

fn policy_input(short_id: &str, revision: i64) -> AccessPolicyInput {
    AccessPolicyInput {
        short_id: short_id.into(),
        locked: true,
        allowed_hwids: normalize_hwids(vec!["it-device-b".into(), "it-device-a".into()]),
        enrollment_until: None,
        revision,
        response_override: Some(json!({"announce": {"text": "x"}})),
    }
}

async fn put_policy(pg: &Pg, input: &AccessPolicyInput) -> AccessPolicy {
    let mut tx = pg.begin().await.unwrap();
    let epoch = Pg::bump_epoch(&mut tx).await.unwrap();
    let policy = Pg::upsert_access_policy(&mut tx, input, epoch, now())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    policy
}

async fn drop_policy(pg: &Pg, short_id: &str) -> bool {
    let mut tx = pg.begin().await.unwrap();
    Pg::bump_epoch(&mut tx).await.unwrap();
    let removed = Pg::delete_access_policy(&mut tx, short_id).await.unwrap();
    tx.commit().await.unwrap();
    removed
}

fn attempt(short_id: &str, hwid: &str, at: Timestamp) -> Attempt {
    Attempt {
        key: DeviceKey::new(short_id, hwid),
        device_model: Some("Synthetic Phone".into()),
        platform: Some("Android".into()),
        os_version: None,
        user_agent: Some("Happ/3.0".into()),
        at,
    }
}

#[tokio::test]
async fn pg_access_policy_round_trips_and_loads() {
    let Some(pg) = pg() else { return };
    let short = key().short_id;
    let input = AccessPolicyInput {
        enrollment_until: Some(now()),
        ..policy_input(&short, 1)
    };
    let stored = put_policy(&pg, &input).await;
    assert!(input.matches(&stored));
    assert_eq!(stored.allowed_hwids, ["it-device-a", "it-device-b"]);
    assert_eq!(
        pg.find_access_policy(&short).await.unwrap(),
        Some(stored.clone())
    );
    let loaded = pg.load_access_policies(None).await.unwrap().unwrap();
    assert!(loaded.epoch >= stored.epoch);
    assert!(loaded.locked.contains(&stored));

    // Unlocked: same row, newer epoch, no longer loaded.
    let unlocked = AccessPolicyInput {
        locked: false,
        ..policy_input(&short, 2)
    };
    let updated = put_policy(&pg, &unlocked).await;
    assert_eq!(updated.id, stored.id);
    assert!(updated.epoch > stored.epoch);
    let loaded = pg.load_access_policies(None).await.unwrap().unwrap();
    assert!(loaded.locked.iter().all(|p| p.short_id != short));

    assert!(drop_policy(&pg, &short).await);
    assert!(!drop_policy(&pg, &short).await);
    assert_eq!(pg.find_access_policy(&short).await.unwrap(), None);
}

#[tokio::test]
async fn pg_attempts_are_counted_per_device_and_bounded_per_subscription() {
    let Some(pg) = pg() else { return };
    let short = key().short_id;
    put_policy(&pg, &policy_input(&short, 1)).await;
    let t0 = now();
    let at = |s: i64| t0 + SignedDuration::from_secs(s);
    let hwid = |n: i64| format!("it-stranger-{n:02}");
    let since = t0 - SignedDuration::from_hours(1);
    for n in 0..20 {
        let a = attempt(&short, &hwid(n), at(n));
        pg.record_attempt(&a).await.unwrap();
    }
    // The first device repeats, so the second one is now the oldest.
    pg.record_attempt(&attempt(&short, &hwid(0), at(30)))
        .await
        .unwrap();
    let items = pg.list_attempts(&short, since).await.unwrap();
    assert_eq!(items.len(), 20);
    assert_eq!(items[0].hwid, hwid(0));
    assert_eq!(items[0].attempts, 2);
    assert_eq!(items[0].first_seen_at, at(0));
    assert_eq!(items[0].last_seen_at, at(30));
    assert_eq!(items[0].platform.as_deref(), Some("Android"));

    pg.record_attempt(&attempt(&short, &hwid(20), at(31)))
        .await
        .unwrap();
    let items = pg.list_attempts(&short, since).await.unwrap();
    assert_eq!(items.len(), 20);
    assert_eq!(items[0].hwid, hwid(20));
    assert!(items.iter().any(|i| i.hwid == hwid(0)));
    assert!(items.iter().all(|i| i.hwid != hwid(1)));

    // An approved device is not journaled any more, nor is anything without a locked policy.
    let approved = attempt(&short, "it-device-a", at(32));
    pg.record_attempt(&approved).await.unwrap();
    assert_eq!(pg.list_attempts(&short, since).await.unwrap().len(), 20);
    assert!(drop_policy(&pg, &short).await);
    pg.record_attempt(&attempt(&short, &hwid(1), at(33)))
        .await
        .unwrap();
    assert!(pg.list_attempts(&short, since).await.unwrap().is_empty());
}

#[tokio::test]
async fn pg_old_attempts_are_purged() {
    let Some(pg) = pg() else { return };
    let short = key().short_id;
    put_policy(&pg, &policy_input(&short, 1)).await;
    // Far in the past, so that other tests' attempts are never purged here.
    let old = now() - SignedDuration::from_hours(24 * 400);
    let kept = old + SignedDuration::from_hours(1);
    for (hwid, at) in [("it-stranger-1", old), ("it-stranger-2", kept)] {
        pg.record_attempt(&attempt(&short, hwid, at)).await.unwrap();
    }
    pg.purge_attempts(kept).await.unwrap();
    let items = pg.list_attempts(&short, old).await.unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].hwid, "it-stranger-2");
    drop_policy(&pg, &short).await;
}

/// The window's end is honoured with real stores although the "no block" decision is cached in
/// both L1 and L2, and without any API call.
#[tokio::test]
async fn an_enrollment_window_ends_with_real_caches() {
    let (Some(pg), Some(valkey)) = (pg(), valkey()) else {
        return;
    };
    let valkey = std::sync::Arc::new(valkey);
    let clock = std::sync::Arc::new(ManualClock::new(now()));
    let engine = PolicyEngine::new(
        PolicySettings {
            database_timeout: Duration::from_secs(5),
            valkey_timeout: Duration::from_secs(1),
            lookup_deadline: Duration::from_secs(10),
            ..PolicySettings::from_config(&GatewayConfig::for_tests("http://127.0.0.1:9"))
        },
        clock.clone(),
        Some(std::sync::Arc::new(pg.clone())),
        Some(valkey.clone()),
        Default::default(),
    );
    engine.refresh_epoch().await.unwrap();
    let k = key();
    let until = clock.now() + SignedDuration::from_secs(2);
    let policy = put_policy(
        &pg,
        &AccessPolicyInput {
            enrollment_until: Some(until),
            ..policy_input(&k.short_id, 1)
        },
    )
    .await;
    let epoch = policy.epoch;
    engine
        .access_committed(epoch, &k.short_id, Some(policy))
        .await;
    // Put the allow where a gateway without this policy would have left it.
    let allow = CachedDecision { block: None };
    let ttl = Duration::from_secs(60);
    let known = engine.epoch().get().unwrap();
    valkey
        .put(known, &k.digest_hex(), &allow, ttl)
        .await
        .unwrap();
    for source in [DecisionSource::L2, DecisionSource::L1] {
        let decided = engine.decide(&k).await;
        assert_eq!(decided, Outcome::Decided(Decision::Allow, source));
        let verdict = engine.access(&k.short_id, Some(&k.hwid)).await;
        assert_eq!(verdict, AccessVerdict::Admitted);
    }
    clock.advance(Duration::from_secs(2));
    let decided = engine.decide(&k).await;
    assert_eq!(
        decided,
        Outcome::Decided(Decision::Allow, DecisionSource::L1)
    );
    let verdict = engine.access(&k.short_id, Some(&k.hwid)).await;
    assert!(matches!(verdict, AccessVerdict::Denied(_)));
    drop_policy(&pg, &k.short_id).await;
}
