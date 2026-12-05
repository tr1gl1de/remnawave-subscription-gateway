//! Integration tests for the PostgreSQL and Valkey adapters against real servers.
//!
//! They run only when `GATEWAY_TEST_DATABASE_URL` (a migrated database: `gateway migrate --force`)
//! or `GATEWAY_TEST_REDIS_URL` is set, so `cargo test` stays green without services. Every test
//! uses random synthetic identifiers and cleans up after itself, so tests may run in parallel.

use std::time::Duration;

use app::domain::DeviceKey;
use app::policy::{BlockSource, CachedDecision, DecisionCache};
use app::storage::pg::{BlockInput, Pg};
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
