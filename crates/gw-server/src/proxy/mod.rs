//! The proxy: `http://localhost:8080/{service}/{vendor path}` becomes a call to the
//! vendor with a real key, and the vendor's answer comes back untouched.
//!
//! - `gateway.rs` everything loaded at start-up (services, keys, store, HTTP client)
//! - `wait.rs`    reading the caller's `x-gw-wait`
//! - `forward.rs` building and sending the vendor request (key swapped in here)
//! - `respond.rs` turning the vendor's answer into ours
//!
//! One request, step by step (`run` below):
//! 1. Find the service and the model the request is for.
//! 2. Ask the store for a free key. None free? Wait, but never past the deadline.
//!    A request carrying `x-gw-key-id` skips this and uses that key (key affinity).
//! 3. Send the request with that key.
//! 4. Success: pass the answer back. Failure: classify it, rest the key, and try the
//!    next key if the request provably did not run (or the service is `idempotent`).

mod forward;
mod gateway;
mod respond;
mod wait;

use std::sync::Arc;
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, Uri, header::RETRY_AFTER};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use gw_core::call_log::{CallOutcome, CallRecord};
use gw_core::constants::{MAX_ATTEMPTS, MAX_ERROR_BODY_BYTES, NO_RESOURCE};
use gw_core::error::GatewayError;
use gw_core::policy::{Failure, Outcome, cooldown_seconds, day_id, next_reset, random_jitter};
use gw_core::service::{FailureReason, Scope};
use gw_core::store::{Pick, PickRequest, StoreError};

pub use gateway::{Gateway, LiveService};

use crate::api_error::ApiError;
use crate::constants::HEADER_GW_KEY_ID;
use forward::Outgoing;
use respond::Info;

/// The axum handler for every proxied request.
pub async fn handle(
    State(gateway): State<Arc<Gateway>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match run(&gateway, &method, &uri, &headers, body).await {
        Ok(response) => response,
        Err(error) => ApiError(error).into_response(),
    }
}

