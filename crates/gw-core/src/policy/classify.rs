//! Turning a vendor's response into an outcome, using the service file's error rules.

use regex::Regex;

use crate::service::{ErrorRule, FailureReason, Scope, compile_pattern};

/// What one call to the vendor came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Any status below 400.
    Success,
    Failure(Failure),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub reason: FailureReason,
    pub scope: Scope,
    /// From the matching rule's `cooldown_seconds`.
    pub fixed_cooldown: Option<u64>,
    /// Seconds the vendor asked us to wait (rule pattern, else `Retry-After` header).
    pub vendor_retry_after: Option<f64>,
    /// Index of the matching rule; `None` if no rule matched.
    pub rule: Option<usize>,
}

struct CompiledRule {
    status: Vec<u16>,
    body: Option<Regex>,
    reason: FailureReason,
    scope: Scope,
    cooldown: Option<u64>,
    retry_after: Option<Regex>,
}

pub struct Classifier {
    rules: Vec<CompiledRule>,
}

impl Classifier {
    pub fn new(rules: &[ErrorRule]) -> Result<Classifier, regex::Error> {
        let compile = |p: &Option<String>| p.as_deref().map(compile_pattern).transpose();
        let rules = rules
            .iter()
            .map(|r| {
                Ok(CompiledRule {
                    status: r.status.clone(),
                    body: compile(&r.body_regex)?,
                    reason: r.reason,
                    scope: r.scope,
                    cooldown: r.cooldown_seconds,
                    retry_after: compile(&r.retry_after_regex)?,
                })
            })
            .collect::<Result<_, regex::Error>>()?;
        Ok(Classifier { rules })
    }

    /// First matching rule wins. An error status that no rule matches is `unknown`,
    /// which never rests a key.
    pub fn classify(&self, status: u16, body: &str, retry_after_header: Option<&str>) -> Outcome {
        if status < 400 {
            return Outcome::Success;
        }
        let header_seconds = retry_after_header.and_then(parse_seconds);
        for (index, rule) in self.rules.iter().enumerate() {
            let status_ok = rule.status.is_empty() || rule.status.contains(&status);
            let body_ok = rule.body.as_ref().is_none_or(|re| re.is_match(body));
            if status_ok && body_ok {
                let from_body = rule
                    .retry_after
                    .as_ref()
                    .and_then(|re| re.captures(body))
                    .and_then(|c| c.get(1))
                    .and_then(|m| parse_seconds(m.as_str()));
                return Outcome::Failure(Failure {
                    reason: rule.reason,
                    scope: rule.scope,
                    fixed_cooldown: rule.cooldown,
                    vendor_retry_after: from_body.or(header_seconds),
                    rule: Some(index),
                });
            }
        }
        Outcome::Failure(Failure {
            reason: FailureReason::Unknown,
            scope: Scope::Key,
            fixed_cooldown: None,
            vendor_retry_after: header_seconds,
            rule: None,
        })
    }
}

/// "12", "12.5" -> seconds. Anything else (such as an HTTP date) is ignored.
fn parse_seconds(text: &str) -> Option<f64> {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|s| s.is_finite() && *s >= 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::ServiceConfig;

    const SERVICE: &str = r#"
base_url: https://api.example.com
auth: {type: bearer}
errors:
  - {status: [403], body_regex: "file", reason: unknown, scope: key_resource}
  - {status: [401, 403], reason: auth_dead, scope: key}
  - {status: [429], body_regex: "per day", reason: quota_exhausted, scope: key_resource, cooldown_seconds: 3600}
  - {status: [429], reason: rate_limit, scope: key_resource, retry_after_regex: "retry in (\\d+(?:\\.\\d+)?)s"}
  - {body_regex: "overloaded", reason: high_demand, scope: key_resource}
"#;

    fn classifier() -> Classifier {
        Classifier::new(&ServiceConfig::parse(SERVICE).unwrap().errors).unwrap()
    }

    fn failure(status: u16, body: &str, header: Option<&str>) -> Failure {
        match classifier().classify(status, body, header) {
            Outcome::Failure(f) => f,
            Outcome::Success => panic!("expected a failure"),
        }
    }

    #[test]
    fn below_400_is_success() {
        assert_eq!(classifier().classify(200, "", None), Outcome::Success);
        assert_eq!(
            classifier().classify(302, "per day", None),
            Outcome::Success
        );
    }

    #[test]
    fn first_matching_rule_wins() {
        assert_eq!(
            failure(403, "no FILE access", None).reason,
            FailureReason::Unknown
        );
        assert_eq!(
            failure(403, "bad key", None).reason,
            FailureReason::AuthDead
        );
        assert_eq!(failure(403, "bad key", None).rule, Some(1));
    }

    #[test]
    fn body_patterns_ignore_case() {
        let f = failure(429, "Quota exceeded PER DAY", None);
        assert_eq!(f.reason, FailureReason::QuotaExhausted);
        assert_eq!(f.fixed_cooldown, Some(3600));
    }

    #[test]
    fn retry_time_comes_from_the_body_then_the_header() {
        assert_eq!(
            failure(429, "please retry in 7.5s", Some("3")).vendor_retry_after,
            Some(7.5)
        );
        assert_eq!(
            failure(429, "slow down", Some("3")).vendor_retry_after,
            Some(3.0)
        );
        assert_eq!(
            failure(429, "slow down", Some("Wed, 21 Oct 2015 07:28:00 GMT")).vendor_retry_after,
            None
        );
    }

    #[test]
    fn a_rule_without_status_matches_any_error_status() {
        assert_eq!(
            failure(503, "model is overloaded", None).reason,
            FailureReason::HighDemand
        );
    }

    #[test]
    fn unmatched_errors_are_unknown() {
        let f = failure(418, "teapot", None);
        assert_eq!(f.reason, FailureReason::Unknown);
        assert_eq!(f.rule, None);
    }
}
