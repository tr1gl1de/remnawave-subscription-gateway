//! Device blocks and per-device response overrides.
//!
//! Every mutation runs in one transaction that first bumps the decision epoch (which also
//! serializes concurrent mutations on the `gateway_state` row, so locks are always taken in the
//! same order), writes the blocks and an audit record per device (identity digest only, never the
//! raw reason), commits, and only then calls `PolicyEngine::committed` and answers.

use std::collections::HashSet;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use laravel::axum::Extension;
use laravel::axum::body::Bytes;
use laravel::http::{Request, Response, StatusCode};
use laravel::prelude::*;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde_json::{Map, Value, json};

use super::{BlockView, json, pg};
use crate::auth::service::db_now;
use crate::domain::DeviceKey;
use crate::http::error::{ApiError, issue};
use crate::http::input::{self, Fields, MAX_BULK_ITEMS};
use crate::http::middleware::Caller;
use crate::services::gateway::Gateway;
use crate::settings::{
    MAX_OVERRIDE_BYTES, ValidationIssue, apply_patch, check_size, resolve_with_defaults,
};
use crate::storage::pg::{BlockInput, Pg, Tx};

pub const DEFAULT_PAGE_SIZE: u32 = 50;
pub const MAX_PAGE_SIZE: u32 = 100;

/// Merge `patch` into `base` (both sparse settings layers), then check the size and validate the
/// whole configuration merged over the current global layer. An empty result means no override.
pub(crate) fn merged_override(
    gateway: &Gateway,
    base: Option<&Value>,
    patch: &Value,
    field: &str,
) -> Result<Option<Value>, Vec<ValidationIssue>> {
    let prefixed = |issues: Vec<ValidationIssue>| -> Vec<ValidationIssue> {
        issues
            .into_iter()
            .map(|i| {
                let f = if i.field.is_empty() {
                    field.to_owned()
                } else {
                    format!("{field}.{}", i.field)
                };
                issue(f, i.message)
            })
            .collect()
    };
    let empty = Value::Object(Map::new());
    let layer = apply_patch(base.unwrap_or(&empty), patch).map_err(|e| prefixed(e.0))?;
    if layer.as_object().is_some_and(Map::is_empty) {
        return Ok(None);
    }
    check_size(&layer, MAX_OVERRIDE_BYTES, "").map_err(|e| prefixed(e.0))?;
    let global = gateway.settings.load();
    resolve_with_defaults(&global.layer, Some(&layer)).map_err(|e| prefixed(e.0))?;
    Ok(Some(layer))
}

/// Parse one block item (also used by the bulk endpoint).
fn block_input(
    gateway: &Gateway,
    obj: &Map<String, Value>,
    prefix: &str,
    now: Timestamp,
    issues: &mut Vec<ValidationIssue>,
) -> Option<BlockInput> {
    let mut f = Fields::new(obj, prefix, issues);
    f.only(&["shortId", "hwid", "reason", "expiresAt", "responseOverride"]);
    let key = f.identity();
    let reason = f.reason();
    let expires_at = f.future_timestamp("expiresAt", now);
    let had_expiry = f.get("expiresAt").is_some();
    let patch = f.optional_object("responseOverride");
    let field = f.path("responseOverride");
    let response_override = match patch {
        Some(p) => match merged_override(gateway, None, &p, &field) {
            Ok(o) => o,
            Err(more) => {
                issues.extend(more);
                None
            }
        },
        None => None,
    };
    if had_expiry && expires_at.is_none() {
        return None;
    }
    Some(BlockInput {
        key: key?,
        reason,
        expires_at,
        response_override,
    })
}

fn block_audit(input: &BlockInput, created: bool) -> Value {
    json!({
        "created": created,
        "hasReason": input.reason.is_some(),
        "expiresAt": input.expires_at,
        "hasOverride": input.response_override.is_some(),
    })
}

