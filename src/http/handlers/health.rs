//! `GET /api/v1/health`: sanitized management health for authenticated clients. The
//! unauthenticated liveness probe is `/healthz` outside the API prefix.

use std::sync::atomic::Ordering;

use laravel::http::{Response, StatusCode};
use laravel::prelude::*;
use serde_json::json;

use super::json;
use crate::services::gateway::Gateway;

pub async fn show(gateway: Inject<Gateway>) -> Response {
    let r = &gateway.readiness;
    json(
        StatusCode::OK,
        json!({
            "status": "ok",
            "schemaReady": r.schema_ready.load(Ordering::Acquire),
            "settingsLoaded": r.settings_loaded.load(Ordering::Acquire),
            "epochAuthoritative": r.epoch_authoritative.load(Ordering::Acquire),
            "settingsVersion": gateway.settings.load().version,
            "decisionEpoch": gateway.policy.epoch().get(),
        }),
    )
}
