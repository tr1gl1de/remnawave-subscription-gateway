//! Management API routes (`/api/v1`). Owned by the management API task (G07–G09).

use laravel::prelude::*;

pub fn routes(route: &mut Router) {
    route.get("/health", async || "ok");
}
