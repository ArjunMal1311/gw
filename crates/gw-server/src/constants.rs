//! Fixed values of the HTTP layer and the command line. Core values are in
//! `gw_core::constants`.

pub const HEALTH_PATH: &str = "/health";

/// Set on every error the gateway itself produces, so callers can tell it from a
/// vendor's error.
pub const HEADER_GW_ERROR: &str = "x-gw-error";

/// Every gateway header starts with this. Callers' `x-gw-*` headers are never forwarded.
pub const GW_HEADER_PREFIX: &str = "x-gw-";
/// Request: longest wait for a free key, like `30s` or `500ms`.
pub const HEADER_GW_WAIT: &str = "x-gw-wait";
/// Response: last 4 characters of the key that answered.
pub const HEADER_GW_KEY: &str = "x-gw-key";
/// Response: id of the key that answered. Request: send it back to use that same key
/// (key affinity: a job started with one key is polled and downloaded with that key).
pub const HEADER_GW_KEY_ID: &str = "x-gw-key-id";
/// Response: how many keys were tried.
pub const HEADER_GW_ATTEMPTS: &str = "x-gw-attempts";
/// Response: the model (resource) the request was counted against.
pub const HEADER_GW_RESOURCE: &str = "x-gw-resource";
/// Response: why the vendor's error was classified as it was (when passed through).
pub const HEADER_GW_FAILURE: &str = "x-gw-failure";

/// The proxy route: `/{service}/{vendor path}`.
pub const PROXY_ROUTE: &str = "/{service}/{*rest}";
/// How long to wait for a connection to the vendor (the whole call has the service's
/// own `timeout_seconds`).
pub const CONNECT_TIMEOUT_SECONDS: u64 = 10;

/// The status endpoint `gw status` and `gw why` read. Service names start with a letter
/// or digit, so this never clashes with a service.
pub const STATUS_PATH: &str = "/_gw/status";
/// How long `gw status` waits for the server.
pub const STATUS_FETCH_TIMEOUT_SECONDS: u64 = 5;
/// Lines shown by `gw logs` unless `-n` says otherwise.
pub const DEFAULT_LOG_LINES: usize = 20;
/// Calls listed by `gw why`.
pub const WHY_LOG_LINES: usize = 10;

pub const KEY_PROMPT: &str = "API key (input hidden): ";
pub const NO_SERVICES_HINT: &str = "no services yet; try `gw service add gemini`";
pub const DEFAULT_LOG_FILTER: &str = "info";
