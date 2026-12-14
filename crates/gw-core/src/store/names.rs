//! The names of everything in the store, in one place. `pick.lua` builds the same names;
//! keep the two in step.
//!
//! ```text
//! gw:<service>:cool:<key_id>                    whole key resting (until_ms, reason, set_ms)
//! gw:<service>:coolr:<key_id>:<resource>        key resting for one resource
//! gw:<service>:rpm:<minute>:<key_id>:<resource> calls in that minute
//! gw:<service>:rpd:<day>:<key_id>:<resource>    calls that day
//! gw:<service>:streak:<key_id>:<resource>       failures in a row
//! gw:<service>:rr:<resource>                    round-robin position
//! ```

use crate::constants::{NO_RESOURCE, STORE_KEY_PREFIX};

pub fn base(service: &str) -> String {
    format!("{STORE_KEY_PREFIX}:{service}")
}

pub fn resource(resource: Option<&str>) -> &str {
    resource.unwrap_or(NO_RESOURCE)
}

pub fn cooldown(service: &str, key_id: &str, res: Option<&str>) -> String {
    match res {
        None => format!("{}:cool:{key_id}", base(service)),
        Some(r) => format!("{}:coolr:{key_id}:{r}", base(service)),
    }
}

pub fn resource_cooldowns_pattern(service: &str, key_id: &str) -> String {
    format!("{}:coolr:{key_id}:*", base(service))
}

pub fn per_minute(service: &str, minute: i64, key_id: &str, res: &str) -> String {
    format!("{}:rpm:{minute}:{key_id}:{res}", base(service))
}

pub fn per_day(service: &str, day: &str, key_id: &str, res: &str) -> String {
    format!("{}:rpd:{day}:{key_id}:{res}", base(service))
}

pub fn per_day_pattern(service: &str, day: &str, key_id: &str) -> String {
    format!("{}:rpd:{day}:{key_id}:*", base(service))
}

pub fn streak(service: &str, key_id: &str, res: Option<&str>) -> String {
    format!("{}:streak:{key_id}:{}", base(service), resource(res))
}

pub fn round_robin(service: &str, res: &str) -> String {
    format!("{}:rr:{res}", base(service))
}

/// The minute a moment falls in, and when that minute ends (milliseconds).
pub fn minute(now_ms: i64) -> (i64, i64) {
    let minute = now_ms.div_euclid(60_000);
    (minute, (minute + 1) * 60_000)
}