async fn commit(gateway: &Gateway, tx: Tx, epoch: u64, keys: &[DeviceKey]) -> Result<(), ApiError> {
    tx.commit()
        .await
        .map_err(|e| ApiError::from_storage(&e.into()))?;
    gateway.policy.committed(epoch, keys).await;
    Ok(())
}

fn now(gateway: &Gateway) -> Timestamp {
    db_now(gateway.clock.now())
}

/// `POST /devices/block`: idempotent upsert. `201` when created, `200` when updated. The request
/// describes the whole block: omitted optional fields are stored as `null`.
pub async fn block(
    gateway: Inject<Gateway>,
    Extension(caller): Extension<Caller>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let pg = pg(&gateway)?;
    let obj = input::object(&body, false)?;
    let now = now(&gateway);
    let mut issues = Vec::new();
    let input = block_input(&gateway, &obj, "", now, &mut issues);
    let input = match input {
        Some(i) if issues.is_empty() => i,
        _ => return Err(ApiError::validation(issues)),
    };
    let mut tx = pg.begin().await?;
    let epoch = Pg::bump_epoch(&mut tx).await?;
    let (record, created) = Pg::upsert_block(&mut tx, &input, now).await?;
    Pg::audit(
        &mut tx,
        "device.block",
        Some(&input.key),
        Some(block_audit(&input, created)),
        Some(caller.slot.as_str()),
        now,
    )
    .await?;
    commit(&gateway, tx, epoch, std::slice::from_ref(&input.key)).await?;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok(json(status, BlockView::of(record, now)))
}

fn identity_only(obj: &Map<String, Value>) -> Result<DeviceKey, ApiError> {
    let mut issues = Vec::new();
    let mut f = Fields::new(obj, "", &mut issues);
    f.only(&["shortId", "hwid"]);
    let key = f.identity();
    match key {
        Some(k) if issues.is_empty() => Ok(k),
        _ => Err(ApiError::validation(issues)),
    }
}

/// `POST /devices/unblock`: idempotent remove; `200` with `blocked: false` even when absent.
pub async fn unblock(
    gateway: Inject<Gateway>,
    Extension(caller): Extension<Caller>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let pg = pg(&gateway)?;
    let key = identity_only(&input::object(&body, false)?)?;
    let now = now(&gateway);
    // Nothing stored: answer without a transaction or an epoch bump (no change, no audit).
    if pg.get_block(&key).await?.is_none() {
        return Ok(json(
            StatusCode::OK,
            json!({ "shortId": key.short_id, "hwid": key.hwid, "blocked": false, "removed": false }),
        ));
    }
    let mut tx = pg.begin().await?;
    let epoch = Pg::bump_epoch(&mut tx).await?;
    let removed = Pg::delete_block(&mut tx, &key).await?.is_some();
    Pg::audit(
        &mut tx,
        "device.unblock",
        Some(&key),
        Some(json!({ "removed": removed })),
        Some(caller.slot.as_str()),
        now,
    )
    .await?;
    commit(&gateway, tx, epoch, std::slice::from_ref(&key)).await?;
    Ok(json(
        StatusCode::OK,
        json!({ "shortId": key.short_id, "hwid": key.hwid, "blocked": false, "removed": removed }),
    ))
}

/// `POST /devices/check`: the authoritative status from PostgreSQL. An expired block is reported
/// with its fields and `blocked: false`.
pub async fn check(gateway: Inject<Gateway>, body: Bytes) -> Result<Response, ApiError> {
    let pg = pg(&gateway)?;
    let key = identity_only(&input::object(&body, false)?)?;
    let now = now(&gateway);
    let view = match pg.get_block(&key).await? {
        Some(record) => BlockView::of(record, now),
        None => BlockView::absent(key),
    };
    Ok(json(StatusCode::OK, view))
}

pub fn encode_cursor(at: Timestamp, id: Uuid) -> String {
    URL_SAFE_NO_PAD.encode(format!("{}:{id}", at.as_microsecond()))
}

