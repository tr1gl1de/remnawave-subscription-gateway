//! Management token lifecycle, shared by the HTTP API, the `token:*` console commands and the
//! startup bootstrap. Every state change runs in one PostgreSQL transaction that locks the
//! `management_auth` singleton (`SELECT … FOR UPDATE`), re-checks the caller inside it, writes an
//! audit record and commits before the caller is answered. Plaintext tokens are never stored or
//! logged: only SHA-256 digests reach the database.

use std::fmt;

use laravel::time::{SignedDuration, Timestamp};
use serde::Serialize;

use super::token;
use crate::storage::pg::{AuthRow, DbError, Pg};

/// Default grace period of the previous token after a rotation.
pub const DEFAULT_GRACE_SECONDS: u64 = 3600;
/// Longest grace period a rotation accepts.
pub const MAX_GRACE_SECONDS: u64 = 86_400;

/// What happened to `MANAGEMENT_API_TOKEN` at startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootstrapOutcome {
    /// No bootstrap token configured.
    NotConfigured,
    /// The auth state was absent and was initialised from the token.
    Initialised,
    /// Auth state already exists; the ENV token was ignored (never resurrects old tokens).
    IgnoredExistingState,
}

/// Which stored token a request presented.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TokenSlot {
    Current,
    /// The token replaced by the last rotation, inside its grace period.
    Previous,
}

impl TokenSlot {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::Previous => "previous",
        }
    }
}

/// Who asks for a lifecycle change.
#[derive(Clone, Copy)]
pub enum Actor<'a> {
    /// A local administrator running a `token:*` console command.
    Cli,
    /// An API client, identified by the SHA-256 digest of the bearer token it presented.
    Token(&'a [u8; 32]),
}

impl Actor<'_> {
    fn audit_slot(self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::Token(_) => TokenSlot::Current.as_str(),
        }
    }
}

/// The outcome of checking a bearer token against PostgreSQL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Authentication {
    Valid(TokenSlot),
    /// Neither the current nor an unexpired previous token.
    Invalid,
    /// No auth state exists: management is disabled until a token is created.
    NotConfigured,
}

/// Token metadata. Never contains a token or a digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenMetadata {
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    /// Incremented by every change to the auth state.
    pub version: i64,
    /// Whether a previous token is still inside its grace period.
    pub has_previous: bool,
    pub previous_expires_at: Option<Timestamp>,
}

impl TokenMetadata {
    fn of(row: &AuthRow, now: Timestamp) -> Self {
        let previous_live = previous_is_live(row, now);
        Self {
            created_at: row.created_at,
            updated_at: row.updated_at,
            version: row.version,
            has_previous: previous_live,
            previous_expires_at: if previous_live {
                row.previous_token_expires_at
            } else {
                None
            },
        }
    }
}

/// A freshly generated token, to be shown exactly once.
pub struct IssuedToken {
    pub token: String,
    pub metadata: TokenMetadata,
}

impl fmt::Debug for IssuedToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IssuedToken")
            .field("token", &"<redacted>")
            .field("metadata", &self.metadata)
            .finish()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error(transparent)]
    Storage(#[from] DbError),
    #[error("no management API token is configured")]
    NotConfigured,
    #[error("a management API token already exists; use token:rotate or token:reset")]
    AlreadyExists,
    #[error("the token is no longer valid")]
    InvalidToken,
    #[error("only the current token may rotate or revoke tokens")]
    CurrentTokenRequired,
    #[error("the grace period must be from 0 to {MAX_GRACE_SECONDS} seconds")]
    InvalidGracePeriod,
}

impl From<laravel::Error> for AuthError {
    fn from(e: laravel::Error) -> Self {
        Self::Storage(e.into())
    }
}

fn previous_is_live(row: &AuthRow, now: Timestamp) -> bool {
    row.previous_token_hash.is_some() && row.previous_token_expires_at.is_some_and(|e| e > now)
}

/// Which slot `presented` matches. Both digests are always compared, in constant time each.
fn slot_of(row: &AuthRow, presented: &[u8; 32], now: Timestamp) -> Option<TokenSlot> {
    let current = token::matches(presented, &row.current_token_hash);
    let previous = row
        .previous_token_hash
        .as_deref()
        .is_some_and(|stored| token::matches(presented, stored));
    if current {
        Some(TokenSlot::Current)
    } else if previous && previous_is_live(row, now) {
        Some(TokenSlot::Previous)
    } else {
        None
    }
}

