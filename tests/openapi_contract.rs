//! The exported OpenAPI document matches the registered `/api/v1` routes and promises what the
//! API does: bearer security, success and error-envelope responses, unique operation IDs.
//!
//! The document comes from the real `gateway openapi:export` command, run with an empty
//! environment: it must work without PostgreSQL, Valkey, the upstream or any secret.

use std::collections::BTreeSet;
use std::process::Command;

use laravel::config::Env;
use laravel::testing::prelude::*;
use serde_json::Value;

const PREFIX: &str = "/api/v1";

fn export() -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_gateway"))
        .args(["openapi:export", "--stdout"])
        .env_clear()
        .output()
        .expect("run gateway");
    assert!(
        output.status.success(),
        "openapi:export failed offline: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("the export is JSON")
}

fn app_with(env: &[(&str, &str)]) -> laravel::Application {
    app::configure()
        .replace_env(Env::from_iter(env.iter().copied()))
        .create()
}

/// `(method, path)` of every API route the application registers, `HEAD` and the catch-all aside.
fn registered() -> BTreeSet<(String, String)> {
    app_with(&[])
        .routes()
        .iter()
        .filter(|r| r.uri.starts_with("/api/v1/") && !r.uri.contains('{'))
        .map(|r| (r.methods[0].to_ascii_lowercase(), r.uri.clone()))
        .collect()
}

fn documented(doc: &Value) -> BTreeSet<(String, String)> {
    let mut out = BTreeSet::new();
    for (path, ops) in doc["paths"].as_object().expect("paths") {
        for method in ops.as_object().expect("operations").keys() {
            out.insert((method.clone(), format!("{PREFIX}{path}")));
        }
    }
    out
}

fn operations(doc: &Value) -> Vec<(String, &Value)> {
    doc["paths"]
        .as_object()
        .unwrap()
        .iter()
        .flat_map(|(path, ops)| {
            ops.as_object()
                .unwrap()
                .iter()
                .map(move |(method, op)| (format!("{method} {path}"), op))
        })
        .collect()
}

#[test]
fn the_document_has_exactly_the_registered_api_routes() {
    let doc = export();
    assert_eq!(
        documented(&doc),
        registered(),
        "operations and routes under {PREFIX} differ"
    );
    assert_eq!(registered().len(), 15);
}

#[test]
fn nothing_outside_the_api_is_documented() {
    let doc = export();
    for path in doc["paths"].as_object().unwrap().keys() {
        assert!(path.starts_with('/'));
        for private in [
            "/healthz",
            "/readyz",
            "/metrics",
            "/docs",
            "/_workflow",
            "{fallback}",
        ] {
            assert!(
                !path.starts_with(private) && !path.contains(private),
                "{path}"
            );
        }
    }
}

#[test]
fn every_operation_is_secured_and_has_success_and_envelope_responses() {
    let doc = export();
    assert_eq!(doc["security"], serde_json::json!([{ "bearerAuth": [] }]));
    let scheme = &doc["components"]["securitySchemes"]["bearerAuth"];
    assert_eq!(scheme["type"], "http");
    assert_eq!(scheme["scheme"], "bearer");

    for (name, op) in operations(&doc) {
        // Inherits the document's bearer requirement; an explicit empty list would mean public.
        assert!(
            op.get("security")
                .is_none_or(|s| s != &serde_json::json!([])),
            "{name} is marked public"
        );
        let responses = op["responses"].as_object().expect("responses");
        assert!(
            responses.keys().any(|s| s.starts_with('2')),
            "{name} has no 2xx response"
        );
        for status in ["401", "503"] {
            assert!(responses.contains_key(status), "{name} lacks {status}");
        }
        for (status, response) in responses {
            let schema = &response["content"]["application/json"]["schema"];
            assert!(schema.is_object(), "{name} {status} has no JSON schema");
            if !status.starts_with('2') {
                assert_eq!(
                    schema["$ref"], "#/components/schemas/ErrorEnvelope",
                    "{name} {status} is not the error envelope"
                );
            }
            assert_eq!(
                response["headers"]["Cache-Control"]["schema"]["const"], "no-store",
                "{name} {status} must document no-store"
            );
        }
        assert_eq!(
            responses["401"]["headers"]["WWW-Authenticate"]["schema"]["const"], "Bearer",
            "{name}"
        );
    }
}

#[test]
fn error_envelope_has_code_message_and_optional_details() {
    let doc = export();
    let schemas = &doc["components"]["schemas"];
    let envelope = &schemas["ErrorEnvelope"];
    assert_eq!(envelope["required"], serde_json::json!(["error"]));
    let body = &schemas["ErrorBody"];
    assert_eq!(body["required"], serde_json::json!(["code", "message"]));
    assert!(body["properties"]["details"].is_object());
}

