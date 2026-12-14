//! Turns a `GatewayError` into an HTTP response.
//!
//! Why a wrapper type? Rust's "orphan rule" forbids implementing a foreign trait
//! (`IntoResponse`, from axum) for a foreign type (`GatewayError`, from gw-core) in this
//! crate. Wrapping it in our own `ApiError` makes the type ours, so the impl is allowed.
//! It also keeps gw-core free of any HTTP framework dependency.

use axum::Json;
use axum::http::header::RETRY_AFTER;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use gw_core::error::GatewayError;

use crate::constants::HEADER_GW_ERROR;

pub struct ApiError(pub GatewayError);

impl From<GatewayError> for ApiError {
    fn from(e: GatewayError) -> Self {
        ApiError(e)
    }
}

impl IntoResponse for ApiError {
    /// A JSON body, the matching status, `x-gw-error` (this came from the gateway, not
    /// the vendor) and, when there is a time to wait, `retry-after`.
    fn into_response(self) -> Response {
        let status =
            StatusCode::from_u16(self.0.status_code()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);

        let mut headers = HeaderMap::new();
        headers.insert(HEADER_GW_ERROR, HeaderValue::from_static(self.0.code()));
        if let Some(seconds) = self.0.retry_after_seconds() {
            headers.insert(RETRY_AFTER, HeaderValue::from(seconds));
        }

        (status, headers, Json(self.0.body())).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use axum::http::StatusCode;

    async fn body_json(resp: Response) -> serde_json::Value {
        let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn no_key() -> ApiError {
        GatewayError::NoKeyAvailable {
            service: "elevenlabs".into(),
            retry_after_seconds: 42,
            last_failure: None,
        }
        .into()
    }

    #[tokio::test]
    async fn no_key_available_gives_429_with_retry_after_header_and_body() {
        let resp = no_key().into_response();
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(resp.headers()["retry-after"], "42");
        assert_eq!(resp.headers()["x-gw-error"], "no_key_available");
        assert_eq!(resp.headers()["content-type"], "application/json");
        let body = body_json(resp).await;
        assert_eq!(body["error"], "no_key_available");
        assert_eq!(body["retry_after_seconds"], 42);
    }

    #[tokio::test]
    async fn unknown_service_gives_404_and_no_retry_after() {
        let resp = ApiError(GatewayError::UnknownService("nope".into())).into_response();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert!(resp.headers().get("retry-after").is_none());
        assert_eq!(resp.headers()["x-gw-error"], "unknown_service");
    }

    #[tokio::test]
    async fn internal_error_gives_500() {
        let resp = ApiError(GatewayError::Internal("boom".into())).into_response();
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body_json(resp).await["error"], "internal_error");
    }
}
