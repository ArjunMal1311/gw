//! `gw status`, `gw why` and `gw logs`: what the gateway is doing, and why.
//!
//! `status` and `why` ask the running server (`GET /_gw/status`), because only it knows
//! which keys rest right now. `logs` and the call history in `why` read the call log
//! files directly, so they also work while the server is stopped.
//!
//! The printing functions take everything they show as arguments (including "now"), so
//! the tests can check the exact output.

use std::error::Error;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use chrono::{DateTime, Utc};
use gw_core::call_log::CallRecord;
use gw_core::constants::MIN_ID_PREFIX_LENGTH;
use gw_core::service::FailureReason;
use gw_core::settings::Settings;

use super::CommandResult;
use crate::constants::{STATUS_FETCH_TIMEOUT_SECONDS, STATUS_PATH};
use crate::status::{KeyStatus, Rest, StatusReport};

/// The address `gw serve` is reachable at, given the same settings.
pub fn server_url(settings: &Settings) -> String {
    let host = if settings.host.is_unspecified() {
        IpAddr::V4(Ipv4Addr::LOCALHOST) // listening on 0.0.0.0: reach it locally
    } else {
        settings.host
    };
    format!("http://{}", SocketAddr::new(host, settings.port))
}

/// Ask the running server for its status.
pub async fn fetch_status(
    base_url: &str,
    service: Option<&str>,
) -> Result<StatusReport, Box<dyn Error>> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(STATUS_FETCH_TIMEOUT_SECONDS))
        .build()?;
    let mut url = format!("{base_url}{STATUS_PATH}");
    if let Some(service) = service {
        url.push_str("?service=");
        url.extend(url::form_urlencoded::byte_serialize(service.as_bytes()));
    }
    let response = client.get(url).send().await.map_err(|_| {
        format!("could not reach gw at {base_url}: is `gw serve` running (same GW_HOST/GW_PORT)?")
    })?;
    let ok = response.status().is_success();
    let body = response.bytes().await?;
    if !ok {
        let message = serde_json::from_slice::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v["message"].as_str().map(String::from))
            .unwrap_or_else(|| String::from_utf8_lossy(&body).into_owned());
        return Err(message.into());
    }
    Ok(serde_json::from_slice(&body)?)
}

pub fn print_status(out: &mut dyn Write, report: &StatusReport) -> CommandResult {
    if report.services.is_empty() {
        writeln!(out, "no services configured (see `gw service templates`)")?;
    }
    for service in &report.services {
        writeln!(
            out,
            "{}  {}  day {}, resets in {}",
            service.name,
            service.base_url,
            service.day,
            span(service.next_reset, report.now)
        )?;
        if service.keys.is_empty() {
            writeln!(
                out,
                "  no keys (add one with `gw keys add {}`)",
                service.name
            )?;
        }
        for key in &service.keys {
            writeln!(out, "  {:<24} {}", key_name(key), state(key))?;
            for rest in &key.rests {
                writeln!(out, "      {}", describe_rest(rest))?;
            }
            if !key.used_today.is_empty() {
                writeln!(out, "      used today: {}", used(key))?;
            }
        }
    }
    Ok(())
}

/// Everything known about one key: its state, why, and its recent calls.
/// `report` is `None` when the server could not be asked.
pub fn print_why(
    out: &mut dyn Write,
    service: &str,
    selector: &str,
    report: Option<&StatusReport>,
    records: &[CallRecord],
) -> CommandResult {
    match report {
        None => writeln!(
            out,
            "(gw serve is not answering, so the current state is unknown; history below)"
        )?,
        Some(report) => {
            let key = find_key(report, service, selector)?;
            writeln!(out, "{service} key {} (id {})", key_name(key), key.id)?;
            if key.rests.is_empty() {
                writeln!(out, "State: ready")?;
            }
            for rest in &key.rests {
                writeln!(
                    out,
                    "State: resting on {}, {} left (until {} UTC)",
                    rest.resource.as_deref().unwrap_or("all models"),
                    seconds(rest.seconds_left),
                    rest.until.format("%H:%M:%S")
                )?;
                writeln!(out, "  Why: {}", explain(rest.reason))?;
            }
            let today = if key.used_today.is_empty() {
                "nothing".to_string()
            } else {
                used(key)
            };
            writeln!(out, "Used today: {today}")?;
        }
    }
    if records.is_empty() {
        writeln!(out, "No calls with this key in the call log.")?;
    } else {
        writeln!(out, "Last {} calls with this key:", records.len())?;
        for record in records {
            writeln!(out, "  {}", log_line(record, false))?;
        }
    }
    Ok(())
}