pub fn decode_cursor(cursor: &str) -> Option<(Timestamp, Uuid)> {
    let raw = String::from_utf8(URL_SAFE_NO_PAD.decode(cursor).ok()?).ok()?;
    let (micros, id) = raw.split_once(':')?;
    Some((
        Timestamp::from_microsecond(micros.parse().ok()?).ok()?,
        id.parse().ok()?,
    ))
}

/// `GET /devices/blocked?limit=&cursor=&shortId=`: every stored block (expired ones included,
/// with `blocked: false`) ordered by creation time, then id. The cursor is opaque and stable:
/// rows created or deleted elsewhere never shift a page boundary.
pub async fn list(gateway: Inject<Gateway>, request: Request) -> Result<Response, ApiError> {
    let pg = pg(&gateway)?;
    let mut issues = Vec::new();
    let (mut limit, mut cursor, mut short_id) = (DEFAULT_PAGE_SIZE, None, None);
    for (k, v) in input::query_pairs(request.uri().query()) {
        match k.as_str() {
            "limit" => match v.parse::<u32>() {
                Ok(n) if (1..=MAX_PAGE_SIZE).contains(&n) => limit = n,
                _ => issues.push(issue(
                    "limit",
                    format!("must be an integer from 1 to {MAX_PAGE_SIZE}"),
                )),
            },
            "cursor" if v.is_empty() => {}
            "cursor" => match decode_cursor(&v) {
                Some(c) => cursor = Some(c),
                None => {
                    return Err(ApiError::bad_request(
                        "invalid_cursor",
                        "The cursor is not valid; start again without one.",
                    ));
                }
            },
            "shortId" if v.is_empty() => {}
            "shortId" if crate::domain::is_valid_short_id(&v) => short_id = Some(v),
            "shortId" => issues.push(issue("shortId", "is not a valid short ID")),
            other => issues.push(issue(other, "is not a known query parameter")),
        }
    }
    if !issues.is_empty() {
        return Err(ApiError::validation(issues));
    }
    let page = pg.list_blocks(short_id.as_deref(), cursor, limit).await?;
    let now = now(&gateway);
    let items: Vec<BlockView> = page
        .items
        .into_iter()
        .map(|r| BlockView::of(r, now))
        .collect();
    Ok(json(
        StatusCode::OK,
        json!({
            "items": items,
            "nextCursor": page.next_cursor.map(|(t, id)| encode_cursor(t, id)),
        }),
    ))
}

/// The `items` array of a bulk request, `1..=100` objects.
fn bulk_items(obj: &Map<String, Value>) -> Result<Vec<Map<String, Value>>, ApiError> {
    let mut issues = Vec::new();
    let mut f = Fields::new(obj, "", &mut issues);
    f.only(&["items"]);
    let items = match obj.get("items") {
        Some(Value::Array(items)) if (1..=MAX_BULK_ITEMS).contains(&items.len()) => items,
        Some(Value::Array(_)) => {
            issues.push(issue(
                "items",
                format!("must contain 1 to {MAX_BULK_ITEMS} items"),
            ));
            return Err(ApiError::validation(issues));
        }
        _ => {
            issues.push(issue("items", "is required and must be an array"));
            return Err(ApiError::validation(issues));
        }
    };
    let mut out = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        match item {
            Value::Object(m) => out.push(m.clone()),
            _ => issues.push(issue(format!("items[{i}]"), "must be an object")),
        }
    }
    if issues.is_empty() {
        Ok(out)
    } else {
        Err(ApiError::validation(issues))
    }
}

fn reject_duplicates(keys: &[(usize, &DeviceKey)], issues: &mut Vec<ValidationIssue>) {
    let mut seen = HashSet::new();
    for (i, k) in keys {
        if !seen.insert(*k) {
            issues.push(issue(
                format!("items[{i}]"),
                "repeats a device already in this request",
            ));
        }
    }
}

