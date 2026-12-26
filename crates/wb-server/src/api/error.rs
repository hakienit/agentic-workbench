//! HTTP error body and codes (docs/specs/WB-003-tasks.md 2.9). The body is the C5 `ErrorResponse`.
//! Every message is fixed text: no value from the request is ever copied into it.

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use wb_store::StoreError;

use crate::api::dto::{ErrorBody, ErrorResponse};

/// The one error type of handlers and layers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: &'static str,
    pub field: Option<String>,
    /// Seconds for the `Retry-After` header (429 only).
    pub retry_after: Option<u64>,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message: &'static str) -> ApiError {
        ApiError {
            status,
            code,
            message,
            field: None,
            retry_after: None,
        }
    }

    /// 400. `msg` names the rule that failed and must be fixed text.
    pub fn invalid(field: Option<&str>, msg: &'static str) -> ApiError {
        ApiError {
            field: field.map(str::to_owned),
            ..ApiError::new(StatusCode::BAD_REQUEST, "input.invalid", msg)
        }
    }

    /// 422, for the two `create` routes of definitions only (`answers_422`; WB-011-tasks 2.1): the
    /// body has the declared shape but a value breaks a rule of the definition. `field` is the path
    /// of the bad field, never its value; `msg` must be fixed text.
    pub fn unprocessable(field: &str, msg: &'static str) -> ApiError {
        ApiError {
            field: Some(field.to_owned()),
            ..ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "input.unprocessable", msg)
        }
    }

    pub fn unauthenticated() -> ApiError {
        ApiError::new(
            StatusCode::UNAUTHORIZED,
            "auth.unauthenticated",
            "authentication required",
        )
    }

    /// The one body of the three failed-login cases (3A-15).
    pub fn login_failed() -> ApiError {
        ApiError::new(
            StatusCode::UNAUTHORIZED,
            "auth.unauthenticated",
            "invalid email or password",
        )
    }

    pub fn forbidden() -> ApiError {
        ApiError::new(StatusCode::FORBIDDEN, "auth.forbidden", "not allowed")
    }

    pub fn origin_mismatch() -> ApiError {
        ApiError::new(
            StatusCode::FORBIDDEN,
            "request.origin_mismatch",
            "origin not allowed",
        )
    }

    pub fn not_found() -> ApiError {
        ApiError::new(StatusCode::NOT_FOUND, "not_found", "not found")
    }

    pub fn not_found_field(field: &str) -> ApiError {
        ApiError {
            field: Some(field.to_owned()),
            ..ApiError::not_found()
        }
    }

    /// 409, `field` is `slug` or `email`.
    pub fn duplicate(field: &'static str) -> ApiError {
        ApiError {
            field: Some(field.to_owned()),
            ..ApiError::new(StatusCode::CONFLICT, "conflict.duplicate", "already exists")
        }
    }

    /// 409 for a compare-and-set that lost: the account changed (a reset, another password
    /// change) between the check and the write. Nothing was written; the caller may retry.
    pub fn conflict_changed() -> ApiError {
        ApiError::new(
            StatusCode::CONFLICT,
            "conflict.concurrent_change",
            "the account changed during the request; retry",
        )
    }

    /// Two creations of one name at the same moment (WB-011-tasks 2.2): the other one won the
    /// version number. Nothing was written; the caller may send the request again.
    pub fn creation_conflict() -> ApiError {
        ApiError::new(
            StatusCode::CONFLICT,
            "conflict.concurrent_change",
            "another version of this name was created at the same moment; retry",
        )
    }

    /// The node is not in the state the request needs (WB-008 2.8).
    pub fn node_conflict() -> ApiError {
        ApiError::new(
            StatusCode::CONFLICT,
            "conflict.concurrent_change",
            "the node is not in the state this needs",
        )
    }

    /// "Enable" of a node the system disabled (WB-008 2.8).
    pub fn reenroll_required() -> ApiError {
        ApiError::new(
            StatusCode::CONFLICT,
            "conflict.reenroll_required",
            "enroll the node again before enabling it",
        )
    }

    pub fn last_admin() -> ApiError {
        ApiError::new(
            StatusCode::CONFLICT,
            "conflict.last_admin",
            "an organization needs at least one admin",
        )
    }

    pub fn too_large() -> ApiError {
        ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "request.too_large",
            "request body too large",
        )
    }

    pub fn unsupported_media_type() -> ApiError {
        ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "request.unsupported_media_type",
            "content type must be application/json",
        )
    }

    pub fn misdirected() -> ApiError {
        ApiError::new(
            StatusCode::MISDIRECTED_REQUEST,
            "request.misdirected",
            "host not served",
        )
    }

    pub fn rate_limited(secs: u64) -> ApiError {
        ApiError {
            retry_after: Some(secs),
            ..ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate.limited",
                "too many attempts",
            )
        }
    }

    pub fn internal() -> ApiError {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal.error",
            "internal error",
        )
    }

    /// A failure with no body worth sending: `what` goes to the log (never a value), the caller
    /// gets the plain 500.
    pub fn internal_logged(what: &str) -> ApiError {
        tracing::error!(kind = "handler_error", what, "request failed");
        ApiError::internal()
    }

    /// `checks` are the failed check names, comma-separated (M1: `database`).
    pub fn not_ready(checks: &'static str) -> ApiError {
        ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "service.not_ready", checks)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = ErrorResponse {
            error: ErrorBody {
                code: self.code.to_owned(),
                message: self.message.to_owned(),
                field: self.field,
            },
        };
        // Two strings and an option: serialisation cannot fail, and the empty fallback keeps the status.
        let bytes = serde_json::to_vec(&body).unwrap_or_default();
        let mut res = (self.status, bytes).into_response();
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        if let Some(secs) = self.retry_after {
            res.headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(secs));
        }
        res
    }
}

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> ApiError {
        if let StoreError::UniqueViolation { constraint } = &e {
            if constraint.contains("slug") {
                return ApiError::duplicate("slug");
            }
            if constraint.contains("email") {
                return ApiError::duplicate("email");
            }
        }
        // `Display` carries the variant, the SQLSTATE and the constraint name, never row values (2.5).
        tracing::error!(kind = "store_error", error = %e, "store operation failed");
        ApiError::internal()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    async fn body_json(res: Response) -> serde_json::Value {
        let bytes = to_bytes(res.into_body(), 4096).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[test]
    fn every_constructor_has_the_status_code_and_message_of_2_9() {
        let rows: Vec<(ApiError, u16, &str, &str)> = vec![
            (ApiError::invalid(None, "x"), 400, "input.invalid", "x"),
            (
                ApiError::unauthenticated(),
                401,
                "auth.unauthenticated",
                "authentication required",
            ),
            (
                ApiError::login_failed(),
                401,
                "auth.unauthenticated",
                "invalid email or password",
            ),
            (ApiError::forbidden(), 403, "auth.forbidden", "not allowed"),
            (
                ApiError::origin_mismatch(),
                403,
                "request.origin_mismatch",
                "origin not allowed",
            ),
            (ApiError::not_found(), 404, "not_found", "not found"),
            (
                ApiError::not_found_field("userId"),
                404,
                "not_found",
                "not found",
            ),
            (
                ApiError::duplicate("slug"),
                409,
                "conflict.duplicate",
                "already exists",
            ),
            (
                ApiError::last_admin(),
                409,
                "conflict.last_admin",
                "an organization needs at least one admin",
            ),
            (
                ApiError::conflict_changed(),
                409,
                "conflict.concurrent_change",
                "the account changed during the request; retry",
            ),
            (
                ApiError::creation_conflict(),
                409,
                "conflict.concurrent_change",
                "another version of this name was created at the same moment; retry",
            ),
            (
                ApiError::unprocessable("spec.tasks", "x"),
                422,
                "input.unprocessable",
                "x",
            ),
            (
                ApiError::too_large(),
                413,
                "request.too_large",
                "request body too large",
            ),
            (
                ApiError::unsupported_media_type(),
                415,
                "request.unsupported_media_type",
                "content type must be application/json",
            ),
            (
                ApiError::misdirected(),
                421,
                "request.misdirected",
                "host not served",
            ),
            (
                ApiError::rate_limited(7),
                429,
                "rate.limited",
                "too many attempts",
            ),
            (
                ApiError::internal(),
                500,
                "internal.error",
                "internal error",
            ),
            (
                ApiError::not_ready("database"),
                503,
                "service.not_ready",
                "database",
            ),
        ];
        for (e, status, code, message) in rows {
            assert_eq!(e.status.as_u16(), status, "{code}");
            assert_eq!(e.code, code);
            assert_eq!(e.message, message);
        }
    }

    #[tokio::test]
    async fn body_is_the_c5_error_response_and_field_only_when_set() {
        let res = ApiError::invalid(Some("slug"), "slug is not valid").into_response();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        assert_eq!(res.headers()[header::CONTENT_TYPE], "application/json");
        assert_eq!(
            body_json(res).await,
            serde_json::json!({"error": {"code": "input.invalid", "message": "slug is not valid", "field": "slug"}})
        );
        let res = ApiError::forbidden().into_response();
        assert_eq!(
            body_json(res).await,
            serde_json::json!({"error": {"code": "auth.forbidden", "message": "not allowed"}})
        );
    }

    #[tokio::test]
    async fn retry_after_header_only_on_rate_limited() {
        let res = ApiError::rate_limited(42).into_response();
        assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(res.headers()[header::RETRY_AFTER], "42");
        assert!(
            ApiError::internal()
                .into_response()
                .headers()
                .get(header::RETRY_AFTER)
                .is_none()
        );
    }

    #[test]
    fn unique_violation_on_slug_or_email_is_a_duplicate_with_that_field() {
        let uv = |c: &str| StoreError::UniqueViolation {
            constraint: c.to_owned(),
        };
        assert_eq!(
            ApiError::from(uv("organization_slug_key")),
            ApiError::duplicate("slug")
        );
        assert_eq!(
            ApiError::from(uv("workspace_organization_id_slug_key")),
            ApiError::duplicate("slug")
        );
        assert_eq!(
            ApiError::from(uv("app_user_email_key")),
            ApiError::duplicate("email")
        );
    }

    #[test]
    fn other_store_errors_are_internal() {
        assert_eq!(
            ApiError::from(StoreError::UniqueViolation {
                constraint: "membership_scope_key".into()
            }),
            ApiError::internal()
        );
        assert_eq!(
            ApiError::from(StoreError::Other("boom".into())),
            ApiError::internal()
        );
        assert_eq!(
            ApiError::from(StoreError::Unavailable("down".into())),
            ApiError::internal()
        );
    }
}
