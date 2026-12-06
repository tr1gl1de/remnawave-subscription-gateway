//! Errors raised by the framework (wrong method, unknown route, body too large, ...) use the
//! management API's error envelope, and only under `/api/v1`.

mod management_support;

use laravel::testing::prelude::*;
use management_support::*;

fn app() -> Application {
    application()
}

fn assert_envelope(response: &laravel::testing::TestResponse, status: u16, code: &str) {
    assert_eq!(
        response.status().as_u16(),
        status,
        "{code}: {}",
        response.text()
    );
    let body = response.json();
    assert_eq!(body["error"]["code"], code, "{}", response.text());
    assert!(body["error"]["message"].is_string(), "{}", response.text());
    assert_eq!(
        body.as_object().map(|o| o.len()),
        Some(1),
        "only the error member: {}",
        response.text()
    );
    response.assert_header("cache-control", "no-store");
}

#[laravel::test(app = app)]
async fn unknown_routes_and_methods_use_the_envelope(app: Application) {
    app.swap(gateway(None, true));

    assert_envelope(&app.get("/api/v1/nope").await, 404, "route_not_found");
    assert_envelope(
        &app.get("/api/v1/nope/deeper").await,
        404,
        "route_not_found",
    );

    // The route exists for POST only: the framework answers 405 with `Allow`.
    let r = app.get("/api/v1/devices/block").await;
    assert_envelope(&r, 405, "method_not_allowed");
    assert!(
        r.headers().contains_key("allow"),
        "405 keeps its Allow header"
    );
}

#[laravel::test(app = app)]
async fn oversized_bodies_use_the_envelope(app: Application) {
    app.swap(gateway(None, true));
    let big = "x".repeat(3 * 1024 * 1024);
    let r = app
        .post("/api/v1/devices/block")
        .token("rsgw_anything-at-least-32-characters-long")
        .header("content-type", "application/json")
        .body(big)
        .await;
    // The framework's body limit answers before authentication, so no database is needed.
    assert_envelope(&r, 413, "payload_too_large");
}

#[laravel::test(app = app)]
async fn other_paths_keep_the_framework_error_pages(app: Application) {
    app.swap(gateway(None, true));
    let r = app.get("/definitely-not-here").await;
    assert_eq!(r.status().as_u16(), 404);
    assert!(
        !r.text().contains("\"error\""),
        "outside /api/v1 the framework's own error body stays: {}",
        r.text()
    );
}
