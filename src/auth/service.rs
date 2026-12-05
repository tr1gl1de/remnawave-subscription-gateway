//! Management token lifecycle. CONTRACT stub: the management API task (G07) implements it.

use laravel::time::Timestamp;

use crate::storage::pg::{DbError, Pg};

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

/// Initialise the auth state from the bootstrap token only when no auth state exists, in one
/// transaction. Called by the startup task once the schema is ready.
pub async fn bootstrap_from_env(
    pg: &Pg,
    token: Option<&str>,
    now: Timestamp,
) -> Result<BootstrapOutcome, DbError> {
    let _ = (pg, now);
    Ok(if token.is_some() {
        BootstrapOutcome::IgnoredExistingState
    } else {
        BootstrapOutcome::NotConfigured
    })
}
