//! The management API error envelope: `{"error": {"code", "message", "details"?}}`.
//!
//! Messages are fixed texts written for clients. Storage error texts, tokens, reasons and request
//! bodies never reach a response.

use laravel::http::{IntoResponse, Json, Response, StatusCode};
use serde_json::{Value, json};

use crate::auth::service::AuthError;
use crate::settings::{SettingsError, ValidationIssue};
use crate::storage::pg::DbError;

#[derive(Debug, Clone, PartialEq)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    pub details: Option<Value>,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            details: None,
        }
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    pub fn bad_request(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code, message)
    }

    pub fn unauthorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "A valid management API bearer token is required.",
        )
    }

    pub fn not_found(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, code, message)
    }

    /// `422` listing every invalid field.
    pub fn validation(issues: Vec<ValidationIssue>) -> Self {
        Self::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_failed",
            "The request is invalid.",
        )
        .with_details(json!({ "issues": issues }))
    }

    pub fn storage_unavailable() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage_unavailable",
            "PostgreSQL is unavailable; nothing was changed or the result is unknown. Retry later.",
        )
    }

    pub fn management_unavailable() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "management_unavailable",
            "The management API is not ready: storage or schema is not available yet.",
        )
    }

    /// Log a storage failure without request data and answer `503`.
    pub fn from_storage(error: &DbError) -> Self {
        tracing::warn!(error = %error, "management storage operation failed");
        Self::storage_unavailable()
    }
}

impl From<DbError> for ApiError {
    fn from(error: DbError) -> Self {
        Self::from_storage(&error)
    }
}

impl From<SettingsError> for ApiError {
    fn from(error: SettingsError) -> Self {
        Self::validation(error.0)
    }
}

impl From<AuthError> for ApiError {
    fn from(error: AuthError) -> Self {
        match error {
            AuthError::Storage(e) => Self::from_storage(&e),
            AuthError::NotConfigured | AuthError::InvalidToken => Self::unauthorized(),
            AuthError::CurrentTokenRequired => Self::new(
                StatusCode::FORBIDDEN,
                "current_token_required",
                "Only the current token may rotate or revoke tokens; the previous token may not.",
            ),
            AuthError::InvalidGracePeriod => Self::validation(vec![ValidationIssue {
                field: "gracePeriodSeconds".into(),
                message: error.to_string(),
            }]),
            AuthError::AlreadyExists => {
                Self::new(StatusCode::CONFLICT, "token_exists", error.to_string())
            }
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut error = json!({ "code": self.code, "message": self.message });
        if let Some(details) = self.details {
            error["details"] = details;
        }
        let mut response = (self.status, Json(json!({ "error": error })))
            .into_response()
            .with_header("cache-control", "no-store");
        if self.status == StatusCode::UNAUTHORIZED {
            response = response.with_header("www-authenticate", "Bearer");
        }
        response
    }
}

/// A field-level problem, for [`ApiError::validation`].
pub fn issue(field: impl Into<String>, message: impl Into<String>) -> ValidationIssue {
    ValidationIssue {
        field: field.into(),
        message: message.into(),
    }
}