pub fn print_logs(out: &mut dyn Write, records: &[CallRecord]) -> CommandResult {
    if records.is_empty() {
        writeln!(out, "no calls logged yet")?;
    }
    for record in records {
        writeln!(out, "{}", log_line(record, true))?;
    }
    Ok(())
}

fn find_key<'a>(
    report: &'a StatusReport,
    service: &str,
    selector: &str,
) -> Result<&'a KeyStatus, Box<dyn Error>> {
    let selector = selector.trim_start_matches('…');
    let service_status = report
        .services
        .iter()
        .find(|s| s.name == service)
        .ok_or_else(|| format!("unknown service `{service}`"))?;
    let matches: Vec<&KeyStatus> = service_status
        .keys
        .iter()
        .filter(|k| {
            k.key == selector
                || (selector.len() >= MIN_ID_PREFIX_LENGTH && k.id.starts_with(selector))
        })
        .collect();
    match matches.as_slice() {
        [one] => Ok(one),
        [] => Err(format!(
            "no key of `{service}` matches `{selector}` (use its last 4 characters or id)"
        )
        .into()),
        _ => Err(format!("`{selector}` matches several keys; use more of the id").into()),
    }
}

fn key_name(key: &KeyStatus) -> String {
    match &key.label {
        Some(label) => format!("…{} ({label})", key.key),
        None => format!("…{}", key.key),
    }
}

fn state(key: &KeyStatus) -> &'static str {
    if key.rests.is_empty() {
        "ready"
    } else if key.rests.iter().any(|r| r.resource.is_none()) {
        "resting"
    } else {
        "resting for some models"
    }
}

fn describe_rest(rest: &Rest) -> String {
    format!(
        "{} on {}, {} left",
        rest.reason.as_str(),
        rest.resource.as_deref().unwrap_or("all models"),
        seconds(rest.seconds_left)
    )
}

