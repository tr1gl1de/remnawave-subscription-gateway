//! Management API routes (`/api/v1`). Every route requires the management bearer token.

use laravel::prelude::*;

use crate::http::handlers::{access, devices, health, not_found, settings, token};
use crate::http::middleware::authenticate_management;

pub fn routes(route: &mut Router) {
    route.middleware(authenticate_management).group(|route| {
        route.get("/health", health::show);

        route.post("/devices/block", devices::block);
        route.post("/devices/unblock", devices::unblock);
        route.post("/devices/check", devices::check);
        route.get("/devices/blocked", devices::list);
        route.post("/devices/block/bulk", devices::block_bulk);
        route.post("/devices/unblock/bulk", devices::unblock_bulk);
        route.patch("/devices/blocked-response", devices::patch_override);
        route.delete("/devices/blocked-response", devices::delete_override);

        route.put("/subscriptions/access-policy", access::put_policy);
        route.get("/subscriptions/access-policy", access::show_policy);
        route.delete("/subscriptions/access-policy", access::delete_policy);
        route.get("/subscriptions/access-attempts", access::list_attempts);
        route.delete("/subscriptions/access-attempts", access::delete_attempts);

        route.get("/settings/blocked-response", settings::show);
        route.patch("/settings/blocked-response", settings::update);
        route.post("/settings/blocked-response/preview", settings::preview);

        route.get("/auth/token", token::show);
        route.post("/auth/token/rotate", token::rotate);
        route.post("/auth/token/revoke-previous", token::revoke_previous);
    });
    route.fallback(not_found);
}
