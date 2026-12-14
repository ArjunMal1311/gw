//! A service definition: everything the gateway needs to know about one upstream API,
//! written as YAML so that adding a service needs no Rust.
//!
//! This module only *describes and validates*. Nothing here calls the service; the
//! proxy and the store apply the error rules, limits and reset times to real traffic.
//!
//! - `types.rs`    the parts of a service file
//! - `validate.rs` checks that go beyond "is it valid YAML"

mod types;
mod validate;

#[cfg(test)]
mod tests;

use serde::Deserialize;
use thiserror::Error;

use crate::constants::{DEFAULT_TIMEOUT_SECONDS, MAX_SERVICE_NAME_LENGTH};

// `pub use` re-exports, so callers write `gw_core::service::Auth` and need not know
// which file it lives in.
pub use types::{
    Auth, DailyReset, ErrorRule, FailureReason, Limit, Limits, ResourceRule, Scope, UsageRule,
};
pub use validate::{compile_pattern, validate_service_name};

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ServiceError {
    #[error("not a valid service file: {0}")]
    Yaml(String),
    #[error("{0}")]
    Invalid(String),
    #[error(
        "`{0}` is not a usable service name: use 1-{MAX_SERVICE_NAME_LENGTH} of a-z, 0-9, `-`, \
         `_`, starting with a letter or digit, and not `health` or `jobs`"
    )]
    Name(String),
}

/// One whole service file. `deny_unknown_fields` is used throughout so that a typo such
/// as `request_per_day` is an error instead of a silently ignored limit.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceConfig {
    pub base_url: String,
    pub auth: Auth,
    #[serde(default)]
    pub resource: ResourceRule,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub daily_reset: DailyReset,
    #[serde(default)]
    pub errors: Vec<ErrorRule>,
    #[serde(default)]
    pub usage: Vec<UsageRule>,
    /// True only if repeating a request is harmless; allows retrying timeouts and 5xx.
    #[serde(default)]
    pub idempotent: bool,
    #[serde(default = "default_timeout_seconds")]
    pub timeout_seconds: u64,
}

// serde wants a function here, not a constant.
fn default_timeout_seconds() -> u64 {
    DEFAULT_TIMEOUT_SECONDS
}

impl ServiceConfig {
    /// Parse and validate. A `ServiceConfig` obtained this way is known to be usable.
    pub fn parse(yaml: &str) -> Result<ServiceConfig, ServiceError> {
        let config: ServiceConfig =
            serde_yaml_ng::from_str(yaml).map_err(|e| ServiceError::Yaml(e.to_string()))?;
        config.validate()?;
        Ok(config)
    }
}
