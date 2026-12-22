//! Management API handlers. Every handler runs behind
//! [`authenticate_management`](crate::http::middleware::authenticate_management).

pub mod access;
pub mod devices;
pub mod health;
pub mod settings;
pub mod token;

use laravel::http::{IntoResponse, Json, Response, StatusCode};
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde::Serialize;
use serde_json::Value;

use super::error::ApiError;
use crate::domain::{BlockRecord, DeviceKey};
use crate::services::gateway::Gateway;
use crate::storage::pg::Pg;

/// The database, or `503` when none is configured.
pub(crate) fn pg(gateway: &Gateway) -> Result<&Pg, ApiError> {
    gateway
        .pg
        .as_ref()
        .ok_or_else(ApiError::management_unavailable)
}

pub(crate) fn json(status: StatusCode, value: impl Serialize) -> Response {
    (status, Json(value))
        .into_response()
        .with_header("cache-control", "no-store")
}

/// Unknown routes under `/api/v1`.
pub async fn not_found() -> ApiError {
    ApiError::not_found("route_not_found", "No such management API route.")
}

/// Stored fields of a block.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockFields {
    pub id: Uuid,
    pub reason: Option<String>,
    pub expires_at: Option<Timestamp>,
    pub response_override: Option<Value>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub version: i64,
}

/// A device's status: `blocked` is whether a stored block is active now (an expired block is not).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockView {
    #[serde(flatten)]
    pub identity: DeviceKey,
    pub blocked: bool,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub block: Option<BlockFields>,
}

impl BlockView {
    pub fn of(record: BlockRecord, now: Timestamp) -> Self {
        let blocked = record.is_active_at(now);
        Self {
            identity: DeviceKey::new(record.short_id, record.hwid),
            blocked,
            block: Some(BlockFields {
                id: record.id,
                reason: record.reason,
                expires_at: record.expires_at,
                response_override: record.response_override,
                created_at: record.created_at,
                updated_at: record.updated_at,
                version: record.version,
            }),
        }
    }

    pub fn absent(identity: DeviceKey) -> Self {
        Self {
            identity,
            blocked: false,
            block: None,
        }
    }
}