async fn run(
    gateway: &Gateway,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: Bytes,
) -> Result<Response, GatewayError> {
    // 1. Which service, which model.
    let (name, vendor_path) = split_path(uri.path())?;
    let service = gateway
        .service(name)
        .ok_or_else(|| GatewayError::UnknownService(name.to_string()))?;
    if service.key_ids.is_empty() {
        return Err(GatewayError::NoKeysConfigured(service.name.clone()));
    }
    let deadline = Instant::now() + wait::max_wait(headers)?;
    let pinned = pinned_key(headers, &service.key_ids)?;
    let resource = service.rules.resource.find(vendor_path, &body);
    let limit = service.config.limits.for_resource(resource.as_deref());
    let trace = Trace {
        service: &service.name,
        method: method.as_str(),
        path: vendor_path,
        resource: resource.as_deref(),
    };

    let mut attempts: u32 = 0;
    let mut last_failure: Option<FailureReason> = None;
    loop {
        // 2. A free key, or a bounded wait for one; or the key the caller pinned.
        let now = gateway.clock.now();
        let day = day_id(&service.config.daily_reset, now);
        let pick = if let Some(pin) = &pinned {
            Pick::Key(pin.clone())
        } else {
            gateway
                .store
                .pick(&PickRequest {
                    service: &service.name,
                    resource: resource.as_deref(),
                    keys: &service.key_ids,
                    limit,
                    now,
                    day: &day,
                    next_reset: next_reset(&service.config.daily_reset, now),
                })
                .await
                .map_err(store_down)?
        };
        let key_id = match pick {
            Pick::Key(key_id) => key_id,
            Pick::Wait(wait) => {
                if wait <= deadline.saturating_duration_since(Instant::now()) {
                    tokio::time::sleep(wait).await;
                    continue;
                }
                let mut record = trace.record(now, attempts, CallOutcome::NoKey, None);
                record.reason = last_failure;
                gateway.record(record);
                return Err(GatewayError::NoKeyAvailable {
                    service: service.name.clone(),
                    retry_after_seconds: wait.as_secs_f64().ceil().max(1.0) as u64,
                    last_failure: last_failure.map(|r| r.as_str().to_string()),
                });
            }
        };
        let credential = service
            .credential(&key_id)
            .ok_or_else(|| GatewayError::Internal("store chose an unknown key".into()))?;
        attempts += 1;
        let info = Info {
            key_suffix: credential.suffix(),
            key_id: key_id.as_str(),
            attempts,
            resource: resource.as_deref(),
        };

        // 3. Send it.
        let outgoing = Outgoing {
            method,
            path: vendor_path,
            query: uri.query(),
            headers,
            body: body.clone(), // cheap: `Bytes` is shared, not copied
        };
        let key = Some((info.key_suffix, key_id.as_str()));
        let sent_at = Instant::now();
        let sent = forward::send(&gateway.http, &service, credential, outgoing).await;
        let latency_ms = u64::try_from(sent_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        let mut record = trace.record(now, attempts, CallOutcome::Ok, key);
        record.latency_ms = latency_ms;
        let mut response = match sent {
            Ok(response) => response,
            Err(error) if error.is_timeout() => {
                tracing::warn!(service = %service.name, key = %info.key_suffix, "vendor timed out");
                record.outcome = CallOutcome::Timeout;
                gateway.record(record);
                if pinned.is_none() && service.config.idempotent && attempts < MAX_ATTEMPTS {
                    continue;
                }
                return Err(GatewayError::UpstreamTimeout {
                    service: service.name.clone(),
                    seconds: service.config.timeout_seconds,
                });
            }
            Err(error) => {
                record.outcome = CallOutcome::Unreachable;
                gateway.record(record);
                return Err(unreachable(&service.name, error));
            }
        };

        // 4a. Success.
        let status = response.status().as_u16();
        record.status = Some(status);
        if status < 400 {
            if let Err(e) = gateway
                .store
                .note_success(&service.name, &key_id, resource.as_deref())
                .await
            {
                tracing::warn!(error = %e, "could not record a success");
            }
            let (answer, usage) = respond::success(response, &service, &info)
                .await
                .map_err(|e| unreachable(&service.name, e))?;
            record.usage = usage;
            gateway.record(record);
            return Ok(answer);
        }

        // 4b. Failure: what does it mean?
        let (chunks, complete) = respond::read_up_to(&mut response, MAX_ERROR_BODY_BYTES)
            .await
            .map_err(|e| unreachable(&service.name, e))?;
        let text = String::from_utf8_lossy(&chunks.concat()).into_owned();
        let retry_after = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|v| v.to_str().ok());
        let failure = match service
            .rules
            .classifier
            .classify(status, &text, retry_after)
        {
            Outcome::Failure(failure) => failure,
            Outcome::Success => {
                return Err(GatewayError::Internal(format!(
                    "{status} classified as success"
                )));
            }
        };
        let rested = rest_key(gateway, &service, &key_id, resource.as_deref(), &failure).await?;
        last_failure = Some(failure.reason);
        record.outcome = CallOutcome::VendorError;
        record.reason = Some(failure.reason);
        record.rested_seconds = rested;
        gateway.record(record);
        tracing::info!(
            service = %service.name, key = %info.key_suffix, status,
            reason = failure.reason.as_str(), attempt = attempts, "vendor refused"
        );

        if pinned.is_none()
            && should_retry(status, &failure, service.config.idempotent)
            && attempts < MAX_ATTEMPTS
        {
            continue;
        }
        return Ok(respond::passthrough(
            response,
            chunks,
            complete,
            &info,
            failure.reason,
        ));
    }
}

/// The key named by `x-gw-key-id`, if the caller sent one. It must be one of this
/// service's keys: an id is only learned from an earlier answer, never guessed.
fn pinned_key(headers: &HeaderMap, key_ids: &[String]) -> Result<Option<String>, GatewayError> {
    let Some(value) = headers.get(HEADER_GW_KEY_ID) else {
        return Ok(None);
    };
    let id = value.to_str().unwrap_or("").trim();
    match key_ids.iter().find(|k| k.as_str() == id) {
        Some(found) => Ok(Some(found.clone())),
        None => Err(GatewayError::BadRequest(format!(
            "{HEADER_GW_KEY_ID} names no key of this service"
        ))),
    }
}

/// `/gemini/v1beta/models/x` -> ("gemini", "/v1beta/models/x"). Refuses `..` so a
/// request can't climb out of the service's base path.
fn split_path(path: &str) -> Result<(&str, &str), GatewayError> {
    let trimmed = path.strip_prefix('/').unwrap_or(path);
    let Some(slash) = trimmed.find('/') else {
        return Err(GatewayError::BadRequest(
            "expected /{service}/{path}".into(),
        ));
    };
    let (name, rest) = trimmed.split_at(slash);
    let climbs = rest
        .split('/')
        .any(|segment| segment == ".." || segment.eq_ignore_ascii_case("%2e%2e"));
    if climbs {
        return Err(GatewayError::BadRequest(
            "`..` is not allowed in the path".into(),
        ));
    }
    Ok((name, rest))
}

