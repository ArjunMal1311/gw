//! The Redis store. The interesting part, choosing a key, is `pick.lua`, run inside
//! Redis so it happens in one uninterruptible step.
//!
//! Times are passed in (`now`) and stored as numbers, so the logic matches the memory
//! store exactly. Redis's own expiry is only used to clean up afterwards.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use redis::aio::ConnectionManager;
use redis::{AsyncCommands, Script};

use super::names;
use super::{Cooldown, KeyState, Pick, PickRequest, Store, StoreError, stored_seconds};
use crate::constants::{
    DAY_COUNTER_TTL_SECONDS, MINUTE_COUNTER_TTL_SECONDS, STREAK_MEMORY_SECONDS,
};
use crate::service::FailureReason;

/// Extra time a finished cooldown stays in Redis before Redis deletes it.
const CLEANUP_SLACK_MS: i64 = 60_000;

pub struct RedisStore {
    connection: ConnectionManager,
    pick_script: Script,
    cooldown_script: Script,
}

impl RedisStore {
    pub async fn connect(url: &str) -> Result<RedisStore, StoreError> {
        let client = redis::Client::open(url).map_err(unavailable)?;
        let connection = ConnectionManager::new(client).await.map_err(unavailable)?;
        Ok(RedisStore {
            connection,
            pick_script: Script::new(include_str!("pick.lua")),
            cooldown_script: Script::new(include_str!("cooldown.lua")),
        })
    }

    /// Names matching a pattern, using SCAN (which, unlike KEYS, doesn't block Redis).
    async fn scan(&self, pattern: &str) -> Result<Vec<String>, StoreError> {
        let mut connection = self.connection.clone();
        let mut cursor: u64 = 0;
        let mut found = Vec::new();
        loop {
            let (next, batch): (u64, Vec<String>) = redis::cmd("SCAN")
                .arg(cursor)
                .arg("MATCH")
                .arg(pattern)
                .arg("COUNT")
                .arg(500)
                .query_async(&mut connection)
                .await
                .map_err(unavailable)?;
            found.extend(batch);
            if next == 0 {
                return Ok(found);
            }
            cursor = next;
        }
    }

    async fn read_cooldown(
        &self,
        name: &str,
        resource: Option<String>,
        now_ms: i64,
    ) -> Result<Option<Cooldown>, StoreError> {
        let mut connection = self.connection.clone();
        let fields: BTreeMap<String, String> =
            connection.hgetall(name).await.map_err(unavailable)?;
        let number = |field: &str| fields.get(field).and_then(|v| v.parse::<i64>().ok());
        let (Some(until), Some(since)) = (number("until_ms"), number("set_ms")) else {
            return Ok(None);
        };
        if until <= now_ms {
            return Ok(None);
        }
        let reason = fields
            .get("reason")
            .and_then(|r| FailureReason::parse(r))
            .unwrap_or(FailureReason::Unknown);
        let time = |ms| DateTime::from_timestamp_millis(ms).unwrap_or_default();
        Ok(Some(Cooldown {
            resource,
            reason,
            since: time(since),
            until: time(until),
        }))
    }
}

fn unavailable(e: redis::RedisError) -> StoreError {
    StoreError::Unavailable(e.to_string())
}

