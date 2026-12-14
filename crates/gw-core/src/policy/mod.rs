//! Decisions, with no network and no storage: pure functions that are easy to test.
//!
//! - `classify.rs` "what does this error response mean?"
//! - `backoff.rs`  "how long should the key rest?" (and the one 1-hour clamp)
//! - `day.rs`      "which day is it for this service, and when does it reset?"
//! - `resource.rs` "which model is this request for?"
//! - `usage.rs`    "how much did this call use?"

mod backoff;
mod classify;
mod day;
mod resource;
mod usage;

pub use backoff::{clamp_cooldown, cooldown_seconds, growing_backoff, random_jitter};
pub use classify::{Classifier, Failure, Outcome};
pub use day::{day_id, next_reset};
pub use resource::ResourceFinder;
pub use usage::{needs_body, read_usage};

use crate::service::ServiceConfig;

/// A service's rules made ready to use: patterns compiled once, at load time.
pub struct ServiceRules {
    pub classifier: Classifier,
    pub resource: ResourceFinder,
}

impl ServiceRules {
    pub fn new(config: &ServiceConfig) -> Result<ServiceRules, regex::Error> {
        Ok(ServiceRules {
            classifier: Classifier::new(&config.errors)?,
            resource: ResourceFinder::new(&config.resource)?,
        })
    }
}
