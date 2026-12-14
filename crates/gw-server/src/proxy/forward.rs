//! Building the request to the vendor. This is the only place the real key is used.
//!
//! The caller's headers are copied, except: connection-level headers, `host`,
//! `content-length`, every `x-gw-*` header, and any key the caller sent (SDKs insist
//! on having one, so callers usually send a dummy). Then the real key is added.

use std::time::Duration;

use axum::body::Bytes;
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method};
use gw_core::credential::Credential;
use gw_core::service::Auth;

use super::LiveService;
use crate::constants::GW_HEADER_PREFIX;

/// Headers that describe one connection, not the request; never forwarded either way.
pub const HOP_BY_HOP: [&str; 9] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "proxy-connection",
];

/// What the caller asked for, as far as the vendor request is concerned.
pub struct Outgoing<'a> {
    pub method: &'a Method,
    pub path: &'a str,
    pub query: Option<&'a str>,
    pub headers: &'a HeaderMap,
    pub body: Bytes,
}

pub async fn send(
    client: &reqwest::Client,
    service: &LiveService,
    credential: &Credential,
    outgoing: Outgoing<'_>,
) -> Result<reqwest::Response, reqwest::Error> {
    let auth = &service.config.auth;
    let url = vendor_url(
        &service.config.base_url,
        outgoing.path,
        outgoing.query,
        auth,
        credential,
    );
    let mut request = client
        .request(outgoing.method.clone(), url)
        .headers(vendor_headers(outgoing.headers, auth, credential))
        .timeout(Duration::from_secs(service.config.timeout_seconds));
    if !outgoing.body.is_empty() {
        request = request.body(outgoing.body);
    }
    request.send().await
}

fn vendor_url(
    base_url: &str,
    path: &str,
    query: Option<&str>,
    auth: &Auth,
    credential: &Credential,
) -> String {
    let mut url = format!("{}{path}", base_url.trim_end_matches('/'));
    let mut pairs: Vec<String> = query
        .unwrap_or("")
        .split('&')
        .filter(|pair| !pair.is_empty())
        .filter(|pair| match auth {
            // Drop whatever key the caller put in the URL.
            Auth::Query { name } => pair.split('=').next() != Some(name.as_str()),
            _ => true,
        })
        .map(String::from)
        .collect();
    if let Auth::Query { name } = auth {
        let key: String =
            url::form_urlencoded::byte_serialize(credential.api_key.expose().as_bytes()).collect();
        pairs.push(format!("{name}={key}"));
    }
    if !pairs.is_empty() {
        url.push('?');
        url.push_str(&pairs.join("&"));
    }
    url
}

fn vendor_headers(caller: &HeaderMap, auth: &Auth, credential: &Credential) -> HeaderMap {
    let key_header = match auth {
        Auth::Header { name } => Some(name.to_ascii_lowercase()),
        _ => None,
    };
    let mut headers = HeaderMap::new();
    for (name, value) in caller {
        let n = name.as_str();
        let dropped = HOP_BY_HOP.contains(&n)
            || n == "host"
            || n == "content-length"
            || n.starts_with(GW_HEADER_PREFIX)
            || name == AUTHORIZATION
            || key_header.as_deref() == Some(n);
        if !dropped {
            headers.append(name.clone(), value.clone());
        }
    }
    let secret = credential.api_key.expose();
    let (name, value) = match auth {
        Auth::Header { name } => (
            HeaderName::from_bytes(name.as_bytes()).ok(),
            HeaderValue::from_str(secret).ok(),
        ),
        Auth::Bearer => (
            Some(AUTHORIZATION),
            HeaderValue::from_str(&format!("Bearer {secret}")).ok(),
        ),
        Auth::Query { .. } => (None, None),
    };
    if let (Some(name), Some(mut value)) = (name, value) {
        value.set_sensitive(true); // kept out of debug output
        headers.insert(name, value);
    }
    headers
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn key() -> Credential {
        Credential::new("real-key-1234", None, BTreeMap::new()).unwrap()
    }

    #[test]
    fn url_keeps_base_path_and_query() {
        let url = vendor_url(
            "https://api.groq.com/openai/",
            "/v1/chat/completions",
            Some("a=1"),
            &Auth::Bearer,
            &key(),
        );
        assert_eq!(url, "https://api.groq.com/openai/v1/chat/completions?a=1");
    }

    #[test]
    fn query_auth_replaces_the_callers_key() {
        let auth = Auth::Query { name: "key".into() };
        let url = vendor_url(
            "https://x.io",
            "/v1/m",
            Some("key=dummy&alt=sse"),
            &auth,
            &key(),
        );
        assert_eq!(url, "https://x.io/v1/m?alt=sse&key=real-key-1234");
    }

    #[test]
    fn headers_swap_the_key_and_drop_gateway_headers() {
        let mut caller = HeaderMap::new();
        caller.insert("x-goog-api-key", HeaderValue::from_static("dummy"));
        caller.insert("authorization", HeaderValue::from_static("Bearer dummy"));
        caller.insert("x-gw-wait", HeaderValue::from_static("5s"));
        caller.insert("host", HeaderValue::from_static("localhost:8080"));
        caller.insert("connection", HeaderValue::from_static("keep-alive"));
        caller.insert("content-type", HeaderValue::from_static("application/json"));
        let auth = Auth::Header {
            name: "x-goog-api-key".into(),
        };
        let out = vendor_headers(&caller, &auth, &key());
        assert_eq!(out["x-goog-api-key"], "real-key-1234");
        assert_eq!(out["content-type"], "application/json");
        for gone in ["authorization", "x-gw-wait", "host", "connection"] {
            assert!(out.get(gone).is_none(), "{gone} was forwarded");
        }
    }

    #[test]
    fn bearer_auth() {
        let out = vendor_headers(&HeaderMap::new(), &Auth::Bearer, &key());
        assert_eq!(out["authorization"], "Bearer real-key-1234");
    }
}
