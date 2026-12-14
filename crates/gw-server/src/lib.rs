//! gw-server: the HTTP layer. Turns requests into calls on gw-core and gw-core's
//! errors into HTTP responses. Kept as a library (plus a thin `main.rs`) so tests can
//! build the router in-process without opening a socket.

pub mod api_error; // gateway errors as HTTP responses
pub mod app; // the router
pub mod commands; // what `gw service` and `gw keys` do
pub mod constants; // fixed values of this crate
pub mod proxy; // forwarding requests to vendors with a pooled key
pub mod status; // GET /_gw/status: which keys rest, and why
pub mod templates; // built-in service YAML
