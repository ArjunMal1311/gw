//! End-to-end proxy tests: a fake vendor on a random port, the real gateway router in
//! front of it, and real HTTP requests. No real vendor and no Redis needed.
//!
//! The fake vendor answers according to a per-key script (a queue of replies); with
//! nothing scripted it answers 200 and echoes what it received.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, Request, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use gw_core::call_log::{CallLog, CallOutcome, CallRecord, Filter};
use gw_core::clock::SystemClock;
use gw_core::credential::Credential;
use gw_core::service::FailureReason;
use gw_core::service::ServiceConfig;
use gw_core::store::MemoryStore;
use gw_server::app::build_app;
use gw_server::proxy::{Gateway, LiveService};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tower::ServiceExt;

const KEYS: [&str; 3] = ["key-one-1111", "key-two-2222", "key-three-3333"];

// ---- the fake vendor ----

#[derive(Clone)]
enum Reply {
    Error {
        status: u16,
        body: &'static str,
        retry_after: Option<&'static str>,
    },
    Slow(Duration),
    Big(usize),
}

/// One request as the vendor saw it.
#[derive(Clone, Debug)]
struct Seen {
    key: String,
    query: String,
    headers: HeaderMap,
}

#[derive(Default)]
struct Vendor {
    script: Mutex<HashMap<String, VecDeque<Reply>>>,
    seen: Mutex<Vec<Seen>>,
}

