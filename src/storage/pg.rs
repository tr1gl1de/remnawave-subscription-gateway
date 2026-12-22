//! PostgreSQL repositories on the framework's database layer (`laravel::db`). PostgreSQL is
//! authoritative; every mutation commits with its audit record and a decision-epoch bump before it
//! is acknowledged.
//!
//! Queries use `db::query!`, which binds every captured value as a parameter. The connection is a
//! framework [`AnyConnection`]: lazy (its pool opens on the first query, so startup never waits on
//! PostgreSQL) and bounded by its pool's acquire timeout. The policy engine adds the hot path's
//! hard per-lookup timeout, which includes pool acquisition, on top.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use laravel::config::database::{ConnectionConfig, Database};
use laravel::db::{self, AnyConnection, AnyRow, AnyTransaction, DatabaseManager};
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde_json::Value;

use crate::attempts::{Attempt, AttemptStore, MAX_PER_SUBSCRIPTION};
use crate::domain::{ActiveBlock, BlockRecord, DeviceKey};
use crate::policy::access::{AccessFingerprint, AccessPolicy, AccessSnapshot};
use crate::policy::{BlockSource, StoreError};

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("database unavailable: {0}")]
    Unavailable(String),
    #[error("not found")]
    NotFound,
    #[error("version conflict")]
    Conflict,
}

impl From<laravel::Error> for DbError {
    fn from(e: laravel::Error) -> Self {
        Self::Unavailable(e.to_string())
    }
}

fn unavailable(e: laravel::Error) -> StoreError {
    StoreError::Unavailable(e.to_string())
}

/// The `app_settings` key of the global blocked-response layer. A missing row (or version 0) means
/// the built-in defaults.
pub const GLOBAL_SETTINGS_KEY: &str = "blocked_response";

/// The name of the gateway's connection in a standalone [`DatabaseManager`].
const CONNECTION: &str = "gateway";

#[derive(Clone)]
pub struct Pg {
    conn: AnyConnection,
    /// Keeps a standalone manager's pools alive; `None` for the application's connection.
    _manager: Option<Arc<DatabaseManager>>,
}

/// Input for creating or updating a block.
#[derive(Debug, Clone)]
pub struct BlockInput {
    pub key: DeviceKey,
    pub reason: Option<String>,
    pub expires_at: Option<Timestamp>,
    pub response_override: Option<Value>,
}

/// Input for replacing an access policy.
#[derive(Debug, Clone)]
pub struct AccessPolicyInput {
    pub short_id: String,
    pub locked: bool,
    /// Sorted and without duplicates.
    pub allowed_hwids: Vec<String>,
    pub enrollment_until: Option<Timestamp>,
    pub revision: i64,
    pub response_override: Option<Value>,
}

impl AccessPolicyInput {
    /// Whether `stored` already has this content.
    pub fn matches(&self, stored: &AccessPolicy) -> bool {
        self.locked == stored.locked
            && self.allowed_hwids == stored.allowed_hwids
            && self.enrollment_until == stored.enrollment_until
            && self.response_override == stored.response_override
    }
}

/// A journaled connection attempt, as the management API returns it.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttemptRecord {
    pub hwid: String,
    pub device_model: Option<String>,
    pub platform: Option<String>,
    pub os_version: Option<String>,
    pub user_agent: Option<String>,
    pub attempts: i64,
    pub first_seen_at: Timestamp,
    pub last_seen_at: Timestamp,
}

#[derive(Debug, Clone)]
pub struct Page {
    pub items: Vec<BlockRecord>,
    pub next_cursor: Option<(Timestamp, Uuid)>,
}