/// `POST /devices/block/bulk`: validates every item before changing anything, then upserts all of
/// them in one transaction with one epoch bump.
pub async fn block_bulk(
    gateway: Inject<Gateway>,
    Extension(caller): Extension<Caller>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let pg = pg(&gateway)?;
    let items = bulk_items(&input::object(&body, false)?)?;
    let now = now(&gateway);
    let mut issues = Vec::new();
    let inputs: Vec<Option<BlockInput>> = items
        .iter()
        .enumerate()
        .map(|(i, m)| block_input(&gateway, m, &format!("items[{i}]."), now, &mut issues))
        .collect();
    let keys: Vec<(usize, &DeviceKey)> = inputs
        .iter()
        .enumerate()
        .filter_map(|(i, b)| b.as_ref().map(|b| (i, &b.key)))
        .collect();
    reject_duplicates(&keys, &mut issues);
    if !issues.is_empty() || inputs.iter().any(Option::is_none) {
        return Err(ApiError::validation(issues));
    }
    let inputs: Vec<BlockInput> = inputs.into_iter().flatten().collect();
    // Lock rows in a fixed order.
    let mut order: Vec<usize> = (0..inputs.len()).collect();
    order.sort_by(|&a, &b| {
        (&inputs[a].key.short_id, &inputs[a].key.hwid)
            .cmp(&(&inputs[b].key.short_id, &inputs[b].key.hwid))
    });
    let mut results = vec![None; inputs.len()];
    let mut tx = pg.begin().await?;
    let epoch = Pg::bump_epoch(&mut tx).await?;
    let (mut created, mut updated) = (0u32, 0u32);
    for i in order {
        let input = &inputs[i];
        let (record, was_created) = Pg::upsert_block(&mut tx, input, now).await?;
        if was_created {
            created += 1;
        } else {
            updated += 1;
        }
        Pg::audit(
            &mut tx,
            "device.block.bulk",
            Some(&input.key),
            Some(block_audit(input, was_created)),
            Some(caller.slot.as_str()),
            now,
        )
        .await?;
        results[i] = Some(BlockView::of(record, now));
    }
    let keys: Vec<DeviceKey> = inputs.iter().map(|b| b.key.clone()).collect();
    commit(&gateway, tx, epoch, &keys).await?;
    let items: Vec<BlockView> = results.into_iter().flatten().collect();
    Ok(json(
        StatusCode::OK,
        json!({ "items": items, "created": created, "updated": updated }),
    ))
}

/// `POST /devices/unblock/bulk`: like `block/bulk`, for removals.
pub async fn unblock_bulk(
    gateway: Inject<Gateway>,
    Extension(caller): Extension<Caller>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let pg = pg(&gateway)?;
    let items = bulk_items(&input::object(&body, false)?)?;
    let mut issues = Vec::new();
    let keys: Vec<Option<DeviceKey>> = items
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let mut f = Fields::new(m, format!("items[{i}]."), &mut issues);
            f.only(&["shortId", "hwid"]);
            f.identity()
        })
        .collect();
    let indexed: Vec<(usize, &DeviceKey)> = keys
        .iter()
        .enumerate()
        .filter_map(|(i, k)| k.as_ref().map(|k| (i, k)))
        .collect();
    reject_duplicates(&indexed, &mut issues);
    if !issues.is_empty() || keys.iter().any(Option::is_none) {
        return Err(ApiError::validation(issues));
    }
    let keys: Vec<DeviceKey> = keys.into_iter().flatten().collect();
    let mut order: Vec<usize> = (0..keys.len()).collect();
    order.sort_by(|&a, &b| {
        (&keys[a].short_id, &keys[a].hwid).cmp(&(&keys[b].short_id, &keys[b].hwid))
    });
    let now = now(&gateway);
    let mut removed = vec![false; keys.len()];
    let mut tx = pg.begin().await?;
    let epoch = Pg::bump_epoch(&mut tx).await?;
    for i in order {
        removed[i] = Pg::delete_block(&mut tx, &keys[i]).await?.is_some();
        Pg::audit(
            &mut tx,
            "device.unblock.bulk",
            Some(&keys[i]),
            Some(json!({ "removed": removed[i] })),
            Some(caller.slot.as_str()),
            now,
        )
        .await?;
    }
    commit(&gateway, tx, epoch, &keys).await?;
    let count = removed.iter().filter(|r| **r).count();
    let items: Vec<Value> = keys
        .iter()
        .zip(&removed)
        .map(|(k, r)| json!({ "shortId": k.short_id, "hwid": k.hwid, "blocked": false, "removed": r }))
        .collect();
    Ok(json(
        StatusCode::OK,
        json!({ "items": items, "removed": count }),
    ))
}