fn used(key: &KeyStatus) -> String {
    key.used_today
        .iter()
        .map(|(model, count)| format!("{model} {count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// What a reason means, in plain words.
pub fn explain(reason: FailureReason) -> &'static str {
    match reason {
        FailureReason::AuthDead => {
            "the vendor refused the key itself (invalid, revoked or not allowed). \
             Check or replace it: `gw keys remove` then `gw keys add`."
        }
        FailureReason::QuotaExhausted => {
            "the key's quota is used up (for the day, or its credits). It is tried again \
             after the rest."
        }
        FailureReason::RateLimit => {
            "too many requests too quickly. Short rest, growing if it keeps happening."
        }
        FailureReason::HighDemand => "the vendor was overloaded or failing. Short rest.",
        FailureReason::NotFound => {
            "this key's account cannot use this model; other keys may be able to."
        }
        FailureReason::Unknown => "an error no rule recognised. Such errors never rest a key.",
    }
}

fn log_line(record: &CallRecord, with_service: bool) -> String {
    let mut parts = vec![record.time.format("%Y-%m-%d %H:%M:%S").to_string()];
    if with_service {
        parts.push(record.service.clone());
        parts.push(
            record
                .key
                .as_ref()
                .map_or("-".to_string(), |k| format!("…{k}")),
        );
    }
    parts.push(format!("{} {}", record.method, record.path));
    parts.push(record.status.map_or("-".to_string(), |s| s.to_string()));
    parts.push(
        serde_json::to_value(record.outcome)
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_default(),
    );
    if let Some(reason) = record.reason {
        parts.push(reason.as_str().to_string());
    }
    if let Some(rested) = record.rested_seconds {
        parts.push(format!("rested {}", seconds(rested)));
    }
    parts.push(format!("{}ms", record.latency_ms));
    if record.attempt > 1 {
        parts.push(format!("attempt {}", record.attempt));
    }
    parts.join("  ")
}

fn span(later: DateTime<Utc>, now: DateTime<Utc>) -> String {
    seconds((later - now).num_seconds().max(0) as u64)
}

/// 42 -> "42s", 125 -> "2m 05s", 7300 -> "2h 01m".
fn seconds(total: u64) -> String {
    let (h, m, s) = (total / 3600, total % 3600 / 60, total % 60);
    if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::ServiceStatus;
    use gw_core::call_log::CallOutcome;
    use std::collections::BTreeMap;

    fn at(t: &str) -> DateTime<Utc> {
        t.parse().unwrap()
    }

    fn report() -> StatusReport {
        let rest = Rest {
            resource: None,
            reason: FailureReason::AuthDead,
            since: at("2026-12-06T10:00:00Z"),
            until: at("2026-12-06T11:00:00Z"),
            seconds_left: 3590,
        };
        StatusReport {
            now: at("2026-12-06T10:00:10Z"),
            services: vec![ServiceStatus {
                name: "gemini".into(),
                base_url: "https://g.example".into(),
                day: "2026-12-06".into(),
                next_reset: at("2026-12-07T08:00:00Z"),
                keys: vec![
                    KeyStatus {
                        key: "1111".into(),
                        id: "aaaa1111bbbb2222".into(),
                        label: Some("work".into()),
                        rests: vec![],
                        used_today: BTreeMap::from([("flash".to_string(), 12)]),
                    },
                    KeyStatus {
                        key: "BAD1".into(),
                        id: "cccc3333dddd4444".into(),
                        label: None,
                        rests: vec![rest],
                        used_today: BTreeMap::new(),
                    },
                ],
            }],
        }
    }

    fn text(f: impl FnOnce(&mut Vec<u8>) -> CommandResult) -> String {
        let mut out = Vec::new();
        f(&mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn status_shows_each_key_and_why_it_rests() {
        let shown = text(|out| print_status(out, &report()));
        assert_eq!(
            shown,
            "gemini  https://g.example  day 2026-12-06, resets in 21h 59m\n\
             \x20 …1111 (work)             ready\n\
             \x20     used today: flash 12\n\
             \x20 …BAD1                    resting\n\
             \x20     auth_dead on all models, 59m 50s left\n"
        );
    }

    #[test]
    fn why_explains_the_rest_and_lists_calls() {
        let record = CallRecord {
            time: at("2026-12-06T10:00:00Z"),
            service: "gemini".into(),
            method: "POST".into(),
            path: "/v1beta/models/flash:generateContent".into(),
            resource: Some("flash".into()),
            key: Some("BAD1".into()),
            key_id: Some("cccc3333dddd4444".into()),
            attempt: 2,
            status: Some(400),
            outcome: CallOutcome::VendorError,
            reason: Some(FailureReason::AuthDead),
            rested_seconds: Some(3600),
            latency_ms: 85,
            usage: BTreeMap::new(),
        };
        let report = report();
        let error = print_why(&mut Vec::new(), "gemini", "bad1", Some(&report), &[]).unwrap_err();
        assert!(error.to_string().contains("no key"), "{error}");

        let shown = text(|out| {
            print_why(
                out,
                "gemini",
                "BAD1",
                Some(&report),
                std::slice::from_ref(&record),
            )
        });
        assert!(
            shown.starts_with("gemini key …BAD1 (id cccc3333dddd4444)\n"),
            "{shown}"
        );
        assert!(shown.contains("State: resting on all models, 59m 50s left (until 11:00:00 UTC)"));
        assert!(shown.contains("Why: the vendor refused the key itself"));
        assert!(
            shown.contains(
                "  2026-12-06 10:00:00  POST /v1beta/models/flash:generateContent  400  \
                 vendor_error  auth_dead  rested 1h 00m  85ms  attempt 2"
            ),
            "{shown}"
        );

        let by_id = text(|out| print_why(out, "gemini", "cccc33", Some(&report), &[]));
        assert!(by_id.contains("…BAD1"));
        let offline = text(|out| print_why(out, "gemini", "BAD1", None, &[record]));
        assert!(offline.contains("not answering"));
        assert!(offline.contains("Last 1 calls"));
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(seconds(42), "42s");
        assert_eq!(seconds(125), "2m 05s");
        assert_eq!(seconds(7300), "2h 01m");
    }

    #[test]
    fn a_server_on_every_address_is_asked_locally() {
        let settings = Settings::from_lookup(|name| match name {
            "GW_HOST" => Some("0.0.0.0".into()),
            "GW_ALLOW_NON_LOCAL" => Some("true".into()),
            "GW_PORT" => Some("9000".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(server_url(&settings), "http://127.0.0.1:9000");
    }
}