/// What every log record of one request shares.
struct Trace<'a> {
    service: &'a str,
    method: &'a str,
    path: &'a str,
    resource: Option<&'a str>,
}

impl Trace<'_> {
    /// A record for one attempt; `key` is (last 4 characters, id).
    fn record(
        &self,
        time: DateTime<Utc>,
        attempt: u32,
        outcome: CallOutcome,
        key: Option<(&str, &str)>,
    ) -> CallRecord {
        CallRecord {
            time,
            service: self.service.to_string(),
            method: self.method.to_string(),
            path: self.path.to_string(),
            resource: self.resource.map(String::from),
            key: key.map(|(suffix, _)| suffix.to_string()),
            key_id: key.map(|(_, id)| id.to_string()),
            attempt,
            status: None,
            outcome,
            reason: None,
            rested_seconds: None,
            latency_ms: 0,
            usage: Default::default(),
        }
    }
}

/// Rest the key for as long as the rules say, and say for how long. `unknown`
/// failures rest nothing.
async fn rest_key(
    gateway: &Gateway,
    service: &LiveService,
    key_id: &str,
    resource: Option<&str>,
    failure: &Failure,
) -> Result<Option<u64>, GatewayError> {
    if failure.reason == FailureReason::Unknown {
        return Ok(None);
    }
    let now = gateway.clock.now();
    let streak = gateway
        .store
        .note_failure(&service.name, key_id, resource, now)
        .await
        .map_err(store_down)?;
    let seconds = cooldown_seconds(failure, streak, random_jitter());
    let target = match failure.scope {
        Scope::Key => None,
        Scope::KeyResource => Some(resource.unwrap_or(NO_RESOURCE)),
    };
    gateway
        .store
        .set_cooldown(&service.name, key_id, target, failure.reason, seconds, now)
        .await
        .map_err(store_down)?;
    Ok(Some(seconds))
}

/// Retry only when the vendor provably did not run the request (it refused the key,
/// the quota or the model), or when repeating it is harmless (`idempotent`).
/// `unknown` is never retried: it is probably the request itself that is wrong.
fn should_retry(status: u16, failure: &Failure, idempotent: bool) -> bool {
    if failure.reason == FailureReason::Unknown {
        return false;
    }
    let did_not_run =
        matches!(status, 401 | 402 | 403 | 404 | 429) || failure.reason == FailureReason::AuthDead;
    did_not_run || idempotent
}

fn store_down(error: StoreError) -> GatewayError {
    tracing::error!(error = %error, "store error");
    GatewayError::StoreUnavailable
}

/// `without_url`: the URL can contain a key (query auth), so it never reaches a log.
fn unreachable(service: &str, error: reqwest::Error) -> GatewayError {
    tracing::warn!(service, error = %error.without_url(), "vendor unreachable");
    GatewayError::UpstreamUnreachable {
        service: service.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(reason: FailureReason) -> Failure {
        Failure {
            reason,
            scope: Scope::Key,
            fixed_cooldown: None,
            vendor_retry_after: None,
            rule: Some(0),
        }
    }

    #[test]
    fn paths_split_into_service_and_vendor_path() {
        assert_eq!(
            split_path("/gemini/v1beta/models/x:generateContent").unwrap(),
            ("gemini", "/v1beta/models/x:generateContent")
        );
        assert_eq!(split_path("/openai/").unwrap(), ("openai", "/"));
        assert!(split_path("/gemini").is_err());
        assert!(split_path("/openai/v1/../../admin").is_err());
        assert!(split_path("/openai/v1/%2E%2E/admin").is_err());
    }

    #[test]
    fn only_requests_that_did_not_run_are_retried() {
        let busy = failure(FailureReason::HighDemand);
        assert!(should_retry(429, &failure(FailureReason::RateLimit), false));
        assert!(should_retry(400, &failure(FailureReason::AuthDead), false));
        assert!(!should_retry(503, &busy, false));
        assert!(should_retry(503, &busy, true));
        assert!(!should_retry(429, &failure(FailureReason::Unknown), true));
    }
}
