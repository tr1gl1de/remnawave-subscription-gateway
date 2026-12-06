//! Bearer-token authentication of every management route, checked against PostgreSQL on each
//! request (no caching), so token changes made with the CLI apply to the next request.
//!
//! Order, so that nothing leaks before the token is checked:
//! 1. no `Authorization: Bearer` header: `401 unauthorized`;
//! 2. no database configured, or schema/settings not ready: `503 management_unavailable`;
//! 3. PostgreSQL error while reading the auth state: `503 storage_unavailable`;
//! 4. no auth state (management not configured yet) or an unknown/expired token: `401 unauthorized`.

use std::fmt;

use laravel::http::{IntoResponse, Next, Request, Response, middleware};
use laravel::prelude::*;

use crate::auth::service::{self, Authentication, TokenSlot};
use crate::auth::token;
use crate::http::error::ApiError;
use crate::services::gateway::Gateway;

/// The authenticated caller, added to the request extensions for the handlers.
#[derive(Clone)]
pub struct Caller {
    pub slot: TokenSlot,
    /// SHA-256 digest of the presented token, for the in-transaction re-check of lifecycle changes.
    pub digest: [u8; 32],
}

impl fmt::Debug for Caller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Caller").field("slot", &self.slot).finish()
    }
}

#[middleware]
pub async fn authenticate_management(
    gateway: Inject<Gateway>,
    mut request: Request,
    next: Next,
) -> Response {
    let Some(presented) = token::bearer(request.header("authorization")).map(str::to_owned) else {
        return ApiError::unauthorized().into_response();
    };
    let Some(pg) = gateway.pg.as_ref() else {
        return ApiError::management_unavailable().into_response();
    };
    if !gateway.readiness.management_ready() {
        return ApiError::management_unavailable().into_response();
    }
    let slot = match service::authenticate(pg, &presented, gateway.clock.now()).await {
        Ok(Authentication::Valid(slot)) => slot,
        Ok(Authentication::Invalid | Authentication::NotConfigured) => {
            return ApiError::unauthorized().into_response();
        }
        Err(e) => return ApiError::from_storage(&e).into_response(),
    };
    request.extensions_mut().insert(Caller {
        slot,
        digest: token::hash(&presented),
    });
    next.run(request).await
}
