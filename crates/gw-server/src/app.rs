//! The router: `/health`, `/_gw/status`, and everything else under `/{service}/...`
//! goes to the proxy.

use std::sync::Arc;

use axum::extract::DefaultBodyLimit;
use axum::routing::{any, get};
use axum::{Json, Router};
use gw_core::constants::MAX_REQUEST_BYTES;
use serde_json::{Value, json};

use crate::constants::{HEALTH_PATH, PROXY_ROUTE, STATUS_PATH};
use crate::proxy::{self, Gateway};
use crate::status;

/// Build the application router around a loaded gateway.
pub fn build_app(gateway: Arc<Gateway>) -> Router {
    Router::new()
        .route(HEALTH_PATH, get(health))
        .route(STATUS_PATH, get(status::handle))
        .route(PROXY_ROUTE, any(proxy::handle))
        // axum's default limit is 2 MB; uploads (audio, images) can be bigger.
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES))
        .with_state(gateway)
}

/// `GET /health` -> 200 with JSON `{"status":"ok"}`.
async fn health() -> Json<Value> {
    Json(json!({"status": "ok"}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode};
    use gw_core::clock::SystemClock;
    use gw_core::store::MemoryStore;
    use tower::ServiceExt; // brings `.oneshot()` into scope

    fn app() -> Router {
        let gateway = Gateway::new(Arc::new(MemoryStore::new()), Arc::new(SystemClock)).unwrap();
        build_app(Arc::new(gateway))
    }

    async fn send(method: &str, path: &str) -> axum::response::Response {
        // `oneshot` sends one request straight into the router: no socket, no port.
        let request = Request::builder()
            .method(method)
            .uri(path)
            .body(Body::empty())
            .unwrap();
        app().oneshot(request).await.unwrap()
    }

    #[tokio::test]
    async fn health_returns_ok_json() {
        let resp = send("GET", "/health").await;
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body, json!({"status": "ok"}));
    }

    #[tokio::test]
    async fn health_only_answers_get() {
        let resp = send("POST", "/health").await;
        assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);
    }

    #[tokio::test]
    async fn unknown_service_is_a_gateway_404() {
        let resp = send("GET", "/nope/v1/models").await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert_eq!(resp.headers()["x-gw-error"], "unknown_service");
    }

    #[tokio::test]
    async fn a_bare_path_is_a_plain_404() {
        assert_eq!(send("GET", "/nope").await.status(), StatusCode::NOT_FOUND);
    }
}
