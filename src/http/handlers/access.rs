//! Access policies of locked subscriptions, and the journal of refused connection attempts.
//!
//! A policy change follows the same transaction pattern as a block change (see
//! [`devices`](super::devices)): bump the decision epoch, write, audit, commit, and only then
//! apply it to the subscription listener and answer.

use laravel::axum::Extension;
use laravel::axum::body::Bytes;
use laravel::http::{Request, Response, StatusCode};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::Serialize;
use serde_json::{Value, json};

use super::devices::merged_override;
use super::{json, pg};
use crate::attempts::RETENTION;
use crate::auth::service::db_now;
use crate::domain::{DeviceKey, is_valid_short_id};
use crate::http::error::{ApiError, issue};
use crate::http::input::{self, Fields};
use crate::http::middleware::Caller;
use crate::policy::access::AccessPolicy;
use crate::services::gateway::Gateway;
use crate::storage::pg::{AccessPolicyInput, Pg};

/// A stored policy as the API returns it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PolicyView {
    short_id: String,
    locked: bool,
    allowed_hwids: Vec<String>,
    enrollment_until: Option<Timestamp>,
    revision: i64,
    response_override: Option<Value>,
    created_at: Timestamp,
    updated_at: Timestamp,
}

impl From<AccessPolicy> for PolicyView {
    fn from(p: AccessPolicy) -> Self {
        Self {
            short_id: p.short_id,
            locked: p.locked,
            allowed_hwids: p.allowed_hwids,
            enrollment_until: p.enrollment_until,
            revision: p.revision,
            response_override: p.response_override,
            created_at: p.created_at,
            updated_at: p.updated_at,
        }
    }
}

fn now(gateway: &Gateway) -> Timestamp {
    db_now(gateway.clock.now())
}

/// Audit targets are digests of a device; a whole subscription is a device with an empty HWID.
fn target(short_id: &str) -> DeviceKey {
    DeviceKey::new(short_id, "")
}

fn policy_input(gateway: &Gateway, body: &Bytes) -> Result<AccessPolicyInput, ApiError> {
    let obj = input::object(body, false)?;
    let mut issues = Vec::new();
    let mut f = Fields::new(&obj, "", &mut issues);
    f.only(&[
        "shortId",
        "locked",
        "allowedHwids",
        "enrollmentUntil",
        "revision",
        "responseOverride",
    ]);
    let short_id = f.short_id();
    let locked = f.required_bool("locked");
    let allowed_hwids = f.hwids("allowedHwids");
    let enrollment_until = f.timestamp("enrollmentUntil");
    let revision = f.revision("revision");
    let patch = f.optional_object("responseOverride");
    let response_override = match patch {
        Some(p) => match merged_override(gateway, None, &p, "responseOverride") {
            Ok(o) => o,
            Err(more) => {
                issues.extend(more);
                None
            }
        },
        None => None,
    };
    match (short_id, locked, allowed_hwids, revision) {
        (Some(short_id), Some(locked), Some(allowed_hwids), Some(revision))
            if issues.is_empty() =>
        {
            Ok(AccessPolicyInput {
                short_id,
                locked,
                allowed_hwids,
                enrollment_until,
                revision,
                response_override,
            })
        }
        _ => Err(ApiError::validation(issues)),
    }
}

/// `PUT /subscriptions/access-policy`: replace the whole policy. A lower `revision`, or the same
/// one with other content, is `409` and changes nothing; repeating a request is `200`.
pub async fn put_policy(
    gateway: Inject<Gateway>,
    Extension(caller): Extension<Caller>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let pg = pg(&gateway)?;
    let input = policy_input(&gateway, &body)?;
    let now = now(&gateway);
    let mut tx = pg.begin().await?;
    let epoch = Pg::bump_epoch(&mut tx).await?;
    if let Some(stored) = Pg::lock_access_policy(&mut tx, &input.short_id).await? {
        if input.revision < stored.revision
            || (input.revision == stored.revision && !input.matches(&stored))
        {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "revision_conflict",
                "The revision is older than the stored one, or was used for another policy; nothing was changed.",
            )
            .with_details(json!({ "currentRevision": stored.revision })));
        }
        if input.revision == stored.revision {
            tx.rollback()
                .await
                .map_err(|e| ApiError::from_storage(&e.into()))?;
            // The answer to the commit may have been lost, so make sure the listener knows it.
            gateway
                .policy
                .access_committed(stored.epoch, &stored.short_id, Some(stored.clone()))
                .await;
            return Ok(json(StatusCode::OK, PolicyView::from(stored)));
        }
    }
    let stored = Pg::upsert_access_policy(&mut tx, &input, epoch, now).await?;
    Pg::audit(
        &mut tx,
        "subscription.access.update",
        Some(&target(&input.short_id)),
        Some(json!({
            "locked": stored.locked,
            "allowed": stored.allowed_hwids.len(),
            "enrollmentUntil": stored.enrollment_until,
            "revision": stored.revision,
            "hasOverride": stored.response_override.is_some(),
        })),
        Some(caller.slot.as_str()),
        now,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| ApiError::from_storage(&e.into()))?;
    gateway
        .policy
        .access_committed(epoch, &stored.short_id, Some(stored.clone()))
        .await;
    Ok(json(StatusCode::OK, PolicyView::from(stored)))
}

