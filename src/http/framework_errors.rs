//! Errors the framework raises before or around a handler (unknown route, wrong method, body too
//! large, malformed input, timeout, panic) rendered as the management API's error envelope, so
//! every `/api/v1` response has one shape. Registered with `with_errors` in `app.rs`.

use laravel::http::{IntoResponse, Request, Response, StatusCode};

use super::error::ApiError;
use crate::openapi::API_PREFIX;

/// Whether `path` belongs to the management API.
fn is_management_api(path: &str) -> bool {
    path.strip_prefix('/')
        .and_then(|p| p.strip_prefix(API_PREFIX))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The envelope for a framework-generated status. Messages are fixed texts: the framework's own
/// message (which may name internals) never reaches the client.
pub fn envelope(status: StatusCode) -> ApiError {
    let (code, message) = match status.as_u16() {
        400 => ("bad_request", "The request could not be understood."),
        401 => return ApiError::unauthorized(),
        403 => ("forbidden", "The request is not allowed."),
        404 => ("route_not_found", "No such management API route."),
        405 => (
            "method_not_allowed",
            "The method is not allowed for this route.",
        ),
        408 | 503 | 504 => (
            "request_timeout",
            "The request took too long and was cancelled.",
        ),
        413 => (
            "payload_too_large",
            "The request body is larger than the 2 MB limit.",
        ),
        415 => (
            "unsupported_media_type",
            "The request body must be application/json.",
        ),
        422 => ("validation_failed", "The request is invalid."),
        429 => ("too_many_requests", "Too many requests; retry later."),
        500..=599 => ("server_error", "The server failed to process the request."),
        _ => ("http_error", "The request could not be processed."),
    };
    ApiError::new(status, code, message)
}

/// `with_errors` responder: replace the body of every framework error under `/api/v1`.
pub fn respond(response: Response, _error: &laravel::Error, request: &Request) -> Response {
    if !is_management_api(request.path()) {
        return response;
    }
    let mut replaced = envelope(response.status()).into_response();
    for name in ["allow", "retry-after"] {
        if let Some(value) = response.headers().get(name) {
            replaced.headers_mut().insert(name, value.clone());
        }
    }
    replaced
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_management_prefix_is_rewritten() {
        assert!(is_management_api("/api/v1"));
        assert!(is_management_api("/api/v1/devices/block"));
        assert!(!is_management_api("/api/v10/x"));
        assert!(!is_management_api("/healthz"));
        assert!(!is_management_api("/docs/api.json"));
    }

    #[test]
    fn statuses_map_to_stable_codes() {
        assert_eq!(
            envelope(StatusCode::METHOD_NOT_ALLOWED).code,
            "method_not_allowed"
        );
        assert_eq!(
            envelope(StatusCode::PAYLOAD_TOO_LARGE).code,
            "payload_too_large"
        );
        assert_eq!(
            envelope(StatusCode::SERVICE_UNAVAILABLE).code,
            "request_timeout"
        );
        assert_eq!(
            envelope(StatusCode::INTERNAL_SERVER_ERROR).code,
            "server_error"
        );
    }
}
