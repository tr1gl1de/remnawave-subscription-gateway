//! Wire shapes of the management API for the generated OpenAPI document.
//!
//! The handlers read raw bodies and validate them field by field (see `http::input`), so these
//! types are documentation only: they mirror what the handlers accept and return, and nothing
//! deserializes into them in production. Field constraints repeat the validation rules documented
//! in `docs/api/index.md`.

use std::collections::BTreeMap;

use laravel_openapi::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A sparse placeholder-settings layer. Keys that are missing inherit; `null` clears an optional
/// value or removes a required one from the layer; objects merge recursively; arrays and scalars
/// replace. The merged result is validated as a whole (global layer at most 32 KiB, per-device
/// override at most 16 KiB).
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "schemars", transparent)]
#[schemars(extend("examples" = [{"supportUrl": "https://support.example.com", "announce": {"text": "Device blocked"}}]))]
pub struct SettingsLayer(pub BTreeMap<String, Value>);

/// The error envelope every `/api/v1` error uses, with `Cache-Control: no-store`.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "schemars")]
#[schemars(extend("examples" = [{"error": {"code": "validation_failed", "message": "The request is invalid.", "details": {"issues": [{"field": "hwid", "message": "must be 10 to 64 characters: letters, digits, '=', '-'"}]}}}]))]
pub struct ErrorEnvelope {
    pub error: ErrorBody,
}

/// The error object.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "schemars")]
pub struct ErrorBody {
    /// Stable machine-readable code, for example `unauthorized`, `validation_failed`,
    /// `version_conflict`, `block_not_found`, `storage_unavailable` or `management_unavailable`.
    /// Branch on the code, not on the message.
    pub code: String,
    /// Fixed human-readable text. It never echoes submitted values, tokens, reasons or storage
    /// error texts.
    pub message: String,
    /// Extra structured data, present for `validation_failed`, `version_conflict` and
    /// `revision_conflict`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<ErrorDetails>,
}

/// Structured error details; which members are present depends on `error.code`.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
pub struct ErrorDetails {
    /// One entry per invalid field (`validation_failed`). Item fields are addressed as
    /// `items[3].hwid`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issues: Option<Vec<ValidationIssue>>,
    /// The version that is current now (`version_conflict`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_version: Option<i64>,
    /// The revision stored now (`revision_conflict`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_revision: Option<i64>,
}

/// One invalid field.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "schemars")]
pub struct ValidationIssue {
    /// Path of the field, for example `hwid` or `items[3].hwid`.
    pub field: String,
    /// What is wrong, without the submitted value.
    pub message: String,
}

/// The identity of a device: `shortId` and `hwid`, matched exactly and never normalized, globally
/// across all subscription domains.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
#[schemars(extend("examples" = [{"shortId": "synthetic123", "hwid": "synthetic-device-01"}]))]
pub struct DeviceIdentity {
    /// Subscription short ID: 1 to 128 of letters, digits, `-`, `_`, `.`, `~`.
    #[schemars(
        length(min = 1, max = 128),
        regex(pattern = "^[A-Za-z0-9._~-]{1,128}$")
    )]
    pub short_id: String,
    /// Remnawave HWID: 10 to 64 of letters, digits, `=`, `-`.
    #[schemars(length(min = 10, max = 64), regex(pattern = "^[A-Za-z0-9=-]{10,64}$"))]
    pub hwid: String,
}

/// Request to create or replace the block of a device. The request describes the whole block: an
/// omitted optional field is stored as `null`, so an update clears it.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
#[schemars(extend("examples" = [{"shortId": "synthetic123", "hwid": "synthetic-device-01", "reason": "internal only", "expiresAt": null, "responseOverride": null}]))]
pub struct BlockRequest {
    /// Subscription short ID: 1 to 128 of letters, digits, `-`, `_`, `.`, `~`.
    #[schemars(
        length(min = 1, max = 128),
        regex(pattern = "^[A-Za-z0-9._~-]{1,128}$")
    )]
    pub short_id: String,
    /// Remnawave HWID: 10 to 64 of letters, digits, `=`, `-`.
    #[schemars(length(min = 10, max = 64), regex(pattern = "^[A-Za-z0-9=-]{10,64}$"))]
    pub hwid: String,
    /// Internal reason, at most 1000 characters. Never shown to the device and never written to
    /// the audit log.
    #[schemars(length(max = 1000))]
    pub reason: Option<String>,
    /// RFC 3339 timestamp with an offset, strictly in the future; stored in UTC with microsecond
    /// precision. `null` or omitted means permanent.
    #[schemars(extend("format" = "date-time"))]
    pub expires_at: Option<String>,
    /// A sparse settings layer for this device, at most 16 KiB, validated merged over the current
    /// global settings. An empty object means no override.
    pub response_override: Option<SettingsLayer>,
}

