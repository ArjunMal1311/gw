//! Errors the *gateway itself* produces.
//!
//! Upstream (vendor) errors are NOT represented here: those are passed through to the
//! caller untouched. This type is only for "the gateway could not do its job".
//!
//! The core crate has no HTTP dependency, so statuses are plain `u16`; the server crate
//! turns a `GatewayError` into a real HTTP response (see `gw-server/src/api_error.rs`).
//!
//! No message may contain a key or a full upstream URL (a URL can carry a key).

use serde_json::{Value, json};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum GatewayError {
    /// Every key for the service is resting or has used up its limit.
    #[error(
        "no key available for service `{service}`; next free in {retry_after_seconds}s{}",
        last_failure_note(last_failure)
    )]
    NoKeyAvailable {
        service: String,
        retry_after_seconds: u64,
        /// Why the last key tried failed, if one was tried in this request.
        last_failure: Option<String>,
    },

    /// The caller asked for a service that isn't configured.
    #[error("unknown service `{0}` (see `gw service list`)")]
    UnknownService(String),

    /// The service exists but has no keys.
    #[error("service `{0}` has no keys (add one with `gw keys add {0}`)")]
    NoKeysConfigured(String),

    /// The request itself is unusable (for example a bad `x-gw-wait`).
    #[error("bad request: {0}")]
    BadRequest(String),

    /// The vendor did not answer in time.
    #[error("`{service}` did not answer within {seconds}s")]
    UpstreamTimeout { service: String, seconds: u64 },

    /// The vendor could not be reached (or the connection broke).
    #[error("could not reach `{service}`")]
    UpstreamUnreachable { service: String },

    /// Redis (or whichever store) is not answering.
    #[error("the gateway's store is not available")]
    StoreUnavailable,

    /// A bug or an unexpected failure inside the gateway.
    #[error("internal error: {0}")]
    Internal(String),
}

fn last_failure_note(reason: &Option<String>) -> String {
    reason
        .as_deref()
        .map(|r| format!(" (last failure: {r})"))
        .unwrap_or_default()
}

impl GatewayError {
    /// Stable machine-readable code. Also sent to callers as the `x-gw-error` header.
    pub fn code(&self) -> &'static str {
        match self {
            GatewayError::NoKeyAvailable { .. } => "no_key_available",
            GatewayError::UnknownService(_) => "unknown_service",
            GatewayError::NoKeysConfigured(_) => "no_keys_configured",
            GatewayError::BadRequest(_) => "bad_request",
            GatewayError::UpstreamTimeout { .. } => "upstream_timeout",
            GatewayError::UpstreamUnreachable { .. } => "upstream_unreachable",
            GatewayError::StoreUnavailable => "store_unavailable",
            GatewayError::Internal(_) => "internal_error",
        }
    }

    pub fn status_code(&self) -> u16 {
        match self {
            GatewayError::NoKeyAvailable { .. } => 429,
            GatewayError::UnknownService(_) => 404,
            GatewayError::NoKeysConfigured(_) | GatewayError::StoreUnavailable => 503,
            GatewayError::BadRequest(_) => 400,
            GatewayError::UpstreamTimeout { .. } => 504,
            GatewayError::UpstreamUnreachable { .. } => 502,
            GatewayError::Internal(_) => 500,
        }
    }

    /// Only a 429 carries this. Hard rule: every 429 the
    /// gateway produces MUST tell the caller when to retry.
    pub fn retry_after_seconds(&self) -> Option<u64> {
        match self {
            GatewayError::NoKeyAvailable {
                retry_after_seconds,
                ..
            } => Some(*retry_after_seconds),
            _ => None,
        }
    }

    /// JSON body: {"error": <code>, "message": <text>} plus "retry_after_seconds" for a 429.
    pub fn body(&self) -> Value {
        let mut body = json!({
            "error": self.code(),
            "message": self.to_string(),
        });
        if let Some(seconds) = self.retry_after_seconds() {
            body["retry_after_seconds"] = json!(seconds);
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_key() -> GatewayError {
        GatewayError::NoKeyAvailable {
            service: "elevenlabs".into(),
            retry_after_seconds: 42,
            last_failure: None,
        }
    }

    fn all() -> Vec<GatewayError> {
        vec![
            no_key(),
            GatewayError::UnknownService("x".into()),
            GatewayError::NoKeysConfigured("x".into()),
            GatewayError::BadRequest("x".into()),
            GatewayError::UpstreamTimeout {
                service: "x".into(),
                seconds: 1,
            },
            GatewayError::UpstreamUnreachable {
                service: "x".into(),
            },
            GatewayError::StoreUnavailable,
            GatewayError::Internal("x".into()),
        ]
    }

    #[test]
    fn no_key_available_is_a_429_with_retry_after() {
        let e = no_key();
        assert_eq!(e.code(), "no_key_available");
        assert_eq!(e.status_code(), 429);
        assert_eq!(e.retry_after_seconds(), Some(42));
    }

    #[test]
    fn no_key_available_body_carries_retry_after_seconds() {
        let body = no_key().body();
        assert_eq!(body["error"], "no_key_available");
        assert_eq!(body["retry_after_seconds"], 42);
        let msg = body["message"].as_str().unwrap();
        assert!(msg.contains("elevenlabs"), "{msg}");
    }

    #[test]
    fn the_last_failure_is_named_when_known() {
        let e = GatewayError::NoKeyAvailable {
            service: "gemini".into(),
            retry_after_seconds: 3600,
            last_failure: Some("auth_dead".into()),
        };
        assert!(e.to_string().ends_with("(last failure: auth_dead)"), "{e}");
        assert!(!no_key().to_string().contains("last failure"));
    }

    #[test]
    fn statuses_and_codes() {
        let pairs: Vec<(u16, &str)> = all().iter().map(|e| (e.status_code(), e.code())).collect();
        assert_eq!(
            pairs,
            [
                (429, "no_key_available"),
                (404, "unknown_service"),
                (503, "no_keys_configured"),
                (400, "bad_request"),
                (504, "upstream_timeout"),
                (502, "upstream_unreachable"),
                (503, "store_unavailable"),
                (500, "internal_error"),
            ]
        );
    }

    #[test]
    fn every_429_has_retry_after_and_nothing_else_does() {
        for e in all() {
            assert_eq!(
                e.status_code() == 429,
                e.retry_after_seconds().is_some(),
                "{e:?}"
            );
        }
    }
}
