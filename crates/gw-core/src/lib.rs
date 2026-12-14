//! gw-core: the platform-agnostic heart of the gateway.
//!
//! Rule: nothing in this crate may know about a specific vendor (Gemini, ElevenLabs…)
//! or about HTTP frameworks. It deals in credentials, limits, cooldowns and outcomes.

pub mod call_log; // one JSON line per vendor call, for `gw logs` and `gw why`
pub mod clock; // where "now" comes from (fake in tests)
pub mod config_dir; // services and keys on disk
pub mod constants; // every fixed value
pub mod credential; // one API key
pub mod error; // errors the gateway returns to callers
pub mod policy; // decisions: classify errors, backoff, days, models, usage
pub mod service; // what a service file may contain
pub mod settings; // process settings from the environment
pub mod store; // which keys rest and how much each was used (memory or Redis)
