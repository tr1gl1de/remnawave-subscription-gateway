//! Token generation, hashing and constant-time comparison. Plaintext tokens are never stored.

use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// Prefix of generated tokens, so secret scanners can recognise them.
pub const TOKEN_PREFIX: &str = "rsgw_";

/// Length of the random part of a generated token.
pub const TOKEN_RANDOM_CHARS: usize = 64;

/// Generate a token from the operating system's CSPRNG, through `laravel::str::random`.
///
/// 64 characters drawn uniformly from 62 letters and digits carry about 381 bits of entropy,
/// more than the 256 bits of the 32 random bytes the API contract asks for.
pub fn generate() -> String {
    format!("{TOKEN_PREFIX}{}", laravel::str::random(TOKEN_RANDOM_CHARS))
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
        assert_eq!(a.len(), TOKEN_PREFIX.len() + TOKEN_RANDOM_CHARS);
        assert!(
            a[TOKEN_PREFIX.len()..]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric())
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
