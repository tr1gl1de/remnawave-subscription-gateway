//! Valkey decision cache, on a framework Redis connection (`laravel::redis`). Keys hold only
//! digests; values are small JSON documents.
//!
//! The connection is lazy: building it never touches the network, and the first command opens it.
//! Every command is bounded by the connection's response timeout (`VALKEY_TIMEOUT_MS`), and the
//! policy engine adds its own per-operation timeout and circuit breaker on top.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use laravel::config::redis::{ConnectionConfig, Redis};
use laravel::redis::client::AsyncCommands as _;
use laravel::redis::{Connection, RedisManager};

use crate::policy::{CachedDecision, DecisionCache, StoreError};

const PREFIX: &str = "rsg:v1";

/// The name of the gateway's connection in a standalone [`RedisManager`].
const CONNECTION: &str = "gateway";

/// How long opening a connection may take, as a multiple of the per-command timeout. Opening
/// includes DNS, TCP, TLS and `SELECT`, so it gets more room than a single command.
const CONNECT_FACTOR: u32 = 10;

pub struct Valkey {
    conn: Connection,
}

/// `valkey://` is accepted in `REDIS_URL`; the client speaks the same protocol as `redis://`.
pub fn normalize_url(url: &str) -> String {
    match url.strip_prefix("valkey://") {
        Some(rest) => format!("redis://{rest}"),
        None => url.to_owned(),
    }
}

/// The framework connection settings for the gateway's timeouts.
pub fn connection_config(url: &str, timeout: Duration) -> ConnectionConfig {
    ConnectionConfig::new(normalize_url(url))
        .connect_timeout(timeout * CONNECT_FACTOR)
        .response_timeout(timeout)
}

impl Valkey {
    /// Use an existing framework connection, such as the application's
    /// `RedisManager::default_connection()`.
    pub fn from_connection(conn: Connection) -> Self {
        Self { conn }
    }

    /// A dedicated lazy connection: the URL is parsed now, nothing connects until the first
    /// command, so startup never waits on Valkey.
    pub fn new(url: &str, timeout: Duration) -> Result<Self, String> {
        let config = Redis {
            default: CONNECTION.to_owned(),
            connections: BTreeMap::from([(CONNECTION.to_owned(), connection_config(url, timeout))]),
        };
        let conn = RedisManager::new(&config)
            .default_connection()
            .map_err(|e| e.to_string())?;
        Ok(Self { conn })
    }

    pub async fn ping(&self) -> Result<(), StoreError> {
        let _: String = self.conn.command("PING").await.map_err(unavailable)?;
        Ok(())
    }

    fn key(epoch: u64, digest: &str) -> String {
        format!("{PREFIX}:e{epoch}:d:{digest}")
    }

    fn epoch_key() -> String {
        format!("{PREFIX}:epoch")
    }
}

fn unavailable(e: impl std::fmt::Display) -> StoreError {
    StoreError::Unavailable(e.to_string())
}

#[async_trait]
impl DecisionCache for Valkey {
    async fn get(&self, epoch: u64, digest: &str) -> Result<Option<CachedDecision>, StoreError> {
        let mut c = self.conn.clone();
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
        let value = serde_json::to_string(decision).map_err(unavailable)?;
        let () = self
            .conn
            .command("SET")
            .arg(Self::key(epoch, digest))
            .arg(value)
            .arg("PX")
            .arg(px_millis(ttl))
            .await
            .map_err(unavailable)?;
        Ok(())
    }

    async fn epoch(&self) -> Result<Option<u64>, StoreError> {
        let mut c = self.conn.clone();
        let v: Option<u64> = c.get(Self::epoch_key()).await.map_err(unavailable)?;
        Ok(v)
    }

    async fn set_epoch(&self, epoch: u64) -> Result<(), StoreError> {
        let mut c = self.conn.clone();
        let () = c.set(Self::epoch_key(), epoch).await.map_err(unavailable)?;
        Ok(())
    }
}

/// A TTL in whole milliseconds for `PX`: at least one, since Valkey rejects zero.
fn px_millis(ttl: Duration) -> u64 {
    u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valkey_scheme_is_normalised() {
        assert_eq!(
            normalize_url("valkey://cache:6379/2"),
            "redis://cache:6379/2"
        );
        assert_eq!(normalize_url("rediss://cache:6380"), "rediss://cache:6380");
    }

    #[test]
    fn building_never_connects() {
        // Nothing listens on port 1; building must still succeed without a round trip.
        assert!(Valkey::new("redis://127.0.0.1:1", Duration::from_millis(100)).is_ok());
        assert!(Valkey::new("valkey://127.0.0.1:1", Duration::from_millis(100)).is_ok());
        assert!(Valkey::new("not a url", Duration::from_millis(100)).is_err());
    }

    #[test]
    fn ttls_are_at_least_one_millisecond() {
        assert_eq!(px_millis(Duration::ZERO), 1);
        assert_eq!(px_millis(Duration::from_secs(60)), 60_000);
    }

    #[tokio::test]
    async fn unreachable_valkey_fails_within_the_timeout() {
        let v = Valkey::new("redis://127.0.0.1:1", Duration::from_millis(50)).unwrap();
        let started = std::time::Instant::now();
        let r = tokio::time::timeout(Duration::from_secs(5), v.get(1, "00")).await;
        assert!(matches!(r, Ok(Err(StoreError::Unavailable(_)))), "{r:?}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