/// `PATCH /devices/blocked-response`: merge `responseOverride` (merge-patch semantics of the
/// settings layers) into the override of an existing block. `404` when the device has no block.
pub async fn patch_override(
    gateway: Inject<Gateway>,
    Extension(caller): Extension<Caller>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let pg = pg(&gateway)?;
    let obj = input::object(&body, false)?;
    let mut issues = Vec::new();
    let mut f = Fields::new(&obj, "", &mut issues);
    f.only(&["shortId", "hwid", "responseOverride"]);
    let key = f.identity();
    let patch = f.required_object("responseOverride");
    let (Some(key), Some(patch), true) = (key, patch, issues.is_empty()) else {
        return Err(ApiError::validation(issues));
    };
    let now = now(&gateway);
    let mut tx = pg.begin().await?;
    let epoch = Pg::bump_epoch(&mut tx).await?;
    let Some(existing) = Pg::lock_block(&mut tx, &key).await? else {
        return Err(no_block());
    };
    let layer = merged_override(
        &gateway,
        existing.response_override.as_ref(),
        &patch,
        "responseOverride",
    )
    .map_err(ApiError::validation)?;
    let record = Pg::set_override(&mut tx, &key, layer.as_ref(), now).await?;
    Pg::audit(
        &mut tx,
        "device.override.update",
        Some(&key),
        Some(json!({ "hasOverride": layer.is_some() })),
        Some(caller.slot.as_str()),
        now,
    )
    .await?;
    commit(&gateway, tx, epoch, std::slice::from_ref(&key)).await?;
    Ok(json(StatusCode::OK, BlockView::of(record, now)))
}

/// `DELETE /devices/blocked-response` with a JSON identity body: remove the override of an
/// existing block, so the global settings apply. `404` when the device has no block.
pub async fn delete_override(
    gateway: Inject<Gateway>,
    Extension(caller): Extension<Caller>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let pg = pg(&gateway)?;
    let key = identity_only(&input::object(&body, false)?)?;
    let now = now(&gateway);
    let mut tx = pg.begin().await?;
    let epoch = Pg::bump_epoch(&mut tx).await?;
    if Pg::lock_block(&mut tx, &key).await?.is_none() {
        return Err(no_block());
    }
    let record = Pg::set_override(&mut tx, &key, None, now).await?;
    Pg::audit(
        &mut tx,
        "device.override.reset",
        Some(&key),
        None,
        Some(caller.slot.as_str()),
        now,
    )
    .await?;
    commit(&gateway, tx, epoch, std::slice::from_ref(&key)).await?;
    Ok(json(StatusCode::OK, BlockView::of(record, now)))
}

fn no_block() -> ApiError {
    ApiError::not_found("block_not_found", "The device has no block.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors_round_trip_and_reject_garbage() {
        let t = Timestamp::from_microsecond(1_767_225_600_123_456).unwrap();
        let id = laravel::str::uuid();
        assert_eq!(decode_cursor(&encode_cursor(t, id)), Some((t, id)));
        assert_eq!(decode_cursor("not-a-cursor"), None);
        assert_eq!(decode_cursor(""), None);
    }
}
