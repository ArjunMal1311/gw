//! Every fixed value of the core, in one place.
//!
//! Nothing about a particular vendor belongs here: URLs, limits and reset times of
//! Gemini, ElevenLabs and friends live in their service YAML files.

use std::net::{IpAddr, Ipv4Addr};

// ---- process settings: defaults ----

pub const DEFAULT_HOST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST); // 127.0.0.1
pub const DEFAULT_PORT: u16 = 8080;
pub const DEFAULT_REDIS_URL: &str = "redis://127.0.0.1:6379/0";

// ---- environment variables ----

pub const ENV_HOST: &str = "GW_HOST";
pub const ENV_PORT: &str = "GW_PORT";
pub const ENV_REDIS_URL: &str = "GW_REDIS_URL";
pub const ENV_ALLOW_NON_LOCAL: &str = "GW_ALLOW_NON_LOCAL";
pub const ENV_CONFIG_DIR: &str = "GW_CONFIG_DIR";
pub const ENV_XDG_CONFIG_HOME: &str = "XDG_CONFIG_HOME";
pub const ENV_HOME: &str = "HOME";

// ---- config folder layout ----

/// Folder name used under `$XDG_CONFIG_HOME` or `$HOME/.config`.
pub const APP_DIR_NAME: &str = "gw";
pub const SERVICES_DIR: &str = "services";
pub const KEYS_DIR: &str = "keys";
pub const CONFIG_EXTENSION: &str = "yaml";
/// Unix permissions: only the owner may enter the folder.
pub const PRIVATE_DIR_MODE: u32 = 0o700;
/// Unix permissions: only the owner may read or write the file.
pub const PRIVATE_FILE_MODE: u32 = 0o600;

// ---- service definitions ----

/// The longest any cooldown may be (a hard rule).
pub const MAX_COOLDOWN_SECONDS: u64 = 3600;
/// Upstream call timeout when a service file does not set one.
pub const DEFAULT_TIMEOUT_SECONDS: u64 = 120;
pub const MAX_SERVICE_NAME_LENGTH: usize = 40;
/// Names that would collide with the gateway's own routes.
pub const RESERVED_SERVICE_NAMES: [&str; 2] = ["health", "jobs"];

// ---- keys ----

/// Shortest key accepted. Showing the last characters of anything shorter would give
/// away too much of it.
pub const MIN_KEY_LENGTH: usize = 8;
/// How many characters of a key may be shown (a hard rule).
pub const KEY_SUFFIX_LENGTH: usize = 4;
/// Bytes of the SHA-256 used as a key id (two hex characters each).
pub const KEY_ID_BYTES: usize = 8;
/// Shortest start of a key id accepted by `gw keys remove`.
pub const MIN_ID_PREFIX_LENGTH: usize = 4;

// ---- cooldowns and backoff (numbers ported from the Python service) ----

/// First rest after a rate-limit failure; doubles on each further failure in a row.
pub const BACKOFF_BASE_RATE_LIMIT_SECONDS: f64 = 30.0;
/// First rest after an overloaded-server failure; doubles the same way.
pub const BACKOFF_BASE_HIGH_DEMAND_SECONDS: f64 = 8.0;
/// Growing backoff never goes past this (fixed rule cooldowns may, up to the 1h cap).
pub const MAX_BACKOFF_SECONDS: f64 = 1000.0;
/// After this many failures in a row the backoff stops doubling.
pub const MAX_BACKOFF_STREAK: u32 = 8;
/// Up to this fraction is added at random, so keys don't all come back at once.
pub const BACKOFF_JITTER_FRACTION: f64 = 0.25;
/// How long a run of failures is remembered after the last one.
pub const STREAK_MEMORY_SECONDS: u64 = 3600;
/// Rest for failures that won't fix themselves soon (dead key, used-up quota,
/// missing model) when the service file sets no time.
pub const LONG_COOLDOWN_SECONDS: u64 = MAX_COOLDOWN_SECONDS;

// ---- resources (usually model names) ----

pub const MAX_RESOURCE_NAME_LENGTH: usize = 128;

// ---- store ----

/// Every store key starts with this, so gw never touches anybody else's Redis data.
pub const STORE_KEY_PREFIX: &str = "gw";
/// Stands for "no resource" inside store keys.
pub const NO_RESOURCE: &str = "-";
pub const MINUTE_COUNTER_TTL_SECONDS: u64 = 120;
/// Two days and an hour: long enough to read yesterday's count in any timezone.
pub const DAY_COUNTER_TTL_SECONDS: u64 = 2 * 86_400 + 3_600;
pub const ENV_STORE: &str = "GW_STORE";

// ---- proxy ----

/// How long a request may wait for a free key (hard rule: always bounded).
pub const DEFAULT_MAX_WAIT_SECONDS: u64 = 10;
/// The most a caller may ask for with `x-gw-wait`.
pub const MAX_ALLOWED_WAIT_SECONDS: u64 = 300;
/// Keys tried for one request before giving the caller the last answer.
pub const MAX_ATTEMPTS: u32 = 5;
/// Largest request body accepted.
pub const MAX_REQUEST_BYTES: usize = 64 * 1024 * 1024;
/// Largest error body read to classify it.
pub const MAX_ERROR_BODY_BYTES: usize = 4 * 1024 * 1024;
/// Largest successful JSON body read to record usage; bigger ones are streamed as-is.
pub const MAX_USAGE_BODY_BYTES: usize = 8 * 1024 * 1024;

// ---- call log ----

/// Where the call log goes: `GW_LOG_DIR`, else `$XDG_STATE_HOME/gw/logs`, else
/// `$HOME/.local/state/gw/logs`.
pub const ENV_LOG_DIR: &str = "GW_LOG_DIR";
pub const ENV_XDG_STATE_HOME: &str = "XDG_STATE_HOME";
pub const STATE_HOME_FALLBACK: &str = ".local/state";
pub const LOG_SUBDIR: &str = "logs";
/// One file per UTC day: `calls-2026-12-06.jsonl`.
pub const LOG_FILE_PREFIX: &str = "calls-";
pub const LOG_FILE_EXTENSION: &str = "jsonl";