/// The status of a device. `blocked` says whether a stored block is active now: an expired block
/// is reported with its fields and `blocked: false` and no longer blocks. A device without a
/// block has only `shortId`, `hwid` and `blocked: false`.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
#[schemars(extend("examples" = [{"shortId": "synthetic123", "hwid": "synthetic-device-01", "blocked": true, "id": "6f2c0b8e-0000-4000-8000-000000000001", "reason": "internal only", "expiresAt": null, "responseOverride": null, "createdAt": "2026-12-06T10:00:00Z", "updatedAt": "2026-12-06T10:00:00Z", "version": 1}]))]
pub struct BlockStatus {
    pub short_id: String,
    pub hwid: String,
    /// Whether the block is active now.
    pub blocked: bool,
    /// Block ID. Absent when the device has no block.
    #[schemars(extend("format" = "uuid"))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Internal reason.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// When the block expires; `null` is permanent.
    #[schemars(extend("format" = "date-time"))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    /// The per-device settings layer, `null` without one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_override: Option<SettingsLayer>,
    #[schemars(extend("format" = "date-time"))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[schemars(extend("format" = "date-time"))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    /// Incremented by every change of this block.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<i64>,
}

/// The result of removing a block.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
#[schemars(extend("examples" = [{"shortId": "synthetic123", "hwid": "synthetic-device-01", "blocked": false, "removed": true}]))]
pub struct UnblockResult {
    pub short_id: String,
    pub hwid: String,
    /// Always `false`.
    pub blocked: bool,
    /// `false` when the device had no block (the call is still a success).
    pub removed: bool,
}

/// Query of `GET /devices/blocked`.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
pub struct ListQuery {
    /// Page size, 1 to 100. Defaults to 50.
    #[schemars(range(min = 1, max = 100), extend("default" = 50))]
    pub limit: Option<u32>,
    /// Opaque cursor: pass `nextCursor` of the previous page back unchanged. Blocks added or
    /// removed meanwhile never shift a page boundary. An invalid cursor is `400 invalid_cursor`.
    pub cursor: Option<String>,
    /// Only blocks of this short ID.
    #[schemars(
        length(min = 1, max = 128),
        regex(pattern = "^[A-Za-z0-9._~-]{1,128}$")
    )]
    pub short_id: Option<String>,
}

/// A page of blocks, ordered by creation time and ID. Expired blocks are included
/// (`blocked: false`).
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
pub struct BlockPage {
    pub items: Vec<BlockStatus>,
    /// Cursor of the next page; `null` on the last page.
    pub next_cursor: Option<String>,
}

/// Bulk block request: 1 to 100 items, all validated first, then committed in one transaction.
/// One invalid or repeated item rejects the whole request with `422` and per-item fields.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "schemars")]
pub struct BulkBlockRequest {
    #[schemars(length(min = 1, max = 100))]
    pub items: Vec<BlockRequest>,
}

/// Bulk block result, items in request order.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "schemars")]
pub struct BulkBlockResponse {
    pub items: Vec<BlockStatus>,
    pub created: u32,
    pub updated: u32,
}

/// Bulk unblock request: 1 to 100 identities, all validated first, one transaction.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "schemars")]
pub struct BulkUnblockRequest {
    #[schemars(length(min = 1, max = 100))]
    pub items: Vec<DeviceIdentity>,
}

/// Bulk unblock result, items in request order.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "schemars")]
pub struct BulkUnblockResponse {
    pub items: Vec<UnblockResult>,
    /// How many blocks existed and were removed.
    pub removed: u32,
}

/// Merge a patch into the override of an existing block.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
pub struct OverridePatchRequest {
    /// Subscription short ID: 1 to 128 of letters, digits, `-`, `_`, `.`, `~`.
    #[schemars(
        length(min = 1, max = 128),
        regex(pattern = "^[A-Za-z0-9._~-]{1,128}$")
    )]
    pub short_id: String,
    /// Remnawave HWID: 10 to 64 of letters, digits, `=`, `-`.
    #[schemars(length(min = 10, max = 64), regex(pattern = "^[A-Za-z0-9=-]{10,64}$"))]
    pub hwid: String,
    /// The patch, merged into the stored override with the settings merge rules.
    pub response_override: SettingsLayer,
}