#[async_trait]
impl Store for RedisStore {
    async fn pick(&self, req: &PickRequest<'_>) -> Result<Pick, StoreError> {
        let now = req.now.timestamp_millis();
        let (minute, minute_end) = names::minute(now);
        let mut invocation = self.pick_script.prepare_invoke();
        invocation
            .arg(names::base(req.service))
            .arg(names::resource(req.resource))
            .arg(now)
            .arg(minute)
            .arg(minute_end)
            .arg(req.day)
            .arg(req.next_reset.timestamp_millis())
            .arg(req.limit.requests_per_minute.unwrap_or(0))
            .arg(req.limit.requests_per_day.unwrap_or(0))
            .arg(MINUTE_COUNTER_TTL_SECONDS)
            .arg(DAY_COUNTER_TTL_SECONDS);
        for key in req.keys {
            invocation.arg(key);
        }
        let mut connection = self.connection.clone();
        let (kind, value): (String, String) = invocation
            .invoke_async(&mut connection)
            .await
            .map_err(unavailable)?;
        match kind.as_str() {
            "key" => Ok(Pick::Key(value)),
            "wait" => {
                let ms = value
                    .parse::<u64>()
                    .map_err(|_| StoreError::Unexpected(format!("wait `{value}`")))?;
                Ok(Pick::Wait(Duration::from_millis(ms.max(1))))
            }
            other => Err(StoreError::Unexpected(format!("pick answered `{other}`"))),
        }
    }

    async fn note_failure(
        &self,
        service: &str,
        key_id: &str,
        resource: Option<&str>,
        _now: DateTime<Utc>,
    ) -> Result<u32, StoreError> {
        let name = names::streak(service, key_id, resource);
        let mut connection = self.connection.clone();
        let (count,): (u64,) = redis::pipe()
            .atomic()
            .incr(&name, 1)
            .expire(&name, STREAK_MEMORY_SECONDS as i64)
            .ignore()
            .query_async(&mut connection)
            .await
            .map_err(unavailable)?;
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    async fn note_success(
        &self,
        service: &str,
        key_id: &str,
        resource: Option<&str>,
    ) -> Result<(), StoreError> {
        let mut connection = self.connection.clone();
        let _: () = connection
            .del(names::streak(service, key_id, resource))
            .await
            .map_err(unavailable)?;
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
        let duration_ms = seconds as i64 * 1000;
        let mut connection = self.connection.clone();
        let _: i64 = self
            .cooldown_script
            .key(names::cooldown(service, key_id, resource))
            .arg(now + duration_ms)
            .arg(reason.as_str())
            .arg(now)
            .arg(duration_ms + CLEANUP_SLACK_MS)
            .invoke_async(&mut connection)
            .await
            .map_err(unavailable)?;
        Ok(())
    }

    async fn key_states(
        &self,
        service: &str,
        key_ids: &[String],
        day: &str,
        now: DateTime<Utc>,
    ) -> Result<Vec<KeyState>, StoreError> {
        let now_ms = now.timestamp_millis();
        let mut states = Vec::new();
        for key in key_ids {
            let mut cooldowns = Vec::new();
            if let Some(c) = self
                .read_cooldown(&names::cooldown(service, key, None), None, now_ms)
                .await?
            {
                cooldowns.push(c);
            }
            let pattern = names::resource_cooldowns_pattern(service, key);
            let prefix = pattern.trim_end_matches('*');
            let mut found = self.scan(&pattern).await?;
            found.sort();
            for name in found {
                let resource = name.strip_prefix(prefix).map(String::from);
                if let Some(c) = self.read_cooldown(&name, resource, now_ms).await? {
                    cooldowns.push(c);
                }
            }

            let pattern = names::per_day_pattern(service, day, key);
            let prefix = pattern.trim_end_matches('*');
            let mut used_today = BTreeMap::new();
            let mut connection = self.connection.clone();
            for name in self.scan(&pattern).await? {
                let count: Option<u64> = connection.get(&name).await.map_err(unavailable)?;
                if let (Some(resource), Some(count)) = (name.strip_prefix(prefix), count) {
                    used_today.insert(resource.to_string(), count);
                }
            }
            states.push(KeyState {
                key_id: key.clone(),
                cooldowns,
                used_today,
            });
        }
        Ok(states)
    }

    async fn ping(&self) -> Result<(), StoreError> {
        let mut connection = self.connection.clone();
        let _: String = redis::cmd("PING")
            .query_async(&mut connection)
            .await
            .map_err(unavailable)?;
        Ok(())
    }
}