#[test]
fn operation_ids_are_unique_stable_and_described() {
    let doc = export();
    let mut ids = BTreeSet::new();
    for (name, op) in operations(&doc) {
        let id = op["operationId"].as_str().unwrap_or_default();
        assert!(!id.is_empty(), "{name} has no operationId");
        assert!(
            id.chars().all(|c| c.is_ascii_alphanumeric()),
            "{name}: {id} is not a plain identifier"
        );
        assert!(ids.insert(id.to_owned()), "duplicate operationId {id}");
        assert!(
            op["summary"].as_str().is_some_and(|s| !s.is_empty()),
            "{name}"
        );
        assert!(
            op["description"].as_str().is_some_and(|s| !s.is_empty()),
            "{name}"
        );
        assert_eq!(op["tags"].as_array().map(Vec::len), Some(1), "{name}");
    }
    assert_eq!(ids.len(), 15);
}

#[test]
fn pagination_retries_and_concurrency_are_documented() {
    let doc = export();
    let info = doc["info"]["description"].as_str().unwrap();
    for needle in [
        "nextCursor",
        "token:reset",
        "Never blindly retry",
        "If-Match",
        "no-store",
    ] {
        assert!(info.contains(needle), "info lacks {needle}");
    }
    let list = &doc["paths"]["/devices/blocked"]["get"];
    let params = list["parameters"].as_array().unwrap();
    let limit = params.iter().find(|p| p["name"] == "limit").unwrap();
    assert_eq!(limit["schema"]["maximum"], 100);
    assert_eq!(limit["schema"]["minimum"], 1);
    assert!(params.iter().any(|p| p["name"] == "cursor"));

    let patch = &doc["paths"]["/settings/blocked-response"]["patch"];
    assert!(
        patch["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "If-Match" && p["in"] == "header")
    );
    assert!(patch["responses"]["409"].is_object());
    assert!(
        doc["paths"]["/settings/blocked-response"]["get"]["responses"]["200"]["headers"]["ETag"]
            .is_object()
    );

    let rotate = &doc["paths"]["/auth/token/rotate"]["post"];
    assert!(
        rotate["description"]
            .as_str()
            .unwrap()
            .contains("token:reset")
    );
    assert!(rotate["responses"]["403"].is_object());
}

#[test]
fn version_comes_from_cargo_and_the_server_is_a_placeholder() {
    let doc = export();
    assert_eq!(doc["info"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(doc["openapi"], "3.1.2");
    let url = doc["servers"][0]["url"].as_str().unwrap();
    assert!(
        url.contains("example.com") && url.ends_with("/api/v1"),
        "{url}"
    );
}

#[test]
fn the_export_is_deterministic() {
    assert_eq!(export(), export());
}

#[test]
fn docs_ui_is_off_by_default_and_never_in_production() {
    let docs = |env: &[(&str, &str)]| {
        app_with(env)
            .routes()
            .iter()
            .any(|r| r.uri.starts_with("/docs/"))
    };
    assert!(!docs(&[]), "docs routes must be opt-in");
    assert!(!docs(&[("OPENAPI_UI_ENABLED", "false")]));
    assert!(docs(&[
        ("OPENAPI_UI_ENABLED", "true"),
        ("APP_ENV", "local")
    ]));
    assert!(
        !docs(&[("OPENAPI_UI_ENABLED", "true"), ("APP_ENV", "production")]),
        "never in production"
    );
    // Enabled docs stay outside /api/v1.
    let app = app_with(&[("OPENAPI_UI_ENABLED", "true"), ("APP_ENV", "local")]);
    assert!(
        app.routes()
            .iter()
            .filter(|r| r.uri.starts_with("/docs/"))
            .all(|r| !r.uri.starts_with("/api/v1"))
    );
}

fn docs_app() -> laravel::Application {
    app_with(&[("OPENAPI_UI_ENABLED", "true"), ("APP_ENV", "local")])
}

#[laravel::test(app = docs_app)]
async fn enabled_docs_are_served_on_the_management_listener(app: laravel::Application) {
    laravel_openapi::remember_routes(&app);
    let json = app.get("/docs/api.json").await;
    json.assert_ok();
    let doc = json.json();
    assert_eq!(doc["info"]["version"], env!("CARGO_PKG_VERSION"));
    assert!(doc["paths"]["/devices/block"]["post"].is_object());
    app.get("/docs/api").await.assert_ok();
    // The API itself is untouched by the docs routes.
    let r = app.get("/api/v1/health").await;
    assert_eq!(r.status().as_u16(), 401);
}
