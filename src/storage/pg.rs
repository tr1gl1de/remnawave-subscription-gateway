//! PostgreSQL repositories. PostgreSQL is authoritative; every mutation commits with its audit
//! record and a decision-epoch bump before it is acknowledged.

use std::time::Duration;

use async_trait::async_trait;
use laravel::db::sqlx::{
    self, PgPool, Postgres, Row, Transaction, postgres::PgPoolOptions, postgres::PgRow,
};
use serde_json::Value;
use time::{OffsetDateTime, PrimitiveDateTime, UtcOffset};
use uuid::Uuid;

use crate::domain::{ActiveBlock, BlockRecord, DeviceKey};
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

impl From<sqlx::Error> for DbError {
    fn from(e: sqlx::Error) -> Self {
        match e {
            sqlx::Error::RowNotFound => Self::NotFound,
            other => Self::Unavailable(other.to_string()),
        }
    }
}

pub fn to_pg(t: OffsetDateTime) -> PrimitiveDateTime {
    let u = t.to_offset(UtcOffset::UTC);
    PrimitiveDateTime::new(u.date(), u.time())
}

pub fn from_pg(t: PrimitiveDateTime) -> OffsetDateTime {
    t.assume_utc()
}

#[derive(Clone)]
pub struct Pg {
    pub pool: PgPool,
}

/// Input for creating or updating a block.
#[derive(Debug, Clone)]
pub struct BlockInput {
    pub key: DeviceKey,
    pub reason: Option<String>,
    pub expires_at: Option<OffsetDateTime>,
    pub response_override: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct Page {
    pub items: Vec<BlockRecord>,
    pub next_cursor: Option<(OffsetDateTime, Uuid)>,
}

#[derive(Debug, Clone)]
pub struct AuthRow {
    pub current_token_hash: Vec<u8>,
    pub previous_token_hash: Option<Vec<u8>>,
    pub previous_token_expires_at: Option<OffsetDateTime>,
    pub version: i64,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

const BLOCK_COLUMNS: &str =
    "id, short_id, hwid, reason, expires_at, response_override, created_at, updated_at, version";

fn block_from_row(row: &PgRow) -> Result<BlockRecord, sqlx::Error> {
    Ok(BlockRecord {
        id: row.try_get("id")?,
        short_id: row.try_get("short_id")?,
        hwid: row.try_get("hwid")?,
        reason: row.try_get("reason")?,
        expires_at: row
            .try_get::<Option<PrimitiveDateTime>, _>("expires_at")?
            .map(from_pg),
        response_override: row.try_get("response_override")?,
        created_at: from_pg(row.try_get("created_at")?),
        updated_at: from_pg(row.try_get("updated_at")?),
        version: row.try_get("version")?,
    })
}

fn auth_from_row(row: &PgRow) -> Result<AuthRow, sqlx::Error> {
    Ok(AuthRow {
        current_token_hash: row.try_get("current_token_hash")?,
        previous_token_hash: row.try_get("previous_token_hash")?,
        previous_token_expires_at: row
            .try_get::<Option<PrimitiveDateTime>, _>("previous_token_expires_at")?
            .map(from_pg),
        version: row.try_get("version")?,
        created_at: from_pg(row.try_get("created_at")?),
        updated_at: from_pg(row.try_get("updated_at")?),
    })
}

pub type Tx<'a> = Transaction<'a, Postgres>;

impl Pg {
    /// A lazy pool: nothing connects until the first query, so startup never waits on PostgreSQL.
    pub fn connect_lazy(
        url: &str,
        max_connections: u32,
        acquire_timeout: Duration,
    ) -> Result<Self, DbError> {
        let pool = PgPoolOptions::new()
            .max_connections(max_connections)
            .acquire_timeout(acquire_timeout)
            .idle_timeout(Some(Duration::from_secs(300)))
            .connect_lazy(url)
            .map_err(|e| DbError::Unavailable(e.to_string()))?;
        Ok(Self { pool })
    }