#[derive(Debug, Clone)]
pub struct AuthRow {
    pub current_token_hash: Vec<u8>,
    pub previous_token_hash: Option<Vec<u8>>,
    pub previous_token_expires_at: Option<Timestamp>,
    pub version: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

fn block_from_row(row: &AnyRow) -> laravel::Result<BlockRecord> {
    Ok(BlockRecord {
        id: row.try_get("id")?,
        short_id: row.try_get("short_id")?,
        hwid: row.try_get("hwid")?,
        reason: row.try_get("reason")?,
        expires_at: row.try_get("expires_at")?,
        response_override: row.try_get("response_override")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
        version: row.try_get("version")?,
    })
}

fn policy_from_row(row: &AnyRow) -> laravel::Result<AccessPolicy> {
    let allowed: Value = row.try_get("allowed_hwids")?;
    Ok(AccessPolicy {
        id: row.try_get("id")?,
        short_id: row.try_get("short_id")?,
        locked: row.try_get("locked")?,
        allowed_hwids: serde_json::from_value(allowed)
            .map_err(|_| laravel::Error::msg("allowed_hwids is not a list of strings"))?,
        enrollment_until: row.try_get("enrollment_until")?,
        revision: row.try_get("revision")?,
        response_override: row.try_get("response_override")?,
        epoch: u64::try_from(row.try_get::<i64>("epoch")?).unwrap_or(0),
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn policies(row: Option<AnyRow>) -> Result<Option<AccessPolicy>, DbError> {
    Ok(row.as_ref().map(policy_from_row).transpose()?)
}

fn auth_from_row(row: &AnyRow) -> laravel::Result<AuthRow> {
    Ok(AuthRow {
        current_token_hash: row.try_get("current_token_hash")?,
        previous_token_hash: row.try_get("previous_token_hash")?,
        previous_token_expires_at: row.try_get("previous_token_expires_at")?,
        version: row.try_get("version")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn blocks(rows: Option<AnyRow>) -> Result<Option<BlockRecord>, DbError> {
    Ok(rows.as_ref().map(block_from_row).transpose()?)
}

fn setting(row: Option<AnyRow>) -> Result<Option<(Value, i64)>, DbError> {
    Ok(match row {
        Some(r) => Some((r.try_get("value")?, r.try_get("version")?)),
        None => None,
    })
}

pub type Tx = AnyTransaction<'static>;

impl Pg {
    /// Use an existing framework connection, such as the application's
    /// `DatabaseManager::default_connection()`.
    pub fn new(conn: AnyConnection) -> Self {
        Self {
            conn,
            _manager: None,
        }
    }

    /// A dedicated lazy pool: nothing connects until the first query, so startup never waits on
    /// PostgreSQL. Acquiring a connection, including opening one, waits at most `acquire_timeout`.
    pub fn connect_lazy(
        url: &str,
        max_connections: u32,
        acquire_timeout: Duration,
    ) -> Result<Self, DbError> {
        let config = connection_config(url, max_connections, acquire_timeout);
        let manager = Arc::new(DatabaseManager::new(
            &Database {
                default: CONNECTION.to_owned(),
                connections: [(CONNECTION.to_owned(), config)].into(),
            },
            ".",
        ));
        let conn = manager.default_connection()?;
        Ok(Self {
            conn,
            _manager: Some(manager),
        })
    }

    pub fn connection(&self) -> &AnyConnection {
        &self.conn
    }

    pub async fn begin(&self) -> Result<Tx, DbError> {
        Ok(self.conn.begin().await?)
    }

    pub async fn ping(&self) -> Result<(), DbError> {
        db::query!(self.conn, "SELECT 1").statement().await?;
        Ok(())
    }

    /// Whether every gateway table exists (migrations ran).
    pub async fn schema_ready(&self) -> Result<bool, DbError> {
        let n = db::query!(
            self.conn,
            "SELECT count(*) FROM information_schema.tables WHERE table_schema = current_schema() \
             AND table_name IN ('blocked_devices','app_settings','audit_logs','management_auth','gateway_state',\
             'subscription_access_policies','subscription_access_attempts')"
        )
        .scalar::<i64>()
        .await?
        .unwrap_or(0);
        if n != 7 {
            return Ok(false);
        }
        let seeded = db::query!(self.conn, "SELECT 1 FROM gateway_state WHERE id = 1")
            .select_one()
            .await?;
        Ok(seeded.is_some())
    }

    // ---- epoch & audit -------------------------------------------------------------------

    pub async fn bump_epoch(tx: &mut Tx) -> Result<u64, DbError> {
        let epoch = db::query!(
            tx,
            "UPDATE gateway_state SET decision_epoch = decision_epoch + 1 WHERE id = 1 RETURNING decision_epoch"
        )
        .update_returning()
        .await?
        .ok_or(DbError::NotFound)?
        .try_get::<i64>("decision_epoch")?;
        Ok(u64::try_from(epoch).unwrap_or(0))
    }

    pub async fn audit(
        tx: &mut Tx,
        operation: &str,
        target: Option<&DeviceKey>,
        metadata: Option<Value>,
        token_slot: Option<&str>,
        now: Timestamp,
    ) -> Result<(), DbError> {
        let target = target.map(DeviceKey::digest_hex);
        db::query!(
            tx,
            "INSERT INTO audit_logs (operation, target_digest, metadata, token_slot, created_at) \
             VALUES ({operation}, {target}, {metadata}, {token_slot}, {now})"
        )
        .insert()
        .await?;
        Ok(())
    }

    // ---- blocks --------------------------------------------------------------------------

    pub async fn upsert_block(
        tx: &mut Tx,
        input: &BlockInput,
        now: Timestamp,
    ) -> Result<(BlockRecord, bool), DbError> {
        let id = laravel::str::uuid();
        let (short_id, hwid) = (&input.key.short_id, &input.key.hwid);
        let (reason, expires_at, response_override) =
            (&input.reason, input.expires_at, &input.response_override);
        let row = db::query!(
            tx,
            "INSERT INTO blocked_devices (id, short_id, hwid, reason, expires_at, response_override, created_at, updated_at, version) \
             VALUES ({id}, {short_id}, {hwid}, {reason}, {expires_at}, {response_override}, {now}, {now}, 1) \
             ON CONFLICT (short_id, hwid) DO UPDATE SET reason = EXCLUDED.reason, expires_at = EXCLUDED.expires_at, \
               response_override = EXCLUDED.response_override, updated_at = EXCLUDED.updated_at, \
               version = blocked_devices.version + 1 \
             RETURNING id, short_id, hwid, reason, expires_at, response_override, created_at, updated_at, version, \
               (xmax = 0) AS inserted"
        )
        .insert_returning()
        .await?
        .ok_or(DbError::NotFound)?;
        Ok((block_from_row(&row)?, row.try_get("inserted")?))
    }

    pub async fn delete_block(
        tx: &mut Tx,
        key: &DeviceKey,
    ) -> Result<Option<BlockRecord>, DbError> {
        let (short_id, hwid) = (&key.short_id, &key.hwid);
        blocks(
            db::query!(
                tx,
                "DELETE FROM blocked_devices WHERE short_id = {short_id} AND hwid = {hwid} \
                 RETURNING id, short_id, hwid, reason, expires_at, response_override, created_at, updated_at, version"
            )
            .delete_returning()
            .await?,
        )
    }

    pub async fn get_block(&self, key: &DeviceKey) -> Result<Option<BlockRecord>, DbError> {
        let (short_id, hwid) = (&key.short_id, &key.hwid);
        blocks(
            db::query!(
                self.conn,
                "SELECT id, short_id, hwid, reason, expires_at, response_override, created_at, updated_at, version \
                 FROM blocked_devices WHERE short_id = {short_id} AND hwid = {hwid}"
            )
            .select_one()
            .await?,
        )
    }

    pub async fn lock_block(tx: &mut Tx, key: &DeviceKey) -> Result<Option<BlockRecord>, DbError> {
        let (short_id, hwid) = (&key.short_id, &key.hwid);
        blocks(
            db::query!(
                tx,
                "SELECT id, short_id, hwid, reason, expires_at, response_override, created_at, updated_at, version \
                 FROM blocked_devices WHERE short_id = {short_id} AND hwid = {hwid} FOR UPDATE"
            )
            .select_one()
            .await?,
        )
    }

    pub async fn set_override(
        tx: &mut Tx,
        key: &DeviceKey,
        value: Option<&Value>,
        now: Timestamp,
    ) -> Result<BlockRecord, DbError> {
        let (short_id, hwid) = (&key.short_id, &key.hwid);
        let value = value.cloned();
        blocks(
            db::query!(
                tx,
                "UPDATE blocked_devices SET response_override = {value}, updated_at = {now}, version = version + 1 \
                 WHERE short_id = {short_id} AND hwid = {hwid} \
                 RETURNING id, short_id, hwid, reason, expires_at, response_override, created_at, updated_at, version"
            )
            .update_returning()
            .await?,
        )?
        .ok_or(DbError::NotFound)
    }

    pub async fn list_blocks(
        &self,
        short_id: Option<&str>,
        after: Option<(Timestamp, Uuid)>,
        limit: u32,
    ) -> Result<Page, DbError> {
        let after_at = after.map(|(t, _)| t);
        let after_id = after.map_or(Uuid::nil(), |(_, id)| id);
        let fetch = i64::from(limit) + 1;
        let rows = db::query!(
            self.conn,
            "SELECT id, short_id, hwid, reason, expires_at, response_override, created_at, updated_at, version \
             FROM blocked_devices \
             WHERE ({short_id}::text IS NULL OR short_id = {short_id}) \
               AND ({after_at}::timestamp IS NULL OR (created_at, id) > ({after_at}::timestamp, {after_id})) \
             ORDER BY created_at, id LIMIT {fetch}"
        )
        .select()
        .await?;
        let mut items = rows
            .iter()
            .map(block_from_row)
            .collect::<laravel::Result<Vec<_>>>()?;
        let next_cursor = if items.len() > limit as usize {
            items.truncate(limit as usize);
            items.last().map(|b| (b.created_at, b.id))
        } else {
            None
        };
        Ok(Page { items, next_cursor })
    }

    // ---- access policies -----------------------------------------------------------------

    pub async fn get_access_policy(&self, short_id: &str) -> Result<Option<AccessPolicy>, DbError> {
        policies(
            db::query!(
                self.conn,
                "SELECT * FROM subscription_access_policies WHERE short_id = {short_id}"
            )
            .select_one()
            .await?,
        )
    }

    pub async fn lock_access_policy(
        tx: &mut Tx,
        short_id: &str,
    ) -> Result<Option<AccessPolicy>, DbError> {
        policies(
            db::query!(
                tx,
                "SELECT * FROM subscription_access_policies WHERE short_id = {short_id} FOR UPDATE"
            )
            .select_one()
            .await?,
        )
    }

    /// Replace the policy. The caller checked the revision under the row lock.
    pub async fn upsert_access_policy(
        tx: &mut Tx,
        input: &AccessPolicyInput,
        epoch: u64,
        now: Timestamp,
    ) -> Result<AccessPolicy, DbError> {
        let id = laravel::str::uuid();
        let epoch = i64::try_from(epoch).unwrap_or(i64::MAX);
        let allowed = Value::from(input.allowed_hwids.clone());
        let (short_id, locked, enrollment_until, revision, response_override) = (
            &input.short_id,
            input.locked,
            input.enrollment_until,
            input.revision,
            &input.response_override,
        );
        policies(
            db::query!(
                tx,
                "INSERT INTO subscription_access_policies \
                   (id, short_id, locked, allowed_hwids, enrollment_until, revision, response_override, epoch, created_at, updated_at) \
                 VALUES ({id}, {short_id}, {locked}, {allowed}, {enrollment_until}, {revision}, {response_override}, {epoch}, {now}, {now}) \
                 ON CONFLICT (short_id) DO UPDATE SET locked = EXCLUDED.locked, allowed_hwids = EXCLUDED.allowed_hwids, \
                   enrollment_until = EXCLUDED.enrollment_until, revision = EXCLUDED.revision, \
                   response_override = EXCLUDED.response_override, epoch = EXCLUDED.epoch, updated_at = EXCLUDED.updated_at \
                 RETURNING *"
            )
            .insert_returning()
            .await?,
        )?
        .ok_or(DbError::NotFound)
    }

    /// Remove the policy and its attempts. The policy goes first: it waits for a journal write in
    /// progress, whose attempt is then removed too.
    pub async fn delete_access_policy(tx: &mut Tx, short_id: &str) -> Result<bool, DbError> {
        let r = db::query!(
            tx,
            "DELETE FROM subscription_access_policies WHERE short_id = {short_id}"
        )
        .delete()
        .await?;
        db::query!(
            tx,
            "DELETE FROM subscription_access_attempts WHERE short_id = {short_id}"
        )
        .delete()
        .await?;
        Ok(r > 0)
    }

    // ---- connection attempts -------------------------------------------------------------

    /// Attempts seen since `since`, most recent first.
    pub async fn list_attempts(
        &self,
        short_id: &str,
        since: Timestamp,
    ) -> Result<Vec<AttemptRecord>, DbError> {
        let rows = db::query!(
            self.conn,
            "SELECT hwid, device_model, platform, os_version, user_agent, attempts, first_seen_at, last_seen_at \
             FROM subscription_access_attempts WHERE short_id = {short_id} AND last_seen_at >= {since} \
             ORDER BY last_seen_at DESC, id DESC"
        )
        .select()
        .await?;
        Ok(rows
            .iter()
            .map(|r| {
                Ok(AttemptRecord {
                    hwid: r.try_get("hwid")?,
                    device_model: r.try_get("device_model")?,
                    platform: r.try_get("platform")?,
                    os_version: r.try_get("os_version")?,
                    user_agent: r.try_get("user_agent")?,
                    attempts: r.try_get("attempts")?,
                    first_seen_at: r.try_get("first_seen_at")?,
                    last_seen_at: r.try_get("last_seen_at")?,
                })
            })
            .collect::<laravel::Result<Vec<_>>>()?)
    }

    /// Remove the attempts of one device, or of every device. Returns how many devices.
    pub async fn delete_attempts(
        &self,
        short_id: &str,
        hwid: Option<&str>,
    ) -> Result<u64, DbError> {
        let r = db::query!(
            self.conn,
            "DELETE FROM subscription_access_attempts \
             WHERE short_id = {short_id} AND ({hwid}::text IS NULL OR hwid = {hwid})"
        )
        .delete()
        .await?;
        Ok(r)
    }

    async fn write_attempt(&self, attempt: &Attempt) -> Result<(), DbError> {
        let (short_id, hwid) = (&attempt.key.short_id, &attempt.key.hwid);
        let (model, platform, os, agent) = (
            &attempt.device_model,
            &attempt.platform,
            &attempt.os_version,
            &attempt.user_agent,
        );
        let at = attempt.at;
        let mut tx = self.begin().await?;
        // The policy row serializes writers of one subscription. The policy may have been removed
        // or changed since the request was refused: then there is nothing left to journal.
        let refused = db::query!(
            tx,
            "SELECT 1 FROM subscription_access_policies \
             WHERE short_id = {short_id} AND locked AND NOT (allowed_hwids @> to_jsonb({hwid}::text)) FOR UPDATE"
        )
        .select_one()
        .await?;
        if refused.is_none() {
            return Ok(());
        }
        db::query!(
            tx,
            "INSERT INTO subscription_access_attempts \
               (short_id, hwid, device_model, platform, os_version, user_agent, attempts, first_seen_at, last_seen_at) \
             VALUES ({short_id}, {hwid}, {model}, {platform}, {os}, {agent}, 1, {at}, {at}) \
             ON CONFLICT (short_id, hwid) DO UPDATE SET device_model = EXCLUDED.device_model, \
               platform = EXCLUDED.platform, os_version = EXCLUDED.os_version, user_agent = EXCLUDED.user_agent, \
               attempts = subscription_access_attempts.attempts + 1, last_seen_at = EXCLUDED.last_seen_at"
        )
        .insert()
        .await?;
        db::query!(
            tx,
            "DELETE FROM subscription_access_attempts WHERE id IN (\
               SELECT id FROM subscription_access_attempts WHERE short_id = {short_id} \
               ORDER BY last_seen_at DESC, id DESC OFFSET {MAX_PER_SUBSCRIPTION})"
        )
        .delete()
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// The access tables don't exist before their migration ran, so no policy can exist either.
    async fn access_table_missing(&self) -> bool {
        db::query!(
            self.conn,
            "SELECT to_regclass('subscription_access_policies') IS NULL"
        )
        .scalar::<bool>()
        .await
        .is_ok_and(|missing| missing == Some(true))
    }

    // ---- settings ------------------------------------------------------------------------

    pub async fn get_setting(&self, key: &str) -> Result<Option<(Value, i64)>, DbError> {
        setting(
            db::query!(
                self.conn,
                "SELECT value, version FROM app_settings WHERE key = {key}"
            )
            .select_one()
            .await?,
        )
    }

    pub async fn lock_setting(tx: &mut Tx, key: &str) -> Result<Option<(Value, i64)>, DbError> {
        setting(
            db::query!(
                tx,
                "SELECT value, version FROM app_settings WHERE key = {key} FOR UPDATE"
            )
            .select_one()
            .await?,
        )
    }

    /// Lock a settings row for a read-modify-write, creating an empty version-0 row first, so
    /// that concurrent first writes serialize on the row too. Returns the layer and version.
    pub async fn lock_setting_or_empty(
        tx: &mut Tx,
        key: &str,
        now: Timestamp,
    ) -> Result<(Value, i64), DbError> {
        let empty = Value::Object(Default::default());
        db::query!(
            tx,
            "INSERT INTO app_settings (key, value, version, created_at, updated_at) \
             VALUES ({key}, {empty}, 0, {now}, {now}) ON CONFLICT (key) DO NOTHING"
        )
        .insert()
        .await?;
        Self::lock_setting(tx, key).await?.ok_or(DbError::NotFound)
    }

    pub async fn put_setting(
        tx: &mut Tx,
        key: &str,
        value: &Value,
        now: Timestamp,
    ) -> Result<i64, DbError> {
        let version = db::query!(
            tx,
            "INSERT INTO app_settings (key, value, version, created_at, updated_at) VALUES ({key}, {value}, 1, {now}, {now}) \
             ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, version = app_settings.version + 1, updated_at = EXCLUDED.updated_at \
             RETURNING version"
        )
        .insert_returning()
        .await?
        .ok_or(DbError::NotFound)?
        .try_get("version")?;
        Ok(version)
    }

    // ---- management auth -----------------------------------------------------------------

    pub async fn get_auth(&self) -> Result<Option<AuthRow>, DbError> {
        let row = db::query!(self.conn, "SELECT * FROM management_auth WHERE id = 1")
            .select_one()
            .await?;
        Ok(row.as_ref().map(auth_from_row).transpose()?)
    }

    pub async fn lock_auth(tx: &mut Tx) -> Result<Option<AuthRow>, DbError> {
        let row = db::query!(tx, "SELECT * FROM management_auth WHERE id = 1 FOR UPDATE")
            .select_one()
            .await?;
        Ok(row.as_ref().map(auth_from_row).transpose()?)
    }

    /// Insert the auth row only when absent. Returns whether it was inserted.
    pub async fn insert_auth_if_absent(
        tx: &mut Tx,
        hash: &[u8],
        now: Timestamp,
    ) -> Result<bool, DbError> {
        let r = db::query!(
            tx,
            "INSERT INTO management_auth (id, current_token_hash, version, created_at, updated_at) \
             VALUES (1, {hash}, 1, {now}, {now}) ON CONFLICT (id) DO NOTHING"
        )
        .insert()
        .await?;
        Ok(r.rows_affected() == 1)
    }

    pub async fn write_auth(
        tx: &mut Tx,
        current: &[u8],
        previous: Option<&[u8]>,
        previous_expires_at: Option<Timestamp>,
        now: Timestamp,
    ) -> Result<AuthRow, DbError> {
        let row = db::query!(
            tx,
            "INSERT INTO management_auth (id, current_token_hash, previous_token_hash, previous_token_expires_at, version, created_at, updated_at) \
             VALUES (1, {current}, {previous}, {previous_expires_at}, 1, {now}, {now}) \
             ON CONFLICT (id) DO UPDATE SET current_token_hash = EXCLUDED.current_token_hash, \
               previous_token_hash = EXCLUDED.previous_token_hash, previous_token_expires_at = EXCLUDED.previous_token_expires_at, \
               version = management_auth.version + 1, updated_at = EXCLUDED.updated_at \
             RETURNING *"
        )
        .insert_returning()
        .await?
        .ok_or(DbError::NotFound)?;
        Ok(auth_from_row(&row)?)
    }
}

/// The framework connection settings for the gateway's pool.
pub fn connection_config(
    url: &str,
    max_connections: u32,
    acquire_timeout: Duration,
) -> ConnectionConfig {
    ConnectionConfig::new(url)
        .max_connections(max_connections)
        .acquire_timeout(acquire_timeout)
        .idle_timeout(Duration::from_secs(300))
}

#[async_trait]
impl BlockSource for Pg {
    async fn find_active(
        &self,
        key: &DeviceKey,
        now: Timestamp,
    ) -> Result<Option<ActiveBlock>, StoreError> {
        let (short_id, hwid) = (&key.short_id, &key.hwid);
        let row = db::query!(
            self.conn,
            "SELECT id, expires_at, response_override, version FROM blocked_devices \
             WHERE short_id = {short_id} AND hwid = {hwid} AND (expires_at IS NULL OR expires_at > {now})"
        )
        .select_one()
        .await
        .map_err(unavailable)?;
        row.map(|r| -> laravel::Result<ActiveBlock> {
            Ok(ActiveBlock {
                id: r.try_get("id")?,
                expires_at: r.try_get("expires_at")?,
                response_override: r.try_get("response_override")?,
                version: r.try_get("version")?,
            })
        })
        .transpose()
        .map_err(unavailable)
    }

    async fn decision_epoch(&self) -> Result<u64, StoreError> {
        let e = db::query!(
            self.conn,
            "SELECT decision_epoch FROM gateway_state WHERE id = 1"
        )
        .scalar::<i64>()
        .await
        .map_err(unavailable)?
        .ok_or_else(|| StoreError::Unavailable("gateway_state is not seeded".into()))?;
        Ok(u64::try_from(e).unwrap_or(0))
    }

    async fn find_access_policy(&self, short_id: &str) -> Result<Option<AccessPolicy>, StoreError> {
        match self.get_access_policy(short_id).await {
            Ok(policy) => Ok(policy),
            Err(_) if self.access_table_missing().await => Ok(None),
            Err(e) => Err(StoreError::Unavailable(e.to_string())),
        }
    }

    async fn load_access_policies(
        &self,
        known: Option<AccessFingerprint>,
    ) -> Result<Option<AccessSnapshot>, StoreError> {
        let fingerprint = |row: &AnyRow| -> laravel::Result<AccessFingerprint> {
            Ok(AccessFingerprint {
                max_epoch: row.try_get("max_epoch")?,
                count: row.try_get("policies")?,
            })
        };
        let current = db::query!(
            self.conn,
            "SELECT coalesce(max(epoch), 0) AS max_epoch, count(*) AS policies FROM subscription_access_policies"
        )
        .select_one()
        .await
        .map_err(unavailable)?
        .ok_or_else(|| StoreError::Unavailable("no aggregate row".into()))?;
        if known == Some(fingerprint(&current).map_err(unavailable)?) {
            return Ok(None);
        }
        // One statement, so everything comes from the same database snapshot.
        let rows = db::query!(
            self.conn,
            "SELECT s.decision_epoch, f.max_epoch, f.policies, p.* FROM gateway_state s \
             CROSS JOIN (SELECT coalesce(max(epoch), 0) AS max_epoch, count(*) AS policies \
                         FROM subscription_access_policies) f \
             LEFT JOIN subscription_access_policies p ON p.locked WHERE s.id = 1"
        )
        .select()
        .await
        .map_err(unavailable)?;
        let Some(first) = rows.first() else {
            return Err(StoreError::Unavailable(
                "gateway_state is not seeded".into(),
            ));
        };
        let epoch: i64 = first.try_get("decision_epoch").map_err(unavailable)?;
        let mut locked = Vec::with_capacity(rows.len());
        for row in &rows {
            // The single all-null row of the outer join when nothing is locked.
            let id: Option<Uuid> = row.try_get("id").map_err(unavailable)?;
            if id.is_some() {
                locked.push(policy_from_row(row).map_err(unavailable)?);
            }
        }
        Ok(Some(AccessSnapshot {
            epoch: u64::try_from(epoch).unwrap_or(0),
            fingerprint: fingerprint(first).map_err(unavailable)?,
            locked,
        }))
    }
}

#[async_trait]
impl AttemptStore for Pg {
    async fn record_attempt(&self, attempt: &Attempt) -> Result<(), StoreError> {
        self.write_attempt(attempt)
            .await
            .map_err(|e| StoreError::Unavailable(e.to_string()))
    }

    async fn purge_attempts(&self, before: Timestamp) -> Result<(), StoreError> {
        db::query!(
            self.conn,
            "DELETE FROM subscription_access_attempts WHERE last_seen_at < {before}"
        )
        .delete()
        .await
        .map_err(unavailable)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn lazy_pool_never_blocks_startup_and_acquire_is_bounded() {
        // Building must not connect; nothing answers on port 1.
        let pg = Pg::connect_lazy(
            "postgres://gateway:gateway@127.0.0.1:1/gateway",
            2,
            Duration::from_millis(200),
        )
        .expect("lazy pool");
        let key = DeviceKey::new("synthetic123", "synthetic-device-01");
        let started = std::time::Instant::now();
        let r = pg.find_active(&key, Timestamp::now()).await;
        assert!(matches!(r, Err(StoreError::Unavailable(_))), "{r:?}");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_malformed_url_fails_on_first_use_not_at_build() {
        assert!(Pg::connect_lazy("postgres://", 1, Duration::from_millis(10)).is_ok());
    }
}
