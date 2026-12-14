//! The in-process store. Same behaviour as Redis (see `pick.lua`), kept in a map
//! behind a lock. Entries carry their own expiry time, checked against `now`.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};

use super::names;
use super::{Cooldown, KeyState, Pick, PickRequest, Store, StoreError, stored_seconds};
use crate::constants::{
    DAY_COUNTER_TTL_SECONDS, MINUTE_COUNTER_TTL_SECONDS, STREAK_MEMORY_SECONDS,
};
use crate::service::FailureReason;

#[derive(Clone, Copy)]
struct Rest {
    reason: FailureReason,
    since_ms: i64,
    until_ms: i64,
}

#[derive(Default)]
struct State {
    rests: HashMap<String, Rest>,
    /// name -> (count, expires_ms)
    counters: HashMap<String, (u64, i64)>,
    round_robin: HashMap<String, u64>,
}

impl State {
    fn count(&self, name: &str, now_ms: i64) -> u64 {
        match self.counters.get(name) {
            Some(&(count, expires)) if expires > now_ms => count,
            _ => 0,
        }
    }

    fn increment(&mut self, name: String, now_ms: i64, ttl_seconds: u64) -> u64 {
        let count = self.count(&name, now_ms) + 1;
        self.counters
            .insert(name, (count, now_ms + ttl_seconds as i64 * 1000));
        count
    }

    fn rest_until(&self, name: &str, now_ms: i64) -> i64 {
        match self.rests.get(name) {
            Some(rest) if rest.until_ms > now_ms => rest.until_ms,
            _ => 0,
        }
    }

    fn forget_expired(&mut self, now_ms: i64) {
        self.counters.retain(|_, (_, expires)| *expires > now_ms);
        self.rests.retain(|_, rest| rest.until_ms > now_ms);
    }
}

#[derive(Default)]
pub struct MemoryStore {
    state: Mutex<State>,
}

impl MemoryStore {
    pub fn new() -> MemoryStore {
        MemoryStore::default()
    }
}

#[async_trait]
impl Store for MemoryStore {
    async fn pick(&self, req: &PickRequest<'_>) -> Result<Pick, StoreError> {
        let mut state = self.state.lock().unwrap();
        let now = req.now.timestamp_millis();
        state.forget_expired(now);
        if req.keys.is_empty() {
            return Ok(Pick::Wait(Duration::from_secs(60)));
        }
        let res = names::resource(req.resource);
        let (minute, minute_end) = names::minute(now);
        let reset_at = req.next_reset.timestamp_millis();

        let start = {
            let position = state
                .round_robin
                .entry(names::round_robin(req.service, res))
                .or_insert(0);
            *position += 1;
            *position
        };

        let mut best_wait: Option<i64> = None;
        for i in 0..req.keys.len() {
            let key = &req.keys[((start as usize) + i) % req.keys.len()];
            let resting = state
                .rest_until(&names::cooldown(req.service, key, None), now)
                .max(state.rest_until(&names::cooldown(req.service, key, Some(res)), now));
            let rpm_name = names::per_minute(req.service, minute, key, res);
            let rpd_name = names::per_day(req.service, req.day, key, res);

            let wait = if resting > now {
                resting - now
            } else if req
                .limit
                .requests_per_minute
                .is_some_and(|max| state.count(&rpm_name, now) >= u64::from(max))
            {
                minute_end - now
            } else if req
                .limit
                .requests_per_day
                .is_some_and(|max| state.count(&rpd_name, now) >= u64::from(max))
            {
                reset_at - now
            } else {
                state.increment(rpm_name, now, MINUTE_COUNTER_TTL_SECONDS);
                state.increment(rpd_name, now, DAY_COUNTER_TTL_SECONDS);
                return Ok(Pick::Key(key.clone()));
            };
            best_wait = Some(best_wait.map_or(wait, |b| b.min(wait)));
        }
        let wait_ms = best_wait.unwrap_or(1000).max(1) as u64;
        Ok(Pick::Wait(Duration::from_millis(wait_ms)))
    }

    async fn note_failure(
        &self,
        service: &str,
        key_id: &str,
        resource: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<u32, StoreError> {
        let mut state = self.state.lock().unwrap();
        let count = state.increment(
            names::streak(service, key_id, resource),
            now.timestamp_millis(),
            STREAK_MEMORY_SECONDS,
        );
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    async fn note_success(
        &self,
        service: &str,
        key_id: &str,
        resource: Option<&str>,
    ) -> Result<(), StoreError> {
        let mut state = self.state.lock().unwrap();
        state
            .counters
            .remove(&names::streak(service, key_id, resource));
        Ok(())
    }

    async fn set_cooldown(
        &self,
        service: &str,
        key_id: &str,
        resource: Option<&str>,
        reason: FailureReason,
        seconds: u64,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let seconds = stored_seconds(seconds);
        if seconds == 0 {
            return Ok(());
        }
        let now = now.timestamp_millis();
        let until = now + seconds as i64 * 1000;
        let mut state = self.state.lock().unwrap();
        let name = names::cooldown(service, key_id, resource);
        if until > state.rest_until(&name, now) {
            state.rests.insert(
                name,
                Rest {
                    reason,
                    since_ms: now,
                    until_ms: until,
                },
            );
        }
        Ok(())
    }

    async fn key_states(
        &self,
        service: &str,
        key_ids: &[String],
        day: &str,
        now: DateTime<Utc>,
    ) -> Result<Vec<KeyState>, StoreError> {
        let state = self.state.lock().unwrap();
        let now_ms = now.timestamp_millis();
        let mut states = Vec::new();
        for key in key_ids {
            let mut cooldowns = Vec::new();
            let whole = names::cooldown(service, key, None);
            let prefix = names::resource_cooldowns_pattern(service, key);
            let prefix = prefix.trim_end_matches('*');
            for (name, rest) in &state.rests {
                if rest.until_ms <= now_ms {
                    continue;
                }
                let resource = if *name == whole {
                    None
                } else if let Some(r) = name.strip_prefix(prefix) {
                    Some(r.to_string())
                } else {
                    continue;
                };
                cooldowns.push(to_cooldown(resource, rest));
            }
            cooldowns.sort_by(|a, b| a.resource.cmp(&b.resource));

            let day_prefix = names::per_day_pattern(service, day, key);
            let day_prefix = day_prefix.trim_end_matches('*');
            let used_today: BTreeMap<String, u64> = state
                .counters
                .iter()
                .filter(|(_, (_, expires))| *expires > now_ms)
                .filter_map(|(name, (count, _))| {
                    name.strip_prefix(day_prefix)
                        .map(|r| (r.to_string(), *count))
                })
                .collect();
            states.push(KeyState {
                key_id: key.clone(),
                cooldowns,
                used_today,
            });
        }
        Ok(states)
    }

    async fn ping(&self) -> Result<(), StoreError> {
        Ok(())
    }
}

fn to_cooldown(resource: Option<String>, rest: &Rest) -> Cooldown {
    let time = |ms| DateTime::from_timestamp_millis(ms).unwrap_or_default();
    Cooldown {
        resource,
        reason: rest.reason,
        since: time(rest.since_ms),
        until: time(rest.until_ms),
    }
}