/// The whole access policy of a subscription; it replaces the stored one.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
#[schemars(extend("examples" = [{"shortId": "synthetic123", "locked": true, "allowedHwids": ["synthetic-device-01"], "enrollmentUntil": null, "revision": 7, "responseOverride": {"announce": {"text": "New devices are turned off"}}}]))]
pub struct AccessPolicyRequest {
    /// Subscription short ID: 1 to 128 of letters, digits, `-`, `_`, `.`, `~`.
    #[schemars(
        length(min = 1, max = 128),
        regex(pattern = "^[A-Za-z0-9._~-]{1,128}$")
    )]
    pub short_id: String,
    /// Whether only approved devices get the real subscription. `false` behaves as no policy.
    pub locked: bool,
    /// Approved HWIDs, at most 200, each 10 to 64 of letters, digits, `=`, `-`. Order and
    /// repeats don't matter.
    #[schemars(
        length(max = 200),
        inner(length(min = 10, max = 64), regex(pattern = "^[A-Za-z0-9=-]{10,64}$"))
    )]
    pub allowed_hwids: Vec<String>,
    /// RFC 3339 timestamp with an offset. Until then every device may connect. `null`, omitted or
    /// in the past means no enrollment window.
    #[schemars(extend("format" = "date-time"))]
    pub enrollment_until: Option<String>,
    /// Chosen by the client, from 0, increased with every change.
    #[schemars(range(min = 0))]
    pub revision: i64,
    /// A sparse settings layer for the placeholder of refused devices, at most 16 KiB. Without
    /// one they get the global blocked-response settings, whose built-in text is about a block.
    pub response_override: Option<SettingsLayer>,
}

/// A stored access policy.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
pub struct AccessPolicyView {
    pub short_id: String,
    pub locked: bool,
    /// Sorted, without repeats.
    pub allowed_hwids: Vec<String>,
    /// The end of the enrollment window; it may be in the past.
    #[schemars(extend("format" = "date-time"))]
    pub enrollment_until: Option<String>,
    pub revision: i64,
    pub response_override: Option<SettingsLayer>,
    #[schemars(extend("format" = "date-time"))]
    pub created_at: String,
    #[schemars(extend("format" = "date-time"))]
    pub updated_at: String,
}

/// The subscription whose access policy to remove.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
#[schemars(extend("examples" = [{"shortId": "synthetic123"}]))]
pub struct AccessPolicyDelete {
    /// Subscription short ID: 1 to 128 of letters, digits, `-`, `_`, `.`, `~`.
    #[schemars(
        length(min = 1, max = 128),
        regex(pattern = "^[A-Za-z0-9._~-]{1,128}$")
    )]
    pub short_id: String,
}

/// The result of removing an access policy.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
pub struct PolicyRemoved {
    pub short_id: String,
    /// `false` when there was no policy (the call is still a success).
    pub removed: bool,
}

/// Query of the access policy and attempt reads.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
pub struct SubscriptionQuery {
    /// Subscription short ID: 1 to 128 of letters, digits, `-`, `_`, `.`, `~`.
    #[schemars(
        length(min = 1, max = 128),
        regex(pattern = "^[A-Za-z0-9._~-]{1,128}$")
    )]
    pub short_id: String,
}

/// A device a locked subscription refused. Everything but the counters is reported by the device
/// itself, without control characters and cut to a bounded length.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
pub struct AccessAttempt {
    pub hwid: String,
    /// From `x-device-model`.
    pub device_model: Option<String>,
    /// From `x-device-os`.
    pub platform: Option<String>,
    /// From `x-ver-os`.
    pub os_version: Option<String>,
    pub user_agent: Option<String>,
    /// Attempts counted, at most one a minute.
    pub attempts: i64,
    #[schemars(extend("format" = "date-time"))]
    pub first_seen_at: String,
    #[schemars(extend("format" = "date-time"))]
    pub last_seen_at: String,
}

/// Refused devices, most recent first, at most 20.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "schemars")]
pub struct AccessAttempts {
    pub items: Vec<AccessAttempt>,
}