    pub async fn begin(&self) -> Result<Tx<'static>, DbError> {
        Ok(self.pool.begin().await?)
    }

    pub async fn ping(&self) -> Result<(), DbError> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }

    /// Whether every gateway table exists (migrations ran).
    pub async fn schema_ready(&self) -> Result<bool, DbError> {
        let row = sqlx::query(
            "SELECT count(*) AS n FROM information_schema.tables WHERE table_schema = current_schema() \
             AND table_name IN ('blocked_devices','app_settings','audit_logs','management_auth','gateway_state')",
        )
        .fetch_one(&self.pool)
        .await?;
        let n: i64 = row.try_get("n")?;
        if n != 5 {
            return Ok(false);
        }
        let seeded = sqlx::query("SELECT 1 FROM gateway_state WHERE id = 1")
            .fetch_optional(&self.pool)
            .await?;
        Ok(seeded.is_some())
    }

    // ---- epoch & audit -------------------------------------------------------------------

    pub async fn bump_epoch(tx: &mut Tx<'_>) -> Result<u64, DbError> {
        let row = sqlx::query("UPDATE gateway_state SET decision_epoch = decision_epoch + 1 WHERE id = 1 RETURNING decision_epoch")
            .fetch_one(&mut **tx)
            .await?;
        Ok(u64::try_from(row.try_get::<i64, _>("decision_epoch")?).unwrap_or(0))
    }

