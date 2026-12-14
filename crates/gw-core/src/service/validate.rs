//! Checks on a parsed service file: things the types alone cannot express.

use regex::{Regex, RegexBuilder};
use url::Url;

use super::{Auth, ResourceRule, ServiceConfig, ServiceError};
use crate::constants::{MAX_COOLDOWN_SECONDS, MAX_SERVICE_NAME_LENGTH, RESERVED_SERVICE_NAMES};

/// The one way patterns from service files are compiled.
pub fn compile_pattern(pattern: &str) -> Result<Regex, regex::Error> {
    RegexBuilder::new(pattern).case_insensitive(true).build()
}

pub fn validate_service_name(name: &str) -> Result<(), ServiceError> {
    let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_';
    let ok = !name.is_empty()
        && name.len() <= MAX_SERVICE_NAME_LENGTH
        && name.chars().all(allowed)
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && !RESERVED_SERVICE_NAMES.contains(&name);
    if ok {
        Ok(())
    } else {
        Err(ServiceError::Name(name.to_string()))
    }
}

fn invalid(message: impl Into<String>) -> ServiceError {
    ServiceError::Invalid(message.into())
}

/// A pattern that must compile and contain a capture group.
fn check_capturing(what: &str, pattern: &str) -> Result<(), ServiceError> {
    let regex = compile_pattern(pattern).map_err(|e| invalid(format!("{what}: {e}")))?;
    // Group 0 is the whole match, so "at least one capture group" means a length of 2.
    if regex.captures_len() < 2 {
        return Err(invalid(format!(
            "{what} needs a capture group, e.g. (\\d+)"
        )));
    }
    Ok(())
}

fn check_pointer(what: &str, pointer: &str) -> Result<(), ServiceError> {
    if pointer.starts_with('/') {
        Ok(())
    } else {
        Err(invalid(format!(
            "{what} must start with `/`, got `{pointer}`"
        )))
    }
}

impl ServiceConfig {
    pub(super) fn validate(&self) -> Result<(), ServiceError> {
        self.validate_base_url()?;
        self.validate_auth()?;
        self.validate_resource()?;
        self.validate_limits()?;
        self.validate_error_rules()?;
        self.validate_usage_rules()?;
        if self.timeout_seconds == 0 {
            return Err(invalid("timeout_seconds must be at least 1"));
        }
        Ok(())
    }

    fn validate_base_url(&self) -> Result<(), ServiceError> {
        // The URL itself is not echoed back: someone may have pasted a key into it.
        let url =
            Url::parse(&self.base_url).map_err(|e| invalid(format!("base_url is invalid: {e}")))?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
            return Err(invalid("base_url must be an http(s) URL with a host"));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(invalid("base_url must not contain credentials"));
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(invalid("base_url must not contain `?` or `#`"));
        }
        Ok(())
    }

    fn validate_auth(&self) -> Result<(), ServiceError> {
        if let Auth::Header { name } | Auth::Query { name } = &self.auth {
            let token = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
            if name.is_empty() || !name.chars().all(token) {
                return Err(invalid(format!("auth.name `{name}` is not a valid name")));
            }
        }
        Ok(())
    }

    fn validate_resource(&self) -> Result<(), ServiceError> {
        match &self.resource {
            ResourceRule::None => Ok(()),
            ResourceRule::Path { regex } => check_capturing("resource.regex", regex),
            ResourceRule::BodyJson { pointer } => check_pointer("resource.pointer", pointer),
        }
    }

    fn validate_limits(&self) -> Result<(), ServiceError> {
        let all_limits =
            std::iter::once(&self.limits.default).chain(self.limits.resources.values());
        for limit in all_limits {
            if limit.requests_per_minute == Some(0) || limit.requests_per_day == Some(0) {
                return Err(invalid(
                    "a limit of 0 would block every call; omit it instead",
                ));
            }
        }
        Ok(())
    }

    fn validate_error_rules(&self) -> Result<(), ServiceError> {
        for (index, rule) in self.errors.iter().enumerate() {
            let at = format!("errors[{index}]");
            if rule.status.is_empty() && rule.body_regex.is_none() {
                return Err(invalid(format!("{at} needs `status` or `body_regex`")));
            }
            if let Some(code) = rule.status.iter().find(|c| !(100..=599).contains(*c)) {
                return Err(invalid(format!("{at}: {code} is not an HTTP status")));
            }
            if let Some(pattern) = &rule.body_regex {
                compile_pattern(pattern).map_err(|e| invalid(format!("{at}.body_regex: {e}")))?;
            }
            if let Some(pattern) = &rule.retry_after_regex {
                check_capturing(&format!("{at}.retry_after_regex"), pattern)?;
            }
            if let Some(seconds) = rule.cooldown_seconds
                && !(1..=MAX_COOLDOWN_SECONDS).contains(&seconds)
            {
                return Err(invalid(format!(
                    "{at}.cooldown_seconds must be 1..={MAX_COOLDOWN_SECONDS}"
                )));
            }
        }
        Ok(())
    }

    fn validate_usage_rules(&self) -> Result<(), ServiceError> {
        for (index, rule) in self.usage.iter().enumerate() {
            let at = format!("usage[{index}]");
            if rule.unit.is_empty() {
                return Err(invalid(format!("{at}.unit is empty")));
            }
            match (&rule.body_pointer, rule.headers.is_empty()) {
                (Some(pointer), true) => check_pointer(&format!("{at}.body_pointer"), pointer)?,
                (None, false) => {}
                _ => {
                    return Err(invalid(format!(
                        "{at} needs exactly one of `body_pointer` or `headers`"
                    )));
                }
            }
        }
        Ok(())
    }
}
