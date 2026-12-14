//! Turning the vendor's answer into ours: same status, headers and body, plus a few
//! `x-gw-*` headers. Bodies are streamed, so audio and server-sent events flow through
//! as they arrive; only JSON that is needed for usage figures is held back, and only up
//! to a size limit.

use std::collections::BTreeMap;

use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, HeaderValue, header::CONTENT_TYPE};
use axum::response::Response;
use futures_util::StreamExt;
use gw_core::constants::MAX_USAGE_BODY_BYTES;
use gw_core::policy::{needs_body, read_usage};
use gw_core::service::FailureReason;

use super::LiveService;
use super::forward::HOP_BY_HOP;
use crate::constants::{
    HEADER_GW_ATTEMPTS, HEADER_GW_FAILURE, HEADER_GW_KEY, HEADER_GW_KEY_ID, HEADER_GW_RESOURCE,
};

/// What the gateway adds to every answer.
pub struct Info<'a> {
    pub key_suffix: &'a str,
    pub key_id: &'a str,
    pub attempts: u32,
    pub resource: Option<&'a str>,
}

/// Usage figures read from a response, by unit (for example `tokens_in`).
pub type Usage = BTreeMap<String, f64>;

/// A successful answer, plus whatever usage figures could be read from it.
pub async fn success(
    mut upstream: reqwest::Response,
    service: &LiveService,
    info: &Info<'_>,
) -> Result<(Response, Usage), reqwest::Error> {
    let status = upstream.status();
    let headers = upstream.headers().clone();
    let rules = &service.config.usage;

    let mut json = None;
    let body = if needs_body(rules) && is_json(&headers) {
        let (chunks, complete) = read_up_to(&mut upstream, MAX_USAGE_BODY_BYTES).await?;
        if complete {
            let bytes = Bytes::from(chunks.concat());
            json = serde_json::from_slice(&bytes).ok();
            Body::from(bytes)
        } else {
            chained(chunks, upstream)
        }
    } else {
        Body::from_stream(upstream.bytes_stream())
    };

    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(String::from)
    };
    let usage = read_usage(rules, header, json.as_ref());
    Ok((build(status, &headers, body, info, None), usage))
}

/// A vendor error handed back as-is. `chunks` is what was already read to classify it.
pub fn passthrough(
    upstream: reqwest::Response,
    chunks: Vec<Bytes>,
    complete: bool,
    info: &Info<'_>,
    reason: FailureReason,
) -> Response {
    let status = upstream.status();
    let headers = upstream.headers().clone();
    let body = if complete {
        Body::from(Bytes::from(chunks.concat()))
    } else {
        chained(chunks, upstream)
    };
    build(status, &headers, body, info, Some(reason))
}

/// Read the body until it ends or more than `limit` bytes have been read. Returns the
/// pieces and whether that was the whole body.
pub async fn read_up_to(
    upstream: &mut reqwest::Response,
    limit: usize,
) -> Result<(Vec<Bytes>, bool), reqwest::Error> {
    let mut chunks = Vec::new();
    let mut total = 0;
    while total <= limit {
        match upstream.chunk().await? {
            Some(chunk) => {
                total += chunk.len();
                chunks.push(chunk);
            }
            None => return Ok((chunks, true)),
        }
    }
    Ok((chunks, false))
}

/// What was already read, followed by the rest as it arrives.
fn chained(chunks: Vec<Bytes>, rest: reqwest::Response) -> Body {
    let head = futures_util::stream::iter(chunks.into_iter().map(Ok::<Bytes, reqwest::Error>));
    Body::from_stream(head.chain(rest.bytes_stream()))
}

fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("json"))
}

fn build(
    status: reqwest::StatusCode,
    upstream_headers: &HeaderMap,
    body: Body,
    info: &Info<'_>,
    failure: Option<FailureReason>,
) -> Response {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    let headers = response.headers_mut();
    for (name, value) in upstream_headers {
        let n = name.as_str();
        // The length is set again for the body we actually send.
        if !HOP_BY_HOP.contains(&n) && n != "content-length" {
            headers.append(name.clone(), value.clone());
        }
    }
    let mut add = |name: &'static str, value: &str| {
        if let Ok(value) = HeaderValue::from_str(value) {
            headers.insert(name, value);
        }
    };
    add(HEADER_GW_KEY, info.key_suffix);
    add(HEADER_GW_KEY_ID, info.key_id);
    add(HEADER_GW_ATTEMPTS, &info.attempts.to_string());
    if let Some(resource) = info.resource {
        add(HEADER_GW_RESOURCE, resource);
    }
    if let Some(reason) = failure {
        add(HEADER_GW_FAILURE, reason.as_str());
    }
    response
}
