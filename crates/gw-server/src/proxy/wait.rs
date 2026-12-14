//! The caller may say how long it is willing to wait for a free key: `x-gw-wait: 30s`.
//! Always bounded (hard rule): default 10s, at most 300s.

use std::time::Duration;

use axum::http::HeaderMap;
use gw_core::constants::{DEFAULT_MAX_WAIT_SECONDS, MAX_ALLOWED_WAIT_SECONDS};
use gw_core::error::GatewayError;

use crate::constants::HEADER_GW_WAIT;

pub fn max_wait(headers: &HeaderMap) -> Result<Duration, GatewayError> {
    let Some(value) = headers.get(HEADER_GW_WAIT) else {
        return Ok(Duration::from_secs(DEFAULT_MAX_WAIT_SECONDS));
    };
    let text = value.to_str().unwrap_or("");
    let wait = parse(text).ok_or_else(|| {
        GatewayError::BadRequest(format!(
            "{HEADER_GW_WAIT} must look like `30s`, `500ms` or `30`"
        ))
    })?;
    Ok(wait.min(Duration::from_secs(MAX_ALLOWED_WAIT_SECONDS)))
}

/// `30s`, `30` (seconds) or `500ms`.
fn parse(text: &str) -> Option<Duration> {
    let text = text.trim();
    if let Some(ms) = text.strip_suffix("ms") {
        return ms.trim().parse().ok().map(Duration::from_millis);
    }
    let seconds: f64 = text.strip_suffix('s').unwrap_or(text).trim().parse().ok()?;
    (seconds.is_finite() && seconds >= 0.0).then(|| Duration::from_secs_f64(seconds.min(1e6)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn wait(value: Option<&str>) -> Result<Duration, GatewayError> {
        let mut headers = HeaderMap::new();
        if let Some(v) = value {
            headers.insert(HEADER_GW_WAIT, HeaderValue::from_str(v).unwrap());
        }
        max_wait(&headers)
    }

    #[test]
    fn default_and_formats() {
        assert_eq!(wait(None).unwrap(), Duration::from_secs(10));
        assert_eq!(wait(Some("30s")).unwrap(), Duration::from_secs(30));
        assert_eq!(wait(Some("2.5")).unwrap(), Duration::from_millis(2500));
        assert_eq!(wait(Some("500ms")).unwrap(), Duration::from_millis(500));
        assert_eq!(wait(Some("0")).unwrap(), Duration::ZERO);
    }

    #[test]
    fn capped_and_checked() {
        assert_eq!(wait(Some("9999s")).unwrap(), Duration::from_secs(300));
        assert!(wait(Some("soon")).is_err());
        assert!(wait(Some("-5")).is_err());
    }
}