/// Now, truncated to the microsecond precision PostgreSQL stores.
pub fn db_now(now: Timestamp) -> Timestamp {
    Timestamp::from_microsecond(now.as_microsecond()).unwrap_or(now)
}

/// Check a bearer token against the authoritative state. No caching: every call reads PostgreSQL,
/// so a CLI change applies to the next request.
pub async fn authenticate(
    pg: &Pg,
    presented: &str,
    now: Timestamp,
) -> Result<Authentication, DbError> {
    let digest = token::hash(presented);
    Ok(match pg.get_auth().await? {
        None => Authentication::NotConfigured,
        Some(row) => match slot_of(&row, &digest, now) {
            Some(slot) => Authentication::Valid(slot),
            None => Authentication::Invalid,
        },
    })
}

/// Token metadata, or `None` when no auth state exists.
pub async fn status(pg: &Pg, now: Timestamp) -> Result<Option<TokenMetadata>, DbError> {
    Ok(pg.get_auth().await?.map(|row| TokenMetadata::of(&row, now)))
}

/// Initialise the auth state from the bootstrap token only when no auth state exists, in one
/// transaction. Called by the startup task once the schema is ready.
///
/// An existing state is never touched, so a rotated or reset token can't come back from `.env`.
pub async fn bootstrap_from_env(
    pg: &Pg,
    token: Option<&str>,
    now: Timestamp,
) -> Result<BootstrapOutcome, DbError> {
    let Some(token) = token else {
        return Ok(BootstrapOutcome::NotConfigured);
    };
    let now = db_now(now);
    let mut tx = pg.begin().await?;
    let inserted = Pg::insert_auth_if_absent(&mut tx, &token::hash(token), now).await?;
    if inserted {
        Pg::audit(&mut tx, "token.bootstrap", None, None, Some("env"), now).await?;
    }
    tx.commit().await?;
    if inserted {
        tracing::info!("management API token initialised from MANAGEMENT_API_TOKEN");
        Ok(BootstrapOutcome::Initialised)
    } else {
        tracing::warn!(
            "MANAGEMENT_API_TOKEN is set but ignored: the management token state already exists \
             (remove the variable from the environment)"
        );
        Ok(BootstrapOutcome::IgnoredExistingState)
    }
}

/// Create the first token. Fails with [`AuthError::AlreadyExists`] when any auth state exists.
pub async fn create(pg: &Pg, now: Timestamp) -> Result<IssuedToken, AuthError> {
    let now = db_now(now);
    let token = token::generate();
    let mut tx = pg.begin().await?;
    if !Pg::insert_auth_if_absent(&mut tx, &token::hash(&token), now).await? {
        return Err(AuthError::AlreadyExists);
    }
    Pg::audit(&mut tx, "token.create", None, None, Some("cli"), now).await?;
    let row = Pg::lock_auth(&mut tx).await?.ok_or(DbError::NotFound)?;
    tx.commit().await?;
    Ok(IssuedToken {
        token,
        metadata: TokenMetadata::of(&row, now),
    })
}

/// Lock the auth row and make sure the actor may change it: the CLI always may, an API client
/// only with the current token, re-checked inside the transaction.
async fn lock_for_change(
    tx: &mut crate::storage::pg::Tx,
    actor: Actor<'_>,
    now: Timestamp,
) -> Result<AuthRow, AuthError> {
    let row = Pg::lock_auth(tx).await?.ok_or(AuthError::NotConfigured)?;
    if let Actor::Token(presented) = actor {
        match slot_of(&row, presented, now) {
            Some(TokenSlot::Current) => {}
            Some(TokenSlot::Previous) => return Err(AuthError::CurrentTokenRequired),
            None => return Err(AuthError::InvalidToken),
        }
    }
    Ok(row)
}