impl Vendor {
    fn script(&self, key: &str, replies: &[Reply]) {
        self.script
            .lock()
            .unwrap()
            .entry(key.to_string())
            .or_default()
            .extend(replies.iter().cloned());
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    fn calls_with(&self, key: &str) -> usize {
        self.seen().iter().filter(|s| s.key == key).count()
    }
}

async fn vendor_handler(
    State(vendor): State<Arc<Vendor>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let query = uri.query().unwrap_or("").to_string();
    let key = headers
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .map(String::from)
        .or_else(|| {
            query
                .split('&')
                .find_map(|pair| pair.strip_prefix("key=").map(String::from))
        })
        .unwrap_or_default();
    vendor.seen.lock().unwrap().push(Seen {
        key: key.clone(),
        query,
        headers,
    });
    let reply = vendor
        .script
        .lock()
        .unwrap()
        .get_mut(&key)
        .and_then(VecDeque::pop_front);
    match reply {
        None => (
            [("content-type", "application/json")],
            json!({"ok": true, "path": uri.path(), "received_bytes": body.len()}).to_string(),
        )
            .into_response(),
        Some(Reply::Error {
            status,
            body,
            retry_after,
        }) => {
            let mut response = (StatusCode::from_u16(status).unwrap(), body).into_response();
            if let Some(seconds) = retry_after {
                response
                    .headers_mut()
                    .insert("retry-after", seconds.parse().unwrap());
            }
            response
        }
        Some(Reply::Slow(delay)) => {
            tokio::time::sleep(delay).await;
            "too late".into_response()
        }
        Some(Reply::Big(size)) => {
            let data: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
            ([("content-type", "application/octet-stream")], data).into_response()
        }
    }
}

async fn serve(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

// ---- the gateway under test ----

struct Setup {
    vendor: Arc<Vendor>,
    gateway_url: String,
    router: Router,
    client: reqwest::Client,
    /// The call log folder (deleted when the test ends).
    log_dir: tempfile::TempDir,
}

/// `extra` is appended to a basic service YAML (so a test can add limits, change auth,
/// set `idempotent`, ...). The service is called `svc`.
async fn setup(keys: usize, extra: &str) -> Setup {
    let vendor = Arc::new(Vendor::default());
    let vendor_router = Router::new()
        .fallback(vendor_handler)
        .layer(DefaultBodyLimit::disable())
        .with_state(vendor.clone());
    let vendor_url = serve(vendor_router).await;

    let auth = if extra.contains("auth:") {
        ""
    } else {
        "auth: {type: header, name: x-api-key}\n"
    };
    let yaml = format!(
        "base_url: \"{vendor_url}\"\n{auth}\
         resource: {{from: path, regex: \"^/v1/models/([^/:]+)\"}}\n\
         errors:\n\
         \x20 - {{status: [401], reason: auth_dead, scope: key}}\n\
         \x20 - {{status: [429], reason: rate_limit, scope: key_resource}}\n\
         \x20 - {{status: [503], reason: high_demand, scope: key_resource}}\n\
         {extra}"
    );
    let config = ServiceConfig::parse(&yaml).unwrap_or_else(|e| panic!("{e}\n{yaml}"));
    let credentials = KEYS[..keys]
        .iter()
        .map(|k| Credential::new(k, None, BTreeMap::new()).unwrap())
        .collect();
    let service = LiveService::new("svc", config, credentials).unwrap();
    let log_dir = tempfile::tempdir().unwrap();
    let gateway = Gateway::new(Arc::new(MemoryStore::new()), Arc::new(SystemClock))
        .unwrap()
        .with_service(service)
        .with_log(CallLog::new(log_dir.path()));
    let router = build_app(Arc::new(gateway));
    let gateway_url = serve(router.clone()).await;
    Setup {
        vendor,
        gateway_url,
        router,
        client: reqwest::Client::new(),
        log_dir,
    }
}

impl Setup {
    /// The call log's records, waiting briefly: they are written in the background.
    async fn logged(&self, expected: usize) -> Vec<CallRecord> {
        let log = CallLog::new(self.log_dir.path());
        for _ in 0..100 {
            let records = log.recent(Filter::default(), 100).unwrap();
            if records.len() >= expected {
                return records;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        log.recent(Filter::default(), 100).unwrap()
    }

    fn post(&self, path: &str) -> reqwest::RequestBuilder {
        self.client
            .post(format!("{}{path}", self.gateway_url))
            .header("content-type", "application/json")
            .body(r#"{"contents":"hi"}"#)
    }
}

fn header(response: &reqwest::Response, name: &str) -> String {
    response
        .headers()
        .get(name)
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default()
}

async fn json_body(response: reqwest::Response) -> Value {
    serde_json::from_slice(&response.bytes().await.unwrap()).unwrap()
}

const MODEL_PATH: &str = "/svc/v1/models/fast-1:generate";

// ---- the tests ----

#[tokio::test]
async fn success_is_passed_through_with_gateway_headers_and_the_real_key() {
    let s = setup(1, "").await;
    let response = s
        .post(MODEL_PATH)
        .header("x-api-key", "dummy-from-the-sdk")
        .header("authorization", "Bearer dummy")
        .header("x-gw-wait", "5s")
        .header("x-custom", "kept")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(header(&response, "x-gw-key"), "1111");
    assert_eq!(header(&response, "x-gw-attempts"), "1");
    assert_eq!(header(&response, "x-gw-resource"), "fast-1");
    assert_eq!(header(&response, "content-type"), "application/json");
    let body = json_body(response).await;
    assert_eq!(body["path"], "/v1/models/fast-1:generate");

    let seen = &s.vendor.seen()[0];
    assert_eq!(seen.key, "key-one-1111");
    assert_eq!(seen.headers["x-custom"], "kept");
    assert!(seen.headers.get("authorization").is_none());
    assert!(seen.headers.get("x-gw-wait").is_none());
}

#[tokio::test]
async fn a_rate_limited_key_is_rested_and_the_next_key_used() {
    let s = setup(2, "").await;
    let limited = Reply::Error {
        status: 429,
        body: "slow down",
        retry_after: None,
    };
    s.vendor.script("key-one-1111", &[limited]);
    // Round robin: one of these two requests reaches key one first, gets 429, and is
    // retried on key two. Both succeed, both on key two.
    for _ in 0..2 {
        let response = s.post(MODEL_PATH).send().await.unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(header(&response, "x-gw-key"), "2222");
    }
    assert_eq!(s.vendor.calls_with("key-one-1111"), 1);
}

#[tokio::test]
async fn when_every_key_is_dead_the_gateway_answers_429_with_retry_after() {
    let s = setup(3, "").await;
    let dead = Reply::Error {
        status: 401,
        body: "bad key",
        retry_after: None,
    };
    for key in KEYS {
        s.vendor.script(key, std::slice::from_ref(&dead));
    }
    let response = s.post(MODEL_PATH).send().await.unwrap();
    assert_eq!(response.status(), 429);
    assert_eq!(header(&response, "x-gw-error"), "no_key_available");
    assert_eq!(header(&response, "retry-after"), "3600");
    let body = json_body(response).await;
    assert_eq!(body["retry_after_seconds"], 3600);
    assert!(
        body["message"].as_str().unwrap().contains("auth_dead"),
        "{body}"
    );
    assert_eq!(s.vendor.seen().len(), 3);
}

#[tokio::test]
async fn an_unknown_error_is_passed_through_and_rests_nothing() {
    let s = setup(1, "").await;
    let bad = Reply::Error {
        status: 400,
        body: r#"{"error":"your request is wrong"}"#,
        retry_after: None,
    };
    s.vendor.script("key-one-1111", &[bad]);
    let response = s.post(MODEL_PATH).send().await.unwrap();
    assert_eq!(response.status(), 400);
    assert_eq!(header(&response, "x-gw-failure"), "unknown");
    assert_eq!(header(&response, "x-gw-key"), "1111");
    assert!(response.headers().get("x-gw-error").is_none()); // from the vendor
    assert_eq!(
        response.text().await.unwrap(),
        r#"{"error":"your request is wrong"}"#
    );
    // The key was not rested: the next request uses it straight away.
    let again = s.post(MODEL_PATH).send().await.unwrap();
    assert_eq!(again.status(), 200);
}

async fn statuses_with_one_busy_key(extra: &str) -> Vec<u16> {
    let s = setup(2, extra).await;
    let busy = Reply::Error {
        status: 503,
        body: "overloaded",
        retry_after: None,
    };
    s.vendor.script("key-one-1111", &[busy]);
    let mut statuses = Vec::new();
    for _ in 0..2 {
        statuses.push(s.post(MODEL_PATH).send().await.unwrap().status().as_u16());
    }
    statuses.sort();
    statuses
}

#[tokio::test]
async fn a_5xx_is_retried_only_when_the_service_is_idempotent() {
    assert_eq!(statuses_with_one_busy_key("").await, [200, 503]);
    assert_eq!(
        statuses_with_one_busy_key("idempotent: true\n").await,
        [200, 200]
    );
}

#[tokio::test]
async fn a_used_up_minute_with_no_wait_allowed_is_a_429() {
    let s = setup(1, "limits: {default: {requests_per_minute: 1}}\n").await;
    assert_eq!(s.post(MODEL_PATH).send().await.unwrap().status(), 200);
    let response = s
        .post(MODEL_PATH)
        .header("x-gw-wait", "0")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 429);
    let seconds: u64 = header(&response, "retry-after").parse().unwrap();
    assert!((1..=60).contains(&seconds), "{seconds}");
    assert_eq!(s.vendor.seen().len(), 1);
}

#[tokio::test]
async fn a_short_vendor_retry_after_is_waited_out() {
    let s = setup(1, "").await;
    let limited = Reply::Error {
        status: 429,
        body: "wait a second",
        retry_after: Some("1"),
    };
    s.vendor.script("key-one-1111", &[limited]);
    let start = Instant::now();
    let response = s.post(MODEL_PATH).send().await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(header(&response, "x-gw-attempts"), "2");
    let waited = start.elapsed();
    assert!(waited >= Duration::from_millis(900), "{waited:?}");
    assert!(waited < Duration::from_secs(5), "{waited:?}");
}

#[tokio::test]
async fn big_bodies_stream_through_intact_both_ways() {
    let s = setup(1, "").await;
    // Up: 3 MB, more than axum's default 2 MB limit.
    let upload = vec![7u8; 3 * 1024 * 1024];
    let response = s
        .client
        .post(format!("{}/svc/v1/upload", s.gateway_url))
        .body(upload)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(json_body(response).await["received_bytes"], 3 * 1024 * 1024);

    // Down: 5 MB of audio-like bytes.
    let size = 5_000_000;
    s.vendor.script("key-one-1111", &[Reply::Big(size)]);
    let response = s.post("/svc/v1/speech").send().await.unwrap();
    assert_eq!(
        header(&response, "content-type"),
        "application/octet-stream"
    );
    let data = response.bytes().await.unwrap();
    assert_eq!(data.len(), size);
    assert!(data.iter().enumerate().all(|(i, b)| *b == (i % 251) as u8));
}

#[tokio::test]
async fn a_vendor_that_never_answers_is_a_504() {
    let s = setup(1, "timeout_seconds: 1\n").await;
    s.vendor
        .script("key-one-1111", &[Reply::Slow(Duration::from_secs(3))]);
    let response = s.post(MODEL_PATH).send().await.unwrap();
    assert_eq!(response.status(), 504);
    assert_eq!(header(&response, "x-gw-error"), "upstream_timeout");
}

#[tokio::test]
async fn query_auth_replaces_the_callers_key_in_the_url() {
    let s = setup(1, "auth: {type: query, name: key}\n").await;
    let response = s
        .post("/svc/v1/models/fast-1:stream?key=dummy&alt=sse")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(s.vendor.seen()[0].query, "alt=sse&key=key-one-1111");
}

#[tokio::test]
async fn unknown_service_and_path_climbing_are_refused() {
    let s = setup(1, "").await;
    let response = s.post("/nope/v1/x").send().await.unwrap();
    assert_eq!(response.status(), 404);
    assert_eq!(header(&response, "x-gw-error"), "unknown_service");

    // Sent straight into the router: an HTTP client would tidy the `..` away itself.
    let request = Request::get("/svc/v1/../admin")
        .body(Body::empty())
        .unwrap();
    let response = s.router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), 400);
    assert!(s.vendor.seen().is_empty());
}

#[tokio::test]
async fn status_shows_resting_keys_and_the_log_records_every_attempt() {
    let s = setup(2, "").await;
    let dead = Reply::Error {
        status: 401,
        body: "bad key",
        retry_after: None,
    };
    s.vendor.script("key-one-1111", std::slice::from_ref(&dead));
    // Round robin: the first or second request hits key one, which is then rested.
    for _ in 0..2 {
        assert_eq!(s.post(MODEL_PATH).send().await.unwrap().status(), 200);
    }

    let status: Value = json_body(
        s.client
            .get(format!("{}/_gw/status?service=svc", s.gateway_url))
            .send()
            .await
            .unwrap(),
    )
    .await;
    let keys = status["services"][0]["keys"].as_array().unwrap();
    assert_eq!(keys.len(), 2);
    let one = keys.iter().find(|k| k["key"] == "1111").unwrap();
    assert_eq!(one["rests"][0]["reason"], "auth_dead");
    assert_eq!(one["rests"][0]["resource"], Value::Null); // the whole key
    assert!(one["rests"][0]["seconds_left"].as_u64().unwrap() > 3500);
    let two = keys.iter().find(|k| k["key"] == "2222").unwrap();
    assert!(two["rests"].as_array().unwrap().is_empty());
    assert_eq!(two["used_today"]["fast-1"], 2);
    let text = status.to_string();
    assert!(!text.contains("key-one-1111"), "a full key leaked: {text}");

    // 3 attempts: two successes on key two, one refusal on key one.
    let records = s.logged(3).await;
    assert_eq!(records.len(), 3);
    let refused: Vec<&CallRecord> = records
        .iter()
        .filter(|r| r.outcome == CallOutcome::VendorError)
        .collect();
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].key.as_deref(), Some("1111"));
    assert_eq!(refused[0].reason, Some(FailureReason::AuthDead));
    assert_eq!(refused[0].rested_seconds, Some(3600));
    assert_eq!(refused[0].resource.as_deref(), Some("fast-1"));
    let log_text = std::fs::read_dir(s.log_dir.path())
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .collect::<String>();
    assert!(!log_text.contains("key-one-1111") && !log_text.contains("key-two-2222"));

