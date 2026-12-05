//! Identities and block records shared by the hot path and the management API.

use std::fmt::Write as _;

use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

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
        to_hex(&self.digest())
    }
}

/// Lowercase hexadecimal, for digests in cache keys and audit records.
pub fn to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// A block as stored in PostgreSQL. Timestamps serialize as RFC 3339 UTC text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockRecord {
    pub id: Uuid,
    pub short_id: String,
    pub hwid: String,
    pub reason: Option<String>,
    pub expires_at: Option<Timestamp>,
    pub response_override: Option<serde_json::Value>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub version: i64,
}

impl BlockRecord {
    pub fn is_active_at(&self, now: Timestamp) -> bool {
        self.expires_at.is_none_or(|e| e > now)
    }
}

/// What the hot path needs to know about a block: enough to render, nothing internal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActiveBlock {
    pub id: Uuid,
    pub expires_at: Option<Timestamp>,
    pub response_override: Option<serde_json::Value>,
    pub version: i64,
}

impl ActiveBlock {
    pub fn is_active_at(&self, now: Timestamp) -> bool {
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

    #[test]
    fn hex_is_lowercase_and_padded() {
        assert_eq!(to_hex(&[0x00, 0x0f, 0xab, 0xff]), "000fabff");
        assert_eq!(DeviceKey::new("a", "b").digest_hex().len(), 64);
    }

    #[test]
    fn timestamps_serialize_as_rfc3339() {
        let b = ActiveBlock {
            id: Uuid::nil(),
            expires_at: Some("2026-01-02T03:04:05Z".parse().unwrap()),
            response_override: None,
            version: 1,
        };
        let json = serde_json::to_string(&b).unwrap();
        assert!(
            json.contains("\"expires_at\":\"2026-01-02T03:04:05Z\""),
            "{json}"
        );
        let back: ActiveBlock = serde_json::from_str(&json).unwrap();
        assert_eq!(back, b);
        // Offsets other than Z are accepted, as RFC 3339 allows.
        let other: ActiveBlock = serde_json::from_str(&json.replace('Z', "+00:00")).unwrap();
        assert_eq!(other, b);
    }
}