/// Replace the current token. With a grace period the old current token stays valid as the
/// previous token until it ends; `0` revokes it immediately. Any older previous token is revoked.
/// Concurrent rotations serialize on the row lock: only the first one presenting a given current
/// token succeeds, the others then present a non-current token and are refused.
pub async fn rotate(
    pg: &Pg,
    actor: Actor<'_>,
    grace_seconds: u64,
    now: Timestamp,
) -> Result<IssuedToken, AuthError> {
    if grace_seconds > MAX_GRACE_SECONDS {
        return Err(AuthError::InvalidGracePeriod);
    }
    let now = db_now(now);
    let token = token::generate();
    let mut tx = pg.begin().await?;
    let row = lock_for_change(&mut tx, actor, now).await?;
    let (previous, expires) = if grace_seconds == 0 {
        (None, None)
    } else {
        let grace = SignedDuration::from_secs(grace_seconds as i64);
        (
            Some(row.current_token_hash.as_slice()),
            Some(
                now.checked_add(grace)
                    .map_err(|_| AuthError::InvalidGracePeriod)?,
            ),
        )
    };
    let written = Pg::write_auth(&mut tx, &token::hash(&token), previous, expires, now).await?;
    let metadata = Some(serde_json::json!({ "gracePeriodSeconds": grace_seconds }));
    Pg::audit(
        &mut tx,
        "token.rotate",
        None,
        metadata,
        Some(actor.audit_slot()),
        now,
    )
    .await?;
    tx.commit().await?;
    Ok(IssuedToken {
        token,
        metadata: TokenMetadata::of(&written, now),
    })
}

/// End the grace period of the previous token now. Succeeds without a change when there is none.
pub async fn revoke_previous(
    pg: &Pg,
    actor: Actor<'_>,
    now: Timestamp,
) -> Result<TokenMetadata, AuthError> {
    let now = db_now(now);
    let mut tx = pg.begin().await?;
    let row = lock_for_change(&mut tx, actor, now).await?;
    if row.previous_token_hash.is_none() {
        tx.rollback().await?;
        return Ok(TokenMetadata::of(&row, now));
    }
    let written = Pg::write_auth(&mut tx, &row.current_token_hash, None, None, now).await?;
    Pg::audit(
        &mut tx,
        "token.revoke_previous",
        None,
        None,
        Some(actor.audit_slot()),
        now,
    )
    .await?;
    tx.commit().await?;
    Ok(TokenMetadata::of(&written, now))
}

/// Local recovery: revoke the current and previous tokens immediately and issue a new one. Also
/// creates the state when none exists.
pub async fn reset(pg: &Pg, now: Timestamp) -> Result<IssuedToken, AuthError> {
    let now = db_now(now);
    let token = token::generate();
    let mut tx = pg.begin().await?;
    let _ = Pg::lock_auth(&mut tx).await?;
    let written = Pg::write_auth(&mut tx, &token::hash(&token), None, None, now).await?;
    Pg::audit(&mut tx, "token.reset", None, None, Some("cli"), now).await?;
    tx.commit().await?;
    Ok(IssuedToken {
        token,
        metadata: TokenMetadata::of(&written, now),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(previous: Option<(&str, Timestamp)>) -> AuthRow {
        let t: Timestamp = "2026-01-01T00:00:00Z".parse().unwrap();
        AuthRow {
            current_token_hash: token::hash("current-token").to_vec(),
            previous_token_hash: previous.map(|(p, _)| token::hash(p).to_vec()),
            previous_token_expires_at: previous.map(|(_, e)| e),
            version: 1,
            created_at: t,
            updated_at: t,
        }
    }

    #[test]
    fn slots_respect_the_grace_period() {
        let now: Timestamp = "2026-01-01T01:00:00Z".parse().unwrap();
        let later: Timestamp = "2026-01-01T02:00:00Z".parse().unwrap();
        let r = row(Some(("old-token", later)));
        assert_eq!(
            slot_of(&r, &token::hash("current-token"), now),
            Some(TokenSlot::Current)
        );
        assert_eq!(
            slot_of(&r, &token::hash("old-token"), now),
            Some(TokenSlot::Previous)
        );
        assert_eq!(slot_of(&r, &token::hash("old-token"), later), None);
        assert_eq!(slot_of(&r, &token::hash("other"), now), None);
        let meta = TokenMetadata::of(&r, now);
        assert!(meta.has_previous);
        assert_eq!(meta.previous_expires_at, Some(later));
        let expired = TokenMetadata::of(&r, later);
        assert!(!expired.has_previous);
        assert_eq!(expired.previous_expires_at, None);
    }

    #[test]
    fn issued_tokens_are_redacted_in_debug_output() {
        let t: Timestamp = "2026-01-01T00:00:00Z".parse().unwrap();
        let issued = IssuedToken {
            token: "rsgw_secret".into(),
            metadata: TokenMetadata::of(&row(None), t),
        };
        assert!(!format!("{issued:?}").contains("secret"));
    }

    #[test]
    fn db_now_truncates_to_microseconds() {
        let t = Timestamp::from_nanosecond(1_700_000_000_123_456_789).unwrap();
        assert_eq!(db_now(t).as_nanosecond() % 1000, 0);
    }
}
