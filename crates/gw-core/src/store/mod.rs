//! The store: the gateway's memory of which keys are resting and how much each has been
//! used. Two versions behave identically (the same tests run against both):
//!
//! - `memory.rs` keeps everything in this process. Fine for one gateway on one machine;
//!   forgotten on restart.
//! - `redis.rs`  keeps it in Redis, so it survives restarts and `gw status` can read it.
//!
//! Keys are only ever named by their id (a hash), never by the key itself.
//!
//! Every method takes `now` instead of reading the clock, so tests can fake time.

mod memory;
mod names;
mod redis;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::Serialize;
use thiserror::Error;

use crate::service::{FailureReason, Limit};

pub use memory::MemoryStore;
pub use redis::RedisStore;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("store unavailable: {0}")]
    Unavailable(String),
    #[error("store returned something unexpected: {0}")]
    Unexpected(String),
}

/// Everything needed to choose a key for one request.
pub struct PickRequest<'a> {
    pub service: &'a str,
    /// The model (or other resource) asked for, if the service has one.
    pub resource: Option<&'a str>,
    /// Ids of the keys that may be used, in their configured order.
    pub keys: &'a [String],
    /// Limits for this resource.
    pub limit: Limit,
    pub now: DateTime<Utc>,
    /// The service's current day (see `policy::day_id`).
    pub day: &'a str,
    /// When that day ends (see `policy::next_reset`).
    pub next_reset: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    /// Use this key. Its counters have already been increased.
    Key(String),
    /// No key is free; the soonest one frees up after this long.
    Wait(Duration),
}

/// A rest a key is taking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Cooldown {
    /// `None`: the whole key rests. `Some(model)`: only for that model.
    pub resource: Option<String>,
    pub reason: FailureReason,
    pub since: DateTime<Utc>,
    pub until: DateTime<Utc>,
}

/// What the store knows about one key, for `gw status` and `gw why`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KeyState {
    pub key_id: String,
    /// Only rests that have not ended yet.
    pub cooldowns: Vec<Cooldown>,
    /// Calls sent today, per resource (`-` means "no resource").
    pub used_today: BTreeMap<String, u64>,
}

#[async_trait]
pub trait Store: Send + Sync {
    /// Choose a free key and count the call against it, in one step, so two requests
    /// at the same moment can never both take the last free slot. Keys are tried in
    /// turn (round robin) so the load spreads out.
    async fn pick(&self, request: &PickRequest<'_>) -> Result<Pick, StoreError>;

    /// Count one more failure in a row for this key and resource; returns the new count.
    async fn note_failure(
        &self,
        service: &str,
        key_id: &str,
        resource: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<u32, StoreError>;

    /// A success ends the run of failures.
    async fn note_success(
        &self,
        service: &str,
        key_id: &str,
        resource: Option<&str>,
    ) -> Result<(), StoreError>;

    /// Rest a key (`resource: None`) or one key-and-resource pair. Goes through the one
    /// 1-hour clamp, and never shortens a rest that is already longer.
    async fn set_cooldown(
        &self,
        service: &str,
        key_id: &str,
        resource: Option<&str>,
        reason: FailureReason,
        seconds: u64,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError>;

    async fn key_states(
        &self,
        service: &str,
        key_ids: &[String],
        day: &str,
        now: DateTime<Utc>,
    ) -> Result<Vec<KeyState>, StoreError>;

    async fn ping(&self) -> Result<(), StoreError>;
}

/// The rest actually stored for a requested number of seconds: the one clamp.
fn stored_seconds(seconds: u64) -> u64 {
    crate::policy::clamp_cooldown(seconds as f64)
}