/// The required `shortId` query parameter.
fn query_short_id(request: &Request) -> Result<String, ApiError> {
    let mut issues = Vec::new();
    let mut short_id = None;
    for (k, v) in input::query_pairs(request.uri().query()) {
        match k.as_str() {
            "shortId" if is_valid_short_id(&v) => short_id = Some(v),
            "shortId" => issues.push(issue("shortId", "is not a valid short ID")),
            other => issues.push(issue(other, "is not a known query parameter")),
        }
    }
    match short_id {
        Some(s) if issues.is_empty() => Ok(s),
        _ => {
            if issues.is_empty() {
                issues.push(issue("shortId", "is required"));
            }
            Err(ApiError::validation(issues))
        }
    }
}

/// `GET /subscriptions/access-policy?shortId=`: the stored policy, read from PostgreSQL.
pub async fn show_policy(gateway: Inject<Gateway>, request: Request) -> Result<Response, ApiError> {
    let pg = pg(&gateway)?;
    let short_id = query_short_id(&request)?;
    match pg.get_access_policy(&short_id).await? {
        Some(policy) => Ok(json(StatusCode::OK, PolicyView::from(policy))),
        None => Err(ApiError::not_found(
            "policy_not_found",
            "The subscription has no access policy.",
        )),
    }
}

/// `DELETE /subscriptions/access-policy`: remove the policy and its attempts. Idempotent.
pub async fn delete_policy(
    gateway: Inject<Gateway>,
    Extension(caller): Extension<Caller>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let pg = pg(&gateway)?;
    let obj = input::object(&body, false)?;
    let mut issues = Vec::new();
    let mut f = Fields::new(&obj, "", &mut issues);
    f.only(&["shortId"]);
    let short_id = match f.short_id() {
        Some(s) if issues.is_empty() => s,
        _ => return Err(ApiError::validation(issues)),
    };
    let now = now(&gateway);
    // Nothing stored and nothing enforced: no change, so no epoch bump and no audit record.
    if pg.get_access_policy(&short_id).await?.is_none() && !gateway.policy.is_locked_here(&short_id)
    {
        pg.delete_attempts(&short_id, None).await?;
        return Ok(json(
            StatusCode::OK,
            json!({ "shortId": short_id, "removed": false }),
        ));
    }
    let mut tx = pg.begin().await?;
    let epoch = Pg::bump_epoch(&mut tx).await?;
    let removed = Pg::delete_access_policy(&mut tx, &short_id).await?;
    Pg::audit(
        &mut tx,
        "subscription.access.delete",
        Some(&target(&short_id)),
        Some(json!({ "removed": removed })),
        Some(caller.slot.as_str()),
        now,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| ApiError::from_storage(&e.into()))?;
    gateway
        .policy
        .access_committed(epoch, &short_id, None)
        .await;
    Ok(json(
        StatusCode::OK,
        json!({ "shortId": short_id, "removed": removed }),
    ))
}

/// `GET /subscriptions/access-attempts?shortId=`: refused devices, most recent first.
pub async fn list_attempts(
    gateway: Inject<Gateway>,
    request: Request,
) -> Result<Response, ApiError> {
    let pg = pg(&gateway)?;
    let short_id = query_short_id(&request)?;
    let items = pg
        .list_attempts(&short_id, now(&gateway) - RETENTION)
        .await?;
    Ok(json(StatusCode::OK, json!({ "items": items })))
}

/// `DELETE /subscriptions/access-attempts`: remove one device's attempts, or all of them.
pub async fn delete_attempts(gateway: Inject<Gateway>, body: Bytes) -> Result<Response, ApiError> {
    let pg = pg(&gateway)?;
    let obj = input::object(&body, false)?;
    let mut issues = Vec::new();
    let mut f = Fields::new(&obj, "", &mut issues);
    f.only(&["shortId", "hwid"]);
    // With an HWID both fields are validated as a device identity.
    let (short_id, hwid) = if f.get("hwid").is_some() {
        f.identity()
            .map_or((None, None), |k| (Some(k.short_id), Some(k.hwid)))
    } else {
        (f.short_id(), None)
    };
    let short_id = match short_id {
        Some(s) if issues.is_empty() => s,
        _ => return Err(ApiError::validation(issues)),
    };
    let removed = pg.delete_attempts(&short_id, hwid.as_deref()).await?;
    Ok(json(
        StatusCode::OK,
        json!({ "shortId": short_id, "removed": removed }),
    ))
}
