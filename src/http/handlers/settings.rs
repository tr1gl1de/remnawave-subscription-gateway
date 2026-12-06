//! Global blocked-response settings and the preview renderer.
//!
//! Optimistic concurrency: responses carry `ETag: "<version>"`. A `PATCH` with
//! `If-Match: "<version>"` (or a bare number) whose version is no longer current is refused with
//! `409 version_conflict`, and nothing changes. Without `If-Match` the patch applies to whatever is
//! current. Version `0` means nothing was ever saved (built-in defaults).

use laravel::axum::Extension;
use laravel::axum::body::Bytes;
use laravel::http::{HeaderMap, IntoResponse, Response, StatusCode};
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use super::{json, pg};
use crate::auth::service::db_now;
use crate::http::error::{ApiError, issue};
use crate::http::input::{self, Fields};
use crate::http::middleware::Caller;
use crate::render::{self, ClientFamily, Format, RenderOptions};
use crate::services::gateway::Gateway;
use crate::settings::{
    MAX_GLOBAL_BYTES, ResponseSettings, apply_patch, check_size, resolve_with_defaults,
};
use crate::storage::pg::{GLOBAL_SETTINGS_KEY, Pg};

fn view(layer: &Value, effective: &ResponseSettings, version: i64) -> Response {
    json(
        StatusCode::OK,
        json!({ "layer": layer, "effective": effective, "version": version }),
    )
    .with_header("etag", format!("\"{version}\""))
}

fn empty() -> Value {
    Value::Object(Map::new())
}

/// The persisted global layer and its version, read from PostgreSQL.
async fn current(pg: &Pg) -> Result<(Value, i64), ApiError> {
    Ok(pg
        .get_setting(GLOBAL_SETTINGS_KEY)
        .await?
        .unwrap_or_else(|| (empty(), 0)))
}

/// `GET /settings/blocked-response`: the stored global layer, the effective settings (defaults
/// merged with the layer) and the version, read authoritatively from PostgreSQL.
pub async fn show(gateway: Inject<Gateway>) -> Result<Response, ApiError> {
    let (layer, version) = current(pg(&gateway)?).await?;
    let effective = resolve_with_defaults(&layer, None).map_err(|_| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "settings_invalid",
            "The stored settings are invalid; the gateway keeps using the last valid settings.",
        )
    })?;
    Ok(view(&layer, &effective, version))
}

/// Parse `If-Match`: `"3"`, `W/"3"` or `3`. `None` when absent.
pub fn if_match(headers: &HeaderMap) -> Result<Option<i64>, ApiError> {
    let Some(value) = headers.get("if-match") else {
        return Ok(None);
    };
    let bad = || {
        ApiError::bad_request(
            "invalid_if_match",
            "If-Match must hold one version, such as \"3\".",
        )
    };
    let text = value.to_str().map_err(|_| bad())?.trim();
    let text = text.strip_prefix("W/").unwrap_or(text);
    let text = text
        .strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .unwrap_or(text);
    text.parse::<i64>()
        .ok()
        .filter(|v| *v >= 0)
        .map(Some)
        .ok_or_else(bad)
}

/// `PATCH /settings/blocked-response`: merge the body into the global layer. The merged layer is
/// validated as a whole (at most 32 KiB) before it is stored; after the commit it is installed
/// in the in-memory snapshot the subscription listener renders from.
pub async fn update(
    gateway: Inject<Gateway>,
    Extension(caller): Extension<Caller>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let pg = pg(&gateway)?;
    let expected = if_match(&headers)?;
    let patch = Value::Object(input::object(&body, false)?);
    let now = db_now(gateway.clock.now());
    let mut tx = pg.begin().await?;
    let (layer, version) = Pg::lock_setting_or_empty(&mut tx, GLOBAL_SETTINGS_KEY, now).await?;
    if let Some(expected) = expected
        && expected != version
    {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "version_conflict",
            "The settings changed since you read them; read them again and retry.",
        )
        .with_details(json!({ "currentVersion": version })));
    }
    let next = apply_patch(&layer, &patch)?;
    check_size(&next, MAX_GLOBAL_BYTES, "")?;
    let effective = resolve_with_defaults(&next, None)?;
    let new_version = Pg::put_setting(&mut tx, GLOBAL_SETTINGS_KEY, &next, now).await?;
    Pg::audit(
        &mut tx,
        "settings.update",
        None,
        Some(json!({ "version": new_version })),
        Some(caller.slot.as_str()),
        now,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| ApiError::from_storage(&e.into()))?;
    if gateway.settings.install(new_version, next.clone()).is_err() {
        tracing::error!("validated global settings were rejected by the snapshot");
    }
    Ok(view(&next, &effective, new_version))
}

/// `POST /settings/blocked-response/preview`: render a candidate global patch without saving it.
/// Body: `{"patch": {...}?, "format": "base64"|"raw"|"xray-json"|"mihomo"|"singbox",
/// "client": "happ"|"incy"|"one-xray"|"other"}` (format defaults to `base64`, client to `other`).
pub async fn preview(gateway: Inject<Gateway>, body: Bytes) -> Result<Response, ApiError> {
    let pg = pg(&gateway)?;
    let obj = input::object(&body, true)?;
    let mut issues = Vec::new();
    let mut f = Fields::new(&obj, "", &mut issues);
    f.only(&["patch", "format", "client"]);
    let patch = f.optional_object("patch").unwrap_or_else(empty);
    let format = match f.get("format") {
        None => Some(Format::Base64),
        Some(v) => serde_json::from_value::<Format>(v.clone()).ok(),
    };
    let client = match f.get("client") {
        None => Some(ClientFamily::Other),
        Some(v) => serde_json::from_value::<ClientFamily>(v.clone()).ok(),
    };
    if format.is_none() {
        issues.push(issue(
            "format",
            "must be one of base64, raw, xray-json, mihomo, singbox",
        ));
    }
    if client.is_none() {
        issues.push(issue(
            "client",
            "must be one of happ, incy, one-xray, other",
        ));
    }
    let (Some(format), Some(client), true) = (format, client, issues.is_empty()) else {
        return Err(ApiError::validation(issues));
    };
    let (layer, version) = current(pg).await?;
    let candidate = apply_patch(&layer, &patch)?;
    check_size(&candidate, MAX_GLOBAL_BYTES, "patch")?;
    let settings = resolve_with_defaults(&candidate, None)?;
    let rendered = render::render(
        &settings,
        format,
        client,
        RenderOptions {
            blocked_marker_header: gateway.config.blocked_marker_header,
        },
    )
    .map_err(|_| {
        ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "render_failed",
            "The candidate settings could not be rendered.",
        )
    })?;
    let headers: Vec<Value> = rendered
        .headers
        .iter()
        .map(|(n, v)| json!({ "name": n, "value": v }))
        .collect();
    Ok(json(
        StatusCode::OK,
        json!({
            "format": format,
            "client": client,
            "baseVersion": version,
            "headers": headers,
            "body": String::from_utf8_lossy(&rendered.body),
        }),
    )
    .into_response())
}
