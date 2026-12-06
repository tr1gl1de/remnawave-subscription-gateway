//! Token generation, hashing and constant-time comparison. Plaintext tokens are never stored.

use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// Prefix of generated tokens, so secret scanners can recognise them.
pub const TOKEN_PREFIX: &str = "rsgw_";

/// Number of random bytes in a generated token.
pub const TOKEN_RANDOM_BYTES: usize = 32;

/// Generate a token: `rsgw_` followed by 32 random bytes from the operating system's CSPRNG,
/// written as 64 lowercase hex characters (the same shape as `openssl rand -hex 32`).
///
/// The bytes come from the framework's `Encrypter::generate_key(Cipher::Aes256Gcm)`, which fills
/// exactly 32 bytes with `getrandom` (the OS CSPRNG) and returns them as `base64:...`. It panics,
/// as `laravel::str::random` does, when the operating system can't provide random bytes.
pub fn generate() -> String {
    use base64::Engine as _;
    use laravel::crypt::{Cipher, Encrypter};

    let key = Encrypter::generate_key(Cipher::Aes256Gcm);
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(key.trim_start_matches("base64:"))
        .expect("the framework returns a base64 key");
    assert_eq!(bytes.len(), TOKEN_RANDOM_BYTES, "AES-256 keys are 32 bytes");
    format!("{TOKEN_PREFIX}{}", crate::domain::to_hex(&bytes))
}

pub fn hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

pub fn matches(token_hash: &[u8; 32], stored: &[u8]) -> bool {
    stored.len() == 32 && bool::from(token_hash.ct_eq(stored))
}

/// A bootstrap token from `MANAGEMENT_API_TOKEN`: at least 32 visible ASCII characters.
pub fn validate_bootstrap_token(token: &str) -> Result<(), String> {
    if token.len() < 32 {
        return Err(
            "must be at least 32 characters (generate one with `openssl rand -hex 32`)".into(),
        );
    }
    if token.len() > 256 || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("must be at most 256 visible ASCII characters".into());
    }
    Ok(())
}

/// Extract the bearer token from an `Authorization` header value.
pub fn bearer(header: Option<&str>) -> Option<&str> {
    let value = header?;
    let (scheme, token) = value.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer") && !token.trim().is_empty()).then(|| token.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_tokens_are_unique_prefixed_and_hex() {
        let a = generate();
        let b = generate();
        assert_ne!(a, b);
        assert!(a.starts_with(TOKEN_PREFIX));
        assert_eq!(a.len(), TOKEN_PREFIX.len() + 2 * TOKEN_RANDOM_BYTES);
        assert!(
            a[TOKEN_PREFIX.len()..]
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        assert!(validate_bootstrap_token(&a).is_ok());
    }

    #[test]
    fn hash_matching_is_exact() {
        let h = hash("token-one");
        assert!(matches(&h, &hash("token-one")));
        assert!(!matches(&h, &hash("token-two")));
        assert!(!matches(&h, &[0u8; 31]));
    }

    #[test]
    fn bearer_parsing() {
        assert_eq!(bearer(Some("Bearer abc")), Some("abc"));
        assert_eq!(bearer(Some("bearer  abc ")), Some("abc"));
        assert_eq!(bearer(Some("Basic abc")), None);
        assert_eq!(bearer(Some("Bearer ")), None);
        assert_eq!(bearer(None), None);
    }
}
