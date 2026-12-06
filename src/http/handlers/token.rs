//! Management token metadata and lifecycle over the API. Only the current token may rotate or
//! revoke; the previous token (during its grace period) gets `403 current_token_required`.

use laravel::axum::Extension;
use laravel::axum::body::Bytes;
use laravel::http::{Response, StatusCode};
use laravel::prelude::*;
use serde_json::{Value, json};

use super::{json, pg};
use crate::auth::service::TokenSlot;
use crate::auth::service::{self, Actor, AuthError, DEFAULT_GRACE_SECONDS, MAX_GRACE_SECONDS};
use crate::http::error::{ApiError, issue};
use crate::http::input::{self, Fields};
use crate::http::middleware::Caller;
use crate::services::gateway::Gateway;

/// `GET /auth/token`: metadata only, plus which slot the caller used.
pub async fn show(
    gateway: Inject<Gateway>,
    Extension(caller): Extension<Caller>,
) -> Result<Response, ApiError> {
    let meta = service::status(pg(&gateway)?, gateway.clock.now())
        .await?
        .ok_or_else(ApiError::unauthorized)?;
    let mut body = serde_json::to_value(meta).unwrap_or(Value::Null);
    body["callerSlot"] = json!(caller.slot);
    Ok(json(StatusCode::OK, body))
}

fn require_current(caller: &Caller) -> Result<(), ApiError> {
    if caller.slot == TokenSlot::Previous {
        return Err(AuthError::CurrentTokenRequired.into());
    }
    Ok(())
}

/// `POST /auth/token/rotate` with `{"gracePeriodSeconds": 3600}` (optional; `0`..=`86400`).
/// Returns the new token once, with `Cache-Control: no-store`. Never retry blindly: if the
/// response is lost, recover with `gateway token:reset` locally.
pub async fn rotate(
    gateway: Inject<Gateway>,
    Extension(caller): Extension<Caller>,
    body: Bytes,
) -> Result<Response, ApiError> {
    require_current(&caller)?;
    let pg = pg(&gateway)?;
    let obj = input::object(&body, true)?;
    let mut issues = Vec::new();
    let mut f = Fields::new(&obj, "", &mut issues);
    f.only(&["gracePeriodSeconds"]);
    let grace = match f.get("gracePeriodSeconds") {
        None => Some(DEFAULT_GRACE_SECONDS),
        Some(v) => v.as_u64().filter(|g| *g <= MAX_GRACE_SECONDS),
    };
    let Some(grace) = grace else {
        issues.push(issue(
            "gracePeriodSeconds",
            format!("must be an integer from 0 to {MAX_GRACE_SECONDS}"),
        ));
        return Err(ApiError::validation(issues));
    };
    if !issues.is_empty() {
        return Err(ApiError::validation(issues));
    }
    let issued =
        service::rotate(pg, Actor::Token(&caller.digest), grace, gateway.clock.now()).await?;
    let mut body = serde_json::to_value(&issued.metadata).unwrap_or(Value::Null);
    body["token"] = json!(issued.token);
    body["gracePeriodSeconds"] = json!(grace);
    Ok(json(StatusCode::OK, body).with_header("pragma", "no-cache"))
}

/// `POST /auth/token/revoke-previous`: end the previous token's grace period now.
pub async fn revoke_previous(
    gateway: Inject<Gateway>,
    Extension(caller): Extension<Caller>,
) -> Result<Response, ApiError> {
    require_current(&caller)?;
    let meta = service::revoke_previous(
        pg(&gateway)?,
        Actor::Token(&caller.digest),
        gateway.clock.now(),
    )
    .await?;
    Ok(json(StatusCode::OK, meta))
}
