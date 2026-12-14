//! Process settings, read from environment variables (all optional, all prefixed GW_).
//!
//! | variable            | default                       | meaning                                  |
//! |---------------------|-------------------------------|------------------------------------------|
//! | GW_HOST             | 127.0.0.1                     | address to listen on                     |
//! | GW_PORT             | 8080                          | port to listen on                        |
//! | GW_REDIS_URL        | redis://127.0.0.1:6379/0      | shared state store                       |
//! | GW_ALLOW_NON_LOCAL  | false                         | allow listening on a non-loopback address|
//!
//! Local-only is a design decision: there is no caller auth, so the server
//! refuses to listen on a non-loopback address unless the operator opts in explicitly
//! (a container needs 0.0.0.0 inside it; publish the port on 127.0.0.1 from outside).

use std::net::{IpAddr, SocketAddr};

use thiserror::Error;

use crate::constants::{
    DEFAULT_HOST, DEFAULT_PORT, DEFAULT_REDIS_URL, ENV_ALLOW_NON_LOCAL, ENV_HOST, ENV_PORT,
    ENV_REDIS_URL, ENV_STORE,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub host: IpAddr,
    pub port: u16,
    pub redis_url: String,
    pub store: StoreKind,
}

/// Where the gateway keeps its memory of resting keys (`GW_STORE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreKind {
    /// Redis: survives restarts; the default.
    Redis,
    /// Inside the gateway process: nothing to install, forgotten on restart.
    Memory,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("GW_HOST `{0}` is not a valid IP address")]
    InvalidHost(String),
    #[error("GW_PORT `{0}` is not a valid port (0-65535)")]
    InvalidPort(String),
    #[error(
        "GW_HOST {0} is not a loopback address and the gateway has no caller auth; \
         set GW_ALLOW_NON_LOCAL=true if you really mean it"
    )]
    NonLocalHost(IpAddr),
    #[error("GW_STORE `{0}` is not `redis` or `memory`")]
    InvalidStore(String),
}

impl Settings {
    pub fn from_env() -> Result<Settings, ConfigError> {
        Settings::from_lookup(|name| std::env::var(name).ok())
    }

    /// Build settings from any "name -> value" lookup. Taking a closure (instead of
    /// reading `std::env` directly) lets tests supply values without touching the real
    /// environment, which is global and shared between test threads.
    ///
    /// Rules: apply the defaults from the table above; parse host and port (return
    /// the matching `ConfigError` on failure); if the host is not loopback
    /// (`IpAddr::is_loopback`), return `NonLocalHost` unless GW_ALLOW_NON_LOCAL is
    /// "true" or "1".
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Settings, ConfigError> {
        let host = match lookup(ENV_HOST) {
            Some(raw) => raw.parse().map_err(|_| ConfigError::InvalidHost(raw))?,
            None => DEFAULT_HOST,
        };

        let port = match lookup(ENV_PORT) {
            Some(raw) => raw.parse().map_err(|_| ConfigError::InvalidPort(raw))?,
            None => DEFAULT_PORT,
        };

        let redis_url = lookup(ENV_REDIS_URL).unwrap_or_else(|| DEFAULT_REDIS_URL.to_string());

        let allow_non_local = matches!(
            lookup(ENV_ALLOW_NON_LOCAL).as_deref(),
            Some("true") | Some("1")
        );
        if !host.is_loopback() && !allow_non_local {
            return Err(ConfigError::NonLocalHost(host));
        }

        let store = match lookup(ENV_STORE).as_deref() {
            None | Some("redis") => StoreKind::Redis,
            Some("memory") => StoreKind::Memory,
            Some(other) => return Err(ConfigError::InvalidStore(other.to_string())),
        };

        Ok(Settings {
            host,
            port,
            redis_url,
            store,
        })
    }

    pub fn addr(&self) -> SocketAddr {
        SocketAddr::new(self.host, self.port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn settings(pairs: &[(&str, &str)]) -> Result<Settings, ConfigError> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Settings::from_lookup(|name| map.get(name).cloned())
    }

    #[test]
    fn defaults_are_local_only_on_8080() {
        let s = settings(&[]).unwrap();
        assert_eq!(s.addr(), "127.0.0.1:8080".parse().unwrap());
        assert_eq!(s.redis_url, "redis://127.0.0.1:6379/0");
    }

    #[test]
    fn port_and_redis_url_can_be_overridden() {
        let s = settings(&[
            ("GW_PORT", "9000"),
            ("GW_REDIS_URL", "redis://redis:6379/1"),
        ])
        .unwrap();
        assert_eq!(s.port, 9000);
        assert_eq!(s.redis_url, "redis://redis:6379/1");
    }

    #[test]
    fn invalid_port_is_an_error() {
        assert_eq!(
            settings(&[("GW_PORT", "abc")]),
            Err(ConfigError::InvalidPort("abc".into()))
        );
        assert!(settings(&[("GW_PORT", "70000")]).is_err());
    }

    #[test]
    fn invalid_host_is_an_error() {
        assert_eq!(
            settings(&[("GW_HOST", "not-an-ip")]),
            Err(ConfigError::InvalidHost("not-an-ip".into()))
        );
    }

    #[test]
    fn store_is_redis_unless_memory_is_asked_for() {
        assert_eq!(settings(&[]).unwrap().store, StoreKind::Redis);
        let memory = settings(&[("GW_STORE", "memory")]).unwrap();
        assert_eq!(memory.store, StoreKind::Memory);
        assert_eq!(
            settings(&[("GW_STORE", "disk")]),
            Err(ConfigError::InvalidStore("disk".into()))
        );
    }

    #[test]
    fn ipv6_loopback_is_allowed() {
        assert!(settings(&[("GW_HOST", "::1")]).is_ok());
    }

    #[test]
    fn non_loopback_host_is_refused_by_default() {
        assert_eq!(
            settings(&[("GW_HOST", "0.0.0.0")]),
            Err(ConfigError::NonLocalHost("0.0.0.0".parse().unwrap()))
        );
    }

    #[test]
    fn non_loopback_host_needs_explicit_opt_in() {
        let s = settings(&[("GW_HOST", "0.0.0.0"), ("GW_ALLOW_NON_LOCAL", "true")]).unwrap();
        assert_eq!(s.host, "0.0.0.0".parse::<IpAddr>().unwrap());
        assert!(settings(&[("GW_HOST", "0.0.0.0"), ("GW_ALLOW_NON_LOCAL", "1")]).is_ok());
        assert!(settings(&[("GW_HOST", "0.0.0.0"), ("GW_ALLOW_NON_LOCAL", "no")]).is_err());
    }
}
