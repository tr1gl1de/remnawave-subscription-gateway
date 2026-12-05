//! Identities and block records shared by the hot path and the management API.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use uuid::Uuid;

/// Remnawave's documented HWID format since panel v3.0.0: `^[a-zA-Z0-9=-]{10,64}$`.
pub fn is_valid_hwid(value: &str) -> bool {
    (10..=64).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'=' || b == b'-')
}

/// A subscription short ID as it appears in the path. Compared exactly; never normalised.
pub fn is_valid_short_id(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.~".contains(&b))
}

/// The exact `(shortId, HWID)` pair a block applies to.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceKey {
    pub short_id: String,
    pub hwid: String,
}

impl DeviceKey {
    pub fn new(short_id: impl Into<String>, hwid: impl Into<String>) -> Self {
        Self {
            short_id: short_id.into(),
            hwid: hwid.into(),
        }
    }

    /// A stable digest used for cache keys, so raw identifiers never reach Valkey or logs.
    pub fn digest(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update((self.short_id.len() as u64).to_be_bytes());
        h.update(self.short_id.as_bytes());
        h.update(self.hwid.as_bytes());
        h.finalize().into()
    }

    pub fn digest_hex(&self) -> String {
        hex::encode(self.digest())
    }
}

/// A block as stored in PostgreSQL.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockRecord {
    pub id: Uuid,
    pub short_id: String,
    pub hwid: String,
    pub reason: Option<String>,
    #[serde(with = "time::serde::rfc3339::option")]
    pub expires_at: Option<OffsetDateTime>,
    pub response_override: Option<serde_json::Value>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
    pub version: i64,
}

impl BlockRecord {
    pub fn is_active_at(&self, now: OffsetDateTime) -> bool {
        self.expires_at.is_none_or(|e| e > now)
    }
}

/// What the hot path needs to know about a block: enough to render, nothing internal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActiveBlock {
    pub id: Uuid,
    #[serde(with = "time::serde::rfc3339::option")]
    pub expires_at: Option<OffsetDateTime>,
    pub response_override: Option<serde_json::Value>,
    pub version: i64,
}

impl ActiveBlock {
    pub fn is_active_at(&self, now: OffsetDateTime) -> bool {
        self.expires_at.is_none_or(|e| e > now)
    }
}

impl From<&BlockRecord> for ActiveBlock {
    fn from(r: &BlockRecord) -> Self {
        Self {
            id: r.id,
            expires_at: r.expires_at,
            response_override: r.response_override.clone(),
            version: r.version,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hwid_follows_remnawave_format() {
        assert!(is_valid_hwid("synthetic-device-01"));
        assert!(is_valid_hwid("ABCDEFGHIJ"));
        assert!(!is_valid_hwid("short"));
        assert!(!is_valid_hwid(&"a".repeat(65)));
        assert!(!is_valid_hwid("has space here"));
        assert!(!is_valid_hwid("unicode-ключ-1234"));
    }

    #[test]
    fn short_id_rejects_path_tricks() {
        assert!(is_valid_short_id("synthetic123"));
        assert!(!is_valid_short_id(""));
        assert!(!is_valid_short_id("a/b"));
        assert!(!is_valid_short_id("a%2fb"));
    }

    #[test]
    fn digest_is_unambiguous() {
        // ("ab","c...") and ("a","bc...") must not collide by concatenation.
        let a = DeviceKey::new("ab", "cdefghijkl");
        let b = DeviceKey::new("a", "bcdefghijkl");
        assert_ne!(a.digest(), b.digest());
        assert_eq!(a.digest(), DeviceKey::new("ab", "cdefghijkl").digest());
    }
}