/// Which attempts to remove.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
#[schemars(extend("examples" = [{"shortId": "synthetic123", "hwid": "synthetic-device-01"}]))]
pub struct AttemptsDelete {
    /// Subscription short ID: 1 to 128 of letters, digits, `-`, `_`, `.`, `~`.
    #[schemars(
        length(min = 1, max = 128),
        regex(pattern = "^[A-Za-z0-9._~-]{1,128}$")
    )]
    pub short_id: String,
    /// Only this device. Omitted or `null` removes the attempts of every device.
    #[schemars(length(min = 10, max = 64), regex(pattern = "^[A-Za-z0-9=-]{10,64}$"))]
    pub hwid: Option<String>,
}

/// The result of removing attempts.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
pub struct AttemptsRemoved {
    pub short_id: String,
    /// How many devices were removed from the journal.
    pub removed: u64,
}

/// The global blocked-response settings. Also sent as `ETag: "<version>"`.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "schemars")]
pub struct SettingsView {
    /// The stored global layer (sparse).
    pub layer: SettingsLayer,
    /// Built-in defaults merged with the layer.
    pub effective: SettingsLayer,
    /// Version of the layer; `0` means nothing was saved yet (built-in defaults).
    pub version: i64,
}

/// Format of a rendered preview.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(crate = "schemars")]
pub enum PreviewFormat {
    Base64,
    Raw,
    XrayJson,
    Mihomo,
    Singbox,
}

/// Client family a preview is rendered for.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(crate = "schemars")]
pub enum PreviewClient {
    Happ,
    Incy,
    OneXray,
    Other,
}

/// Render the stored global layer plus a candidate patch without saving anything.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "schemars")]
pub struct PreviewRequest {
    /// Candidate patch for the global layer. Defaults to an empty patch.
    pub patch: Option<SettingsLayer>,
    /// Defaults to `base64`.
    pub format: Option<PreviewFormat>,
    /// Defaults to `other`.
    pub client: Option<PreviewClient>,
}

/// A response header of a preview.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[schemars(crate = "schemars")]
pub struct HeaderPair {
    pub name: String,
    pub value: String,
}

/// A rendered preview.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
pub struct PreviewResponse {
    pub format: PreviewFormat,
    pub client: PreviewClient,
    /// Version of the stored global layer the patch was applied to.
    pub base_version: i64,
    pub headers: Vec<HeaderPair>,
    /// The body as text.
    pub body: String,
}

/// Token metadata. Never contains a token or a digest.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
pub struct TokenMetadata {
    #[schemars(extend("format" = "date-time"))]
    pub created_at: String,
    #[schemars(extend("format" = "date-time"))]
    pub updated_at: String,
    /// Incremented by every change to the token state.
    pub version: i64,
    /// Whether a previous token is still inside its grace period.
    pub has_previous: bool,
    /// When the previous token stops working; `null` without one.
    #[schemars(extend("format" = "date-time"))]
    pub previous_expires_at: Option<String>,
}

/// Token metadata and the slot the caller authenticated with.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
pub struct TokenInfo {
    #[serde(flatten)]
    pub metadata: TokenMetadata,
    /// `current` or `previous`.
    pub caller_slot: String,
}

/// Optional body of a rotation.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
#[schemars(extend("examples" = [{"gracePeriodSeconds": 3600}]))]
pub struct RotateRequest {
    /// How long the old token keeps working, in seconds: 0 (revoke it now) to 86400. Defaults to
    /// 3600.
    #[schemars(range(min = 0, max = 86400), extend("default" = 3600))]
    pub grace_period_seconds: Option<u32>,
}

/// The new token, shown once. The response is `Cache-Control: no-store`.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
pub struct RotatedToken {
    /// The new bearer token (`rsgw_` and 64 hex characters). It cannot be fetched again.
    pub token: String,
    pub grace_period_seconds: u32,
    #[serde(flatten)]
    pub metadata: TokenMetadata,
}

/// Sanitized management health.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "schemars")]
#[schemars(extend("examples" = [{"status": "ok", "schemaReady": true, "settingsLoaded": true, "epochAuthoritative": true, "settingsVersion": 3, "decisionEpoch": 42}]))]
pub struct Health {
    /// Always `ok` when the endpoint answers.
    pub status: String,
    pub schema_ready: bool,
    pub settings_loaded: bool,
    pub epoch_authoritative: bool,
    pub settings_version: i64,
    pub decision_epoch: u64,
}
