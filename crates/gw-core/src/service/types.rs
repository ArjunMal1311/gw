//! The parts of a service file. Data only: each type mirrors a block of the YAML.

use std::collections::BTreeMap;

use chrono::NaiveTime;
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

/// Why a call failed. The vendor-specific work of *recognising* a failure is expressed as
/// YAML rules; everything after that only ever sees one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureReason {
    AuthDead,
    QuotaExhausted,
    RateLimit,
    HighDemand,
    NotFound,
    /// Recognised, but nobody's fault: never cools a key.
    Unknown,
}

impl FailureReason {
    const ALL: [FailureReason; 6] = [
        FailureReason::AuthDead,
        FailureReason::QuotaExhausted,
        FailureReason::RateLimit,
        FailureReason::HighDemand,
        FailureReason::NotFound,
        FailureReason::Unknown,
    ];

    /// The same snake_case name used in service files.
    pub fn as_str(self) -> &'static str {
        match self {
            FailureReason::AuthDead => "auth_dead",
            FailureReason::QuotaExhausted => "quota_exhausted",
            FailureReason::RateLimit => "rate_limit",
            FailureReason::HighDemand => "high_demand",
            FailureReason::NotFound => "not_found",
            FailureReason::Unknown => "unknown",
        }
    }

    pub fn parse(text: &str) -> Option<FailureReason> {
        Self::ALL.into_iter().find(|r| r.as_str() == text)
    }
}

/// What a failure should rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// The whole key, for every resource.
    Key,
    /// Only this key for the resource (model) that was asked for.
    KeyResource,
}

/// How the real API key is put into the outgoing request.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Auth {
    /// `<name>: <key>`
    Header { name: String },
    /// `Authorization: Bearer <key>`
    Bearer,
    /// `?<name>=<key>`. Prefer a header when the service offers one: URLs end up in logs.
    Query { name: String },
}

/// Where to find which resource (usually a model) a request is for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case", deny_unknown_fields)]
pub enum ResourceRule {
    /// The whole service counts as one resource.
    #[default]
    None,
    /// First capture group of `regex`, matched against the URL path.
    Path { regex: String },
    /// A JSON pointer (e.g. `/model_id`) into the request body.
    BodyJson { pointer: String },
}

/// Request limits for one key. `None` means unlimited.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limit {
    pub requests_per_minute: Option<u32>,
    pub requests_per_day: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    #[serde(default)]
    pub default: Limit,
    /// Per-resource limits. An entry here replaces `default` entirely for that resource.
    #[serde(default)]
    pub resources: BTreeMap<String, Limit>,
}

impl Limits {
    pub fn for_resource(&self, resource: Option<&str>) -> Limit {
        resource
            .and_then(|r| self.resources.get(r))
            .copied()
            .unwrap_or(self.default)
    }
}

/// When the vendor's per-day counters start over.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DailyReset {
    pub time: NaiveTime,
    pub timezone: Tz,
}

impl Default for DailyReset {
    fn default() -> Self {
        DailyReset {
            time: NaiveTime::MIN, // 00:00
            timezone: chrono_tz::UTC,
        }
    }
}

/// "If a response looks like this, it means that." Rules are tried in order; the first
/// match wins. A rule matches when the status (if listed) AND the body regex (if given)
/// both match.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ErrorRule {
    #[serde(default)]
    pub status: Vec<u16>,
    /// Case-insensitive, matched against the response body.
    pub body_regex: Option<String>,
    pub reason: FailureReason,
    pub scope: Scope,
    /// Fixed rest time. Omit to use growing backoff.
    pub cooldown_seconds: Option<u64>,
    /// Case-insensitive; first capture group is the number of seconds the vendor asked for.
    pub retry_after_regex: Option<String>,
}

/// Where to read how much a call consumed. Recorded for visibility, not enforced yet.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageRule {
    /// Free-form: `input_tokens`, `characters`, `seconds`…
    pub unit: String,
    /// JSON pointer into the response body.
    pub body_pointer: Option<String>,
    /// Response header names to try, in order.
    #[serde(default)]
    pub headers: Vec<String>,
}