    pub async fn audit(
        tx: &mut Tx<'_>,
        operation: &str,
        target: Option<&DeviceKey>,
        metadata: Option<Value>,
        token_slot: Option<&str>,
        now: OffsetDateTime,
    ) -> Result<(), DbError> {
        sqlx::query(
            "INSERT INTO audit_logs (operation, target_digest, metadata, token_slot, created_at) VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(operation)
        .bind(target.map(DeviceKey::digest_hex))
        .bind(metadata)
        .bind(token_slot)
        .bind(to_pg(now))
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    // ---- blocks --------------------------------------------------------------------------

    pub async fn upsert_block(
        tx: &mut Tx<'_>,
        input: &BlockInput,
        now: OffsetDateTime,
    ) -> Result<(BlockRecord, bool), DbError> {
        let sql = format!(
            "INSERT INTO blocked_devices (id, short_id, hwid, reason, expires_at, response_override, created_at, updated_at, version) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $7, 1) \
             ON CONFLICT (short_id, hwid) DO UPDATE SET reason = EXCLUDED.reason, expires_at = EXCLUDED.expires_at, \
               response_override = EXCLUDED.response_override, updated_at = EXCLUDED.updated_at, \
               version = blocked_devices.version + 1 \
             RETURNING {BLOCK_COLUMNS}, (xmax = 0) AS inserted"
        );
        let row = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(Uuid::new_v4())
            .bind(&input.key.short_id)
            .bind(&input.key.hwid)
            .bind(&input.reason)
            .bind(input.expires_at.map(to_pg))
            .bind(&input.response_override)
            .bind(to_pg(now))
            .fetch_one(&mut **tx)
            .await?;
        Ok((block_from_row(&row)?, row.try_get("inserted")?))
    }

    pub async fn delete_block(
        tx: &mut Tx<'_>,
        key: &DeviceKey,
    ) -> Result<Option<BlockRecord>, DbError> {
        let sql = format!(
            "DELETE FROM blocked_devices WHERE short_id = $1 AND hwid = $2 RETURNING {BLOCK_COLUMNS}"
        );
        let row = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(&key.short_id)
            .bind(&key.hwid)
            .fetch_optional(&mut **tx)
            .await?;
        row.as_ref()
            .map(block_from_row)
            .transpose()
            .map_err(Into::into)
    }

    pub async fn get_block(&self, key: &DeviceKey) -> Result<Option<BlockRecord>, DbError> {
        let sql = format!(
            "SELECT {BLOCK_COLUMNS} FROM blocked_devices WHERE short_id = $1 AND hwid = $2"
        );
        let row = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(&key.short_id)
            .bind(&key.hwid)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref()
            .map(block_from_row)
            .transpose()
            .map_err(Into::into)
    }

    pub async fn lock_block(
        tx: &mut Tx<'_>,
        key: &DeviceKey,
    ) -> Result<Option<BlockRecord>, DbError> {
        let sql = format!(
            "SELECT {BLOCK_COLUMNS} FROM blocked_devices WHERE short_id = $1 AND hwid = $2 FOR UPDATE"
        );
        let row = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(&key.short_id)
            .bind(&key.hwid)
            .fetch_optional(&mut **tx)
            .await?;
        row.as_ref()
            .map(block_from_row)
            .transpose()
            .map_err(Into::into)
    }

    pub async fn set_override(
        tx: &mut Tx<'_>,
        key: &DeviceKey,
        value: Option<&Value>,
        now: OffsetDateTime,
    ) -> Result<BlockRecord, DbError> {
        let sql = format!(
            "UPDATE blocked_devices SET response_override = $3, updated_at = $4, version = version + 1 \
             WHERE short_id = $1 AND hwid = $2 RETURNING {BLOCK_COLUMNS}"
        );
        let row = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(&key.short_id)
            .bind(&key.hwid)
            .bind(value)
            .bind(to_pg(now))
            .fetch_optional(&mut **tx)
            .await?
            .ok_or(DbError::NotFound)?;
        Ok(block_from_row(&row)?)
    }

    pub async fn list_blocks(
        &self,
        short_id: Option<&str>,
        after: Option<(OffsetDateTime, Uuid)>,
        limit: u32,
    ) -> Result<Page, DbError> {
        let sql = format!(
            "SELECT {BLOCK_COLUMNS} FROM blocked_devices \
             WHERE ($1::text IS NULL OR short_id = $1) \
               AND ($2::timestamp IS NULL OR (created_at, id) > ($2, $3)) \
             ORDER BY created_at, id LIMIT $4"
        );
        let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(short_id)
            .bind(after.map(|(t, _)| to_pg(t)))
            .bind(after.map(|(_, id)| id).unwrap_or(Uuid::nil()))
            .bind(i64::from(limit) + 1)
            .fetch_all(&self.pool)
            .await?;
        let mut items = rows
            .iter()
            .map(block_from_row)
            .collect::<Result<Vec<_>, _>>()?;
        let next_cursor = if items.len() > limit as usize {
            items.truncate(limit as usize);
            items.last().map(|b| (b.created_at, b.id))
        } else {
            None
        };
        Ok(Page { items, next_cursor })
    }

    // ---- settings ------------------------------------------------------------------------

    pub async fn get_setting(&self, key: &str) -> Result<Option<(Value, i64)>, DbError> {
        let row = sqlx::query("SELECT value, version FROM app_settings WHERE key = $1")
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
        Ok(match row {
            Some(r) => Some((r.try_get("value")?, r.try_get("version")?)),
            None => None,
        })
    }

    pub async fn lock_setting(tx: &mut Tx<'_>, key: &str) -> Result<Option<(Value, i64)>, DbError> {
        let row = sqlx::query("SELECT value, version FROM app_settings WHERE key = $1 FOR UPDATE")
            .bind(key)
            .fetch_optional(&mut **tx)
            .await?;
        Ok(match row {
            Some(r) => Some((r.try_get("value")?, r.try_get("version")?)),
            None => None,
        })
    }

    pub async fn put_setting(
        tx: &mut Tx<'_>,
        key: &str,
        value: &Value,
        now: OffsetDateTime,
    ) -> Result<i64, DbError> {
        let row = sqlx::query(
            "INSERT INTO app_settings (key, value, version, created_at, updated_at) VALUES ($1, $2, 1, $3, $3) \
             ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, version = app_settings.version + 1, updated_at = EXCLUDED.updated_at \
             RETURNING version",
        )
        .bind(key)
        .bind(value)
        .bind(to_pg(now))
        .fetch_one(&mut **tx)
        .await?;
        Ok(row.try_get("version")?)
    }

    // ---- management auth -----------------------------------------------------------------

    pub async fn get_auth(&self) -> Result<Option<AuthRow>, DbError> {
        let row = sqlx::query("SELECT * FROM management_auth WHERE id = 1")
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref()
            .map(auth_from_row)
            .transpose()
            .map_err(Into::into)
    }

    pub async fn lock_auth(tx: &mut Tx<'_>) -> Result<Option<AuthRow>, DbError> {
        let row = sqlx::query("SELECT * FROM management_auth WHERE id = 1 FOR UPDATE")
            .fetch_optional(&mut **tx)
            .await?;
        row.as_ref()
            .map(auth_from_row)
            .transpose()
            .map_err(Into::into)
    }

    /// Insert the auth row only when absent. Returns whether it was inserted.
    pub async fn insert_auth_if_absent(
        tx: &mut Tx<'_>,
        hash: &[u8],
        now: OffsetDateTime,
    ) -> Result<bool, DbError> {
        let r = sqlx::query(
            "INSERT INTO management_auth (id, current_token_hash, version, created_at, updated_at) VALUES (1, $1, 1, $2, $2) \
             ON CONFLICT (id) DO NOTHING",
        )
        .bind(hash)
        .bind(to_pg(now))
        .execute(&mut **tx)
        .await?;
        Ok(r.rows_affected() == 1)
    }

    pub async fn write_auth(
        tx: &mut Tx<'_>,
        current: &[u8],
        previous: Option<&[u8]>,
        previous_expires_at: Option<OffsetDateTime>,
        now: OffsetDateTime,
    ) -> Result<AuthRow, DbError> {
        let row = sqlx::query(
            "INSERT INTO management_auth (id, current_token_hash, previous_token_hash, previous_token_expires_at, version, created_at, updated_at) \
             VALUES (1, $1, $2, $3, 1, $4, $4) \
             ON CONFLICT (id) DO UPDATE SET current_token_hash = EXCLUDED.current_token_hash, \
               previous_token_hash = EXCLUDED.previous_token_hash, previous_token_expires_at = EXCLUDED.previous_token_expires_at, \
               version = management_auth.version + 1, updated_at = EXCLUDED.updated_at \
             RETURNING *",
        )
        .bind(current)
        .bind(previous)
        .bind(previous_expires_at.map(to_pg))
        .bind(to_pg(now))
        .fetch_one(&mut **tx)
        .await?;
        Ok(auth_from_row(&row)?)
    }
}

#[async_trait]
impl BlockSource for Pg {
    async fn find_active(
        &self,
        key: &DeviceKey,
        now: OffsetDateTime,
    ) -> Result<Option<ActiveBlock>, StoreError> {
        let row = sqlx::query(
            "SELECT id, expires_at, response_override, version FROM blocked_devices \
             WHERE short_id = $1 AND hwid = $2 AND (expires_at IS NULL OR expires_at > $3)",
        )
        .bind(&key.short_id)
        .bind(&key.hwid)
        .bind(to_pg(now))
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| StoreError::Unavailable(e.to_string()))?;
        row.map(|r| -> Result<ActiveBlock, sqlx::Error> {
            Ok(ActiveBlock {
                id: r.try_get("id")?,
                expires_at: r
                    .try_get::<Option<PrimitiveDateTime>, _>("expires_at")?
                    .map(from_pg),
                response_override: r.try_get("response_override")?,
                version: r.try_get("version")?,
            })
        })
        .transpose()
        .map_err(|e| StoreError::Unavailable(e.to_string()))
    }

    async fn decision_epoch(&self) -> Result<u64, StoreError> {
        let row = sqlx::query("SELECT decision_epoch FROM gateway_state WHERE id = 1")
            .fetch_one(&self.pool)
            .await
            .map_err(|e| StoreError::Unavailable(e.to_string()))?;
        let e: i64 = row
            .try_get("decision_epoch")
            .map_err(|e| StoreError::Unavailable(e.to_string()))?;
        Ok(u64::try_from(e).unwrap_or(0))
    }
}
