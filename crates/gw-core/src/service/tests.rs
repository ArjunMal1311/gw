use chrono::NaiveTime;

use super::*;

const MINIMAL: &str = "base_url: https://api.example.com\nauth: {type: bearer}\n";

fn with(extra: &str) -> Result<ServiceConfig, ServiceError> {
    ServiceConfig::parse(&format!("{MINIMAL}{extra}"))
}

#[test]
fn minimal_file_gets_safe_defaults() {
    let c = with("").unwrap();
    assert_eq!(c.auth, Auth::Bearer);
    assert_eq!(c.resource, ResourceRule::None);
    assert_eq!(c.limits.for_resource(None), Limit::default());
    assert_eq!(c.daily_reset, DailyReset::default());
    assert!(!c.idempotent);
    assert_eq!(c.timeout_seconds, 120);
}

#[test]
fn resource_limits_replace_the_default() {
    let c = with(
        "limits:\n  default: {requests_per_minute: 5, requests_per_day: 20}\n  \
         resources:\n    big: {requests_per_minute: 15}\n",
    )
    .unwrap();
    assert_eq!(
        c.limits.for_resource(Some("big")).requests_per_minute,
        Some(15)
    );
    assert_eq!(c.limits.for_resource(Some("big")).requests_per_day, None);
    assert_eq!(
        c.limits.for_resource(Some("other")).requests_per_day,
        Some(20)
    );
}

#[test]
fn daily_reset_reads_time_and_timezone() {
    let c = with("daily_reset: {time: \"07:30\", timezone: America/Los_Angeles}\n").unwrap();
    assert_eq!(
        c.daily_reset.time,
        NaiveTime::from_hms_opt(7, 30, 0).unwrap()
    );
    assert_eq!(c.daily_reset.timezone, chrono_tz::America::Los_Angeles);
    assert!(with("daily_reset: {timezone: Mars/Olympus}\n").is_err());
}

#[test]
fn typos_are_errors_not_ignored() {
    assert!(with("limits: {default: {request_per_day: 5}}\n").is_err());
    assert!(with("idempotant: true\n").is_err());
}

#[test]
fn bad_base_urls_are_refused() {
    for url in [
        "api.example.com",
        "ftp://example.com",
        "https://user:pw@example.com",
        "https://example.com?key=abc",
    ] {
        let yaml = format!("base_url: \"{url}\"\nauth: {{type: bearer}}\n");
        assert!(ServiceConfig::parse(&yaml).is_err(), "accepted {url}");
    }
}

#[test]
fn error_rules_are_checked() {
    let ok = "errors:\n  - {status: [429], reason: rate_limit, scope: key_resource}\n";
    assert_eq!(with(ok).unwrap().errors[0].reason, FailureReason::RateLimit);

    for bad in [
        "errors: [{reason: rate_limit, scope: key}]\n",
        "errors: [{status: [42], reason: rate_limit, scope: key}]\n",
        "errors: [{body_regex: \"(\", reason: rate_limit, scope: key}]\n",
        "errors: [{status: [429], reason: sleepy, scope: key}]\n",
        "errors: [{status: [429], reason: rate_limit, scope: key, retry_after_regex: abc}]\n",
    ] {
        assert!(with(bad).is_err(), "accepted {bad}");
    }
}

#[test]
fn cooldowns_cannot_exceed_the_one_hour_cap() {
    let rule = |s: u64| {
        format!(
            "errors: [{{status: [429], reason: rate_limit, scope: key, cooldown_seconds: {s}}}]\n"
        )
    };
    assert!(with(&rule(3600)).is_ok());
    assert!(with(&rule(3601)).is_err());
    assert!(with(&rule(0)).is_err());
}

#[test]
fn resource_and_usage_rules_are_checked() {
    assert!(with("resource: {from: path, regex: \"models/([^/:]+)\"}\n").is_ok());
    assert!(with("resource: {from: path, regex: \"models/\"}\n").is_err());
    assert!(with("resource: {from: body_json, pointer: model}\n").is_err());
    assert!(with("usage: [{unit: characters, headers: [character-cost]}]\n").is_ok());
    assert!(with("usage: [{unit: characters}]\n").is_err());
}

#[test]
fn service_names_are_restricted() {
    for good in ["gemini", "openai-2", "my_api"] {
        assert!(validate_service_name(good).is_ok(), "{good}");
    }
    for bad in ["", "Gemini", "../etc", "-x", "health", "jobs", "a b"] {
        assert!(validate_service_name(bad).is_err(), "{bad}");
    }
}
