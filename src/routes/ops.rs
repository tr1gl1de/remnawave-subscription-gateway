//! Operational routes on the management listener, outside `/api/v1`. Owned by G12.

use laravel::prelude::*;

pub fn routes(route: &mut Router) {
    route.get("/healthz", async || "ok");
}
