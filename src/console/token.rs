//! `token:*` commands: local management-token lifecycle. They talk to PostgreSQL directly with the
//! same service and transactions as the API, so they work whether or not the server runs, and
//! their changes apply to the server's next request. Plaintext tokens are printed once, to stdout.

use laravel::console::{Console, command};
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::auth::service::{
    self, AuthError, DEFAULT_GRACE_SECONDS, IssuedToken, MAX_GRACE_SECONDS, TokenMetadata,
};
use crate::services::gateway::Gateway;
use crate::storage::pg::Pg;

/// The database with a ready schema, or an error explaining what is missing.
async fn ready_pg(gateway: &Gateway) -> laravel::Result<&Pg> {
    let pg = gateway
        .pg
        .as_ref()
        .ok_or_else(|| laravel::Error::msg("DATABASE_URL is not set"))?;
    match pg.schema_ready().await {
        Ok(true) => Ok(pg),
        Ok(false) => Err(laravel::Error::msg(
            "the database schema is not ready; run `gateway migrate --force` first",
        )),
        Err(e) => Err(laravel::Error::msg(format!(
            "PostgreSQL is unavailable: {e}"
        ))),
    }
}

fn metadata_lines(console: &mut Console, meta: &TokenMetadata) {
    console.line(format!("created:           {}", meta.created_at));
    console.line(format!("updated:           {}", meta.updated_at));
    console.line(format!("version:           {}", meta.version));
    console.line(format!("previous active:   {}", meta.has_previous));
    if let Some(e) = meta.previous_expires_at {
        console.line(format!("previous expires:  {e}"));
    }
}

fn print_issued(console: &mut Console, issued: &IssuedToken, json_output: bool, extra: Value) {
    if json_output {
        let mut body = serde_json::to_value(&issued.metadata).unwrap_or(Value::Null);
        body["token"] = json!(issued.token);
        if let (Value::Object(b), Value::Object(e)) = (&mut body, extra) {
            b.extend(e);
        }
        console.line(body.to_string());
    } else {
        console.line(&issued.token);
        console.warn("This token is shown only once. Store it now (for example in your API client's secret store).");
        metadata_lines(console, &issued.metadata);
    }
}

/// Fail with a clear message and exit status 1.
fn fail(console: &mut Console, json_output: bool, error: &AuthError) -> u8 {
    let code = match error {
        AuthError::Storage(_) => "storage_unavailable",
        AuthError::NotConfigured => "not_configured",
        AuthError::AlreadyExists => "token_exists",
        AuthError::InvalidGracePeriod => "invalid_grace_period",
        AuthError::InvalidToken | AuthError::CurrentTokenRequired => "unauthorized",
    };
    if json_output {
        console
            .line(json!({ "error": { "code": code, "message": error.to_string() } }).to_string());
    } else {
        console.error(error.to_string());
    }
    1
}

/// Create the first management API token. Fails when token state already exists.
#[command("token:create")]
pub async fn create(
    /// Print JSON to stdout.
    #[arg(long)]
    json: bool,
    gateway: Inject<Gateway>,
    console: &mut Console,
) -> laravel::Result<u8> {
    let pg = ready_pg(&gateway).await?;
    Ok(match service::create(pg, gateway.clock.now()).await {
        Ok(issued) => {
            print_issued(console, &issued, json, json!({}));
            0
        }
        Err(e) => fail(console, json, &e),
    })
}

/// Show management token metadata (never the token).
#[command("token:status")]
pub async fn status(
    /// Print JSON to stdout.
    #[arg(long)]
    json: bool,
    gateway: Inject<Gateway>,
    console: &mut Console,
) -> laravel::Result<u8> {
    let pg = ready_pg(&gateway).await?;
    match service::status(pg, gateway.clock.now()).await {
        Ok(Some(meta)) => {
            if json {
                let mut body = serde_json::to_value(&meta).unwrap_or(Value::Null);
                body["configured"] = json!(true);
                console.line(body.to_string());
            } else {
                metadata_lines(console, &meta);
            }
            Ok(0)
        }
        Ok(None) => {
            if json {
                console.line(json!({ "configured": false }).to_string());
            } else {
                console.info("No management API token is configured; run `gateway token:create`.");
            }
            Ok(0)
        }
        Err(e) => Ok(fail(console, json, &AuthError::Storage(e))),
    }
}

/// Generate a new current token; the old one stays valid for the grace period.
#[command("token:rotate")]
pub async fn rotate(
    /// Seconds the old token stays valid (0 revokes it now, at most 86400).
    #[arg(long, default_value_t = DEFAULT_GRACE_SECONDS)]
    grace_period: u64,
    /// Print JSON to stdout.
    #[arg(long)]
    json: bool,
    gateway: Inject<Gateway>,
    console: &mut Console,
) -> laravel::Result<u8> {
    if grace_period > MAX_GRACE_SECONDS {
        return Ok(fail(console, json, &AuthError::InvalidGracePeriod));
    }
    let pg = ready_pg(&gateway).await?;
    Ok(
        match service::rotate(pg, service::Actor::Cli, grace_period, gateway.clock.now()).await {
            Ok(issued) => {
                print_issued(
                    console,
                    &issued,
                    json,
                    json!({ "gracePeriodSeconds": grace_period }),
                );
                0
            }
            Err(e) => fail(console, json, &e),
        },
    )
}

/// Revoke the previous token now, ending its grace period.
#[command("token:revoke-previous")]
pub async fn revoke_previous(
    /// Print JSON to stdout.
    #[arg(long)]
    json: bool,
    gateway: Inject<Gateway>,
    console: &mut Console,
) -> laravel::Result<u8> {
    let pg = ready_pg(&gateway).await?;
    Ok(
        match service::revoke_previous(pg, service::Actor::Cli, gateway.clock.now()).await {
            Ok(meta) => {
                if json {
                    console.line(
                        serde_json::to_value(&meta)
                            .unwrap_or(Value::Null)
                            .to_string(),
                    );
                } else {
                    console.success("The previous token is revoked.");
                    metadata_lines(console, &meta);
                }
                0
            }
            Err(e) => fail(console, json, &e),
        },
    )
}

/// Local recovery: revoke the current and previous tokens immediately and issue a new one.
#[command("token:reset")]
pub async fn reset(
    /// Skip the confirmation prompt (required when running non-interactively).
    #[arg(long)]
    force: bool,
    /// Print JSON to stdout.
    #[arg(long)]
    json: bool,
    gateway: Inject<Gateway>,
    console: &mut Console,
) -> laravel::Result<u8> {
    let pg = ready_pg(&gateway).await?;
    if !force
        && !console
            .confirm("Revoke every management API token now and issue a new one?")
            .default(false)
            .await?
    {
        console.error("Aborted: nothing changed. Pass --force to reset without a prompt.");
        return Ok(1);
    }
    Ok(match service::reset(pg, gateway.clock.now()).await {
        Ok(issued) => {
            print_issued(console, &issued, json, json!({}));
            0
        }
        Err(e) => fail(console, json, &e),
    })
}