    let unknown = s
        .client
        .get(format!("{}/_gw/status?service=nope", s.gateway_url))
        .send()
        .await
        .unwrap();
    assert_eq!(unknown.status(), 404);
}

#[tokio::test]
async fn a_refusal_by_the_gateway_is_logged_too() {
    let s = setup(1, "limits: {default: {requests_per_minute: 1}}\n").await;
    s.post(MODEL_PATH).send().await.unwrap();
    let refused = s
        .post(MODEL_PATH)
        .header("x-gw-wait", "0")
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), 429);
    let records = s.logged(2).await;
    assert_eq!(records.len(), 2);
    let last = records
        .iter()
        .find(|r| r.outcome == CallOutcome::NoKey)
        .unwrap();
    assert_eq!(last.key, None);
    assert_eq!(last.status, None);
}

#[tokio::test]
async fn a_pinned_key_is_used_even_when_it_fails_and_unknown_pins_are_refused() {
    let s = setup(2, "").await;
    let first = s.post(MODEL_PATH).send().await.unwrap();
    let id = header(&first, "x-gw-key-id");
    let suffix = header(&first, "x-gw-key");
    assert_eq!(id.len(), 16);
    let key = KEYS.iter().find(|k| k.ends_with(&suffix)).unwrap();

    // Follow-ups pinned to that key all reach it.
    for _ in 0..3 {
        let response = s
            .post(MODEL_PATH)
            .header("x-gw-key-id", &id)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(header(&response, "x-gw-key-id"), id);
    }
    assert_eq!(s.vendor.calls_with(key), 4);

    // A pinned call that fails is passed back, not retried on another key.
    let limited = Reply::Error {
        status: 429,
        body: "slow down",
        retry_after: None,
    };
    s.vendor.script(key, &[limited]);
    let response = s
        .post(MODEL_PATH)
        .header("x-gw-key-id", &id)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 429);
    assert_eq!(header(&response, "x-gw-attempts"), "1");
    assert_eq!(s.vendor.seen().len(), 5);

    let response = s
        .post(MODEL_PATH)
        .header("x-gw-key-id", "0000000000000000")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 400);
    assert_eq!(header(&response, "x-gw-error"), "bad_request");
}
