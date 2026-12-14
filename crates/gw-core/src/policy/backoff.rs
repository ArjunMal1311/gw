//! How long a key rests after a failure.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::constants::{
    BACKOFF_BASE_HIGH_DEMAND_SECONDS, BACKOFF_BASE_RATE_LIMIT_SECONDS, BACKOFF_JITTER_FRACTION,
    LONG_COOLDOWN_SECONDS, MAX_BACKOFF_SECONDS, MAX_BACKOFF_STREAK, MAX_COOLDOWN_SECONDS,
};
use crate::service::FailureReason;

use super::Failure;

/// THE clamp (hard rule): every cooldown passes through here before it is stored.
/// Rounds up to whole seconds, at least 1, at most 1 hour. Nonsense input means 0.
pub fn clamp_cooldown(seconds: f64) -> u64 {
    if !seconds.is_finite() || seconds <= 0.0 {
        return 0;
    }
    (seconds.ceil() as u64).clamp(1, MAX_COOLDOWN_SECONDS)
}

/// `base`, doubled for each failure in a row after the first, plus some jitter.
/// `jitter` is a number from 0 to 1 (tests pass a fixed one).
pub fn growing_backoff(base: f64, streak: u32, jitter: f64) -> f64 {
    let doublings = streak.clamp(1, MAX_BACKOFF_STREAK) - 1;
    let delay = (base * 2f64.powi(doublings as i32)).min(MAX_BACKOFF_SECONDS);
    let extra = delay * BACKOFF_JITTER_FRACTION * jitter.clamp(0.0, 1.0);
    (delay + extra).min(MAX_BACKOFF_SECONDS)
}

/// The rest for one failure, already clamped. `streak` counts failures in a row on the
/// same key and resource, this one included.
///
/// Order of preference: a fixed time from the service file, then what the vendor asked
/// for, then a default for the kind of failure. `unknown` never rests a key (hard rule).
pub fn cooldown_seconds(failure: &Failure, streak: u32, jitter: f64) -> u64 {
    let seconds = match failure.reason {
        FailureReason::Unknown => return 0,
        _ if failure.fixed_cooldown.is_some() => failure.fixed_cooldown.unwrap_or(0) as f64,
        _ if failure.vendor_retry_after.is_some() => failure.vendor_retry_after.unwrap_or(0.0),
        FailureReason::AuthDead | FailureReason::QuotaExhausted | FailureReason::NotFound => {
            LONG_COOLDOWN_SECONDS as f64
        }
        FailureReason::RateLimit => {
            growing_backoff(BACKOFF_BASE_RATE_LIMIT_SECONDS, streak, jitter)
        }
        FailureReason::HighDemand => {
            growing_backoff(BACKOFF_BASE_HIGH_DEMAND_SECONDS, streak, jitter)
        }
    };
    clamp_cooldown(seconds)
}

/// A number from 0 to 1 that differs from call to call. Good enough for jitter, which
/// only has to stop keys coming back in lockstep.
pub fn random_jitter() -> f64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    f64::from(nanos % 1000) / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::Scope;

    fn failure(reason: FailureReason) -> Failure {
        Failure {
            reason,
            scope: Scope::KeyResource,
            fixed_cooldown: None,
            vendor_retry_after: None,
            rule: Some(0),
        }
    }

    #[test]
    fn the_clamp_never_exceeds_one_hour() {
        assert_eq!(clamp_cooldown(21_600.0), 3600);
        assert_eq!(clamp_cooldown(0.2), 1);
        assert_eq!(clamp_cooldown(-5.0), 0);
        assert_eq!(clamp_cooldown(f64::NAN), 0);
        assert_eq!(clamp_cooldown(f64::INFINITY), 0);
    }

    #[test]
    fn backoff_doubles_then_stops_growing() {
        assert_eq!(growing_backoff(30.0, 1, 0.0), 30.0);
        assert_eq!(growing_backoff(30.0, 2, 0.0), 60.0);
        assert_eq!(growing_backoff(30.0, 3, 0.0), 120.0);
        assert_eq!(growing_backoff(30.0, 50, 0.0), MAX_BACKOFF_SECONDS);
        assert_eq!(growing_backoff(30.0, 0, 0.0), 30.0);
        assert_eq!(growing_backoff(8.0, 1, 1.0), 10.0); // 25% jitter at most
    }

    #[test]
    fn unknown_never_rests_a_key() {
        let mut f = failure(FailureReason::Unknown);
        f.fixed_cooldown = Some(60);
        assert_eq!(cooldown_seconds(&f, 3, 0.5), 0);
    }

    #[test]
    fn fixed_time_beats_vendor_time_beats_default() {
        let mut f = failure(FailureReason::RateLimit);
        assert_eq!(cooldown_seconds(&f, 1, 0.0), 30);
        f.vendor_retry_after = Some(12.4);
        assert_eq!(cooldown_seconds(&f, 1, 0.0), 13);
        f.fixed_cooldown = Some(2);
        assert_eq!(cooldown_seconds(&f, 1, 0.0), 2);
    }

    #[test]
    fn lasting_failures_rest_for_the_long_time_but_never_past_the_cap() {
        for reason in [
            FailureReason::AuthDead,
            FailureReason::QuotaExhausted,
            FailureReason::NotFound,
        ] {
            assert_eq!(cooldown_seconds(&failure(reason), 1, 0.0), 3600);
        }
        let mut f = failure(FailureReason::RateLimit);
        f.vendor_retry_after = Some(99_999.0);
        assert_eq!(cooldown_seconds(&f, 1, 0.0), 3600);
    }

    #[test]
    fn jitter_is_between_zero_and_one() {
        let j = random_jitter();
        assert!((0.0..1.0).contains(&j));
    }
}
