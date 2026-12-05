//! Valkey decision cache. Keys hold only digests; values are small JSON documents.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use redis::AsyncCommands as _;
use redis::aio::ConnectionManager;
use tokio::sync::RwLock;

use crate::policy::{CachedDecision, DecisionCache, StoreError};

const PREFIX: &str = "rsg:v1";

pub struct Valkey {
    client: redis::Client,
    conn: RwLock<Option<ConnectionManager>>,
    timeout: Duration,
}

impl Valkey {
    /// Parse the URL now; connect lazily so startup never waits on Valkey.
    pub fn new(url: &str, timeout: Duration) -> Result<Arc<Self>, String> {
        let url = url.replacen("valkey://", "redis://", 1);
        let client = redis::Client::open(url).map_err(|e| e.to_string())?;
        Ok(Arc::new(Self {
            client,
            conn: RwLock::new(None),
            timeout,
        }))
    }

    async fn conn(&self) -> Result<ConnectionManager, StoreError> {
        if let Some(c) = self.conn.read().await.as_ref() {
            return Ok(c.clone());
        }
        let mut guard = self.conn.write().await;
        if let Some(c) = guard.as_ref() {
            return Ok(c.clone());
        }
        let config = redis::aio::ConnectionManagerConfig::new()
            .set_connection_timeout(Some(self.timeout * 10))
            .set_response_timeout(Some(self.timeout))
            .set_number_of_retries(1);
        let c = tokio::time::timeout(
            self.timeout * 10,
            ConnectionManager::new_with_config(self.client.clone(), config),
        )
        .await
        .map_err(|_| StoreError::Timeout)?
        .map_err(|e| StoreError::Unavailable(e.to_string()))?;
        *guard = Some(c.clone());
        Ok(c)
    }

    pub async fn ping(&self) -> Result<(), StoreError> {
        let mut c = self.conn().await?;
        let _: String = redis::cmd("PING")
            .query_async(&mut c)
            .await
            .map_err(|e| StoreError::Unavailable(e.to_string()))?;
        Ok(())
    }

    fn key(epoch: u64, digest: &str) -> String {
        format!("{PREFIX}:e{epoch}:d:{digest}")
    }
}

fn unavailable(e: redis::RedisError) -> StoreError {
    StoreError::Unavailable(e.to_string())
}

#[async_trait]
impl DecisionCache for Valkey {
    async fn get(&self, epoch: u64, digest: &str) -> Result<Option<CachedDecision>, StoreError> {
        let mut c = self.conn().await?;
        let raw: Option<String> = c.get(Self::key(epoch, digest)).await.map_err(unavailable)?;
        // A corrupt entry is a miss, never a decision.
        Ok(raw.and_then(|s| serde_json::from_str(&s).ok()))
    }

    async fn put(
        &self,
        epoch: u64,
        digest: &str,
        decision: &CachedDecision,
        ttl: Duration,
    ) -> Result<(), StoreError> {
        let mut c = self.conn().await?;
        let value =
            serde_json::to_string(decision).map_err(|e| StoreError::Unavailable(e.to_string()))?;
        let ms = u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX).max(1);
        let _: () = redis::cmd("SET")
            .arg(Self::key(epoch, digest))
            .arg(value)
            .arg("PX")
            .arg(ms)
            .query_async(&mut c)
            .await
            .map_err(unavailable)?;
        Ok(())
    }

    async fn epoch(&self) -> Result<Option<u64>, StoreError> {
        let mut c = self.conn().await?;
        let v: Option<u64> = c
            .get(format!("{PREFIX}:epoch"))
            .await
            .map_err(unavailable)?;
        Ok(v)
    }

    async fn set_epoch(&self, epoch: u64) -> Result<(), StoreError> {
        let mut c = self.conn().await?;
        let _: () = c
            .set(format!("{PREFIX}:epoch"), epoch)
            .await
            .map_err(unavailable)?;
        Ok(())
    }
}
