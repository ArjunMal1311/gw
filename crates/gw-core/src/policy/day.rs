//! Per-service days. A service's "day" starts at its reset time in its timezone
//! (Gemini: midnight Pacific), so daily counters line up with the vendor's.

use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, TimeZone, Utc};

use crate::service::DailyReset;

/// The service's current day, as `YYYY-MM-DD`. Used to name the daily counters.
pub fn day_id(reset: &DailyReset, now: DateTime<Utc>) -> String {
    current_day(reset, now).format("%Y-%m-%d").to_string()
}

/// When the current day ends and the daily counters start over.
pub fn next_reset(reset: &DailyReset, now: DateTime<Utc>) -> DateTime<Utc> {
    let next_day = current_day(reset, now) + Duration::days(1);
    to_utc(reset, next_day.and_time(reset.time))
}

fn current_day(reset: &DailyReset, now: DateTime<Utc>) -> NaiveDate {
    let local = now.with_timezone(&reset.timezone);
    let date = local.date_naive();
    if local.time() >= reset.time {
        date
    } else {
        date - Duration::days(1)
    }
}

/// A local time to UTC. Daylight-saving changes make some local times happen twice (take
/// the first) or not at all (move forward until one exists).
fn to_utc(reset: &DailyReset, local: NaiveDateTime) -> DateTime<Utc> {
    let mut candidate = local;
    for _ in 0..4 {
        if let Some(time) = reset.timezone.from_local_datetime(&candidate).earliest() {
            return time.with_timezone(&Utc);
        }
        candidate += Duration::minutes(30);
    }
    Utc.from_utc_datetime(&local) // unreachable for real timezones
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveTime;

    fn utc(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }

    fn pacific() -> DailyReset {
        DailyReset {
            time: NaiveTime::MIN,
            timezone: chrono_tz::America::Los_Angeles,
        }
    }

    #[test]
    fn utc_midnight_is_the_default() {
        let reset = DailyReset::default();
        assert_eq!(day_id(&reset, utc("2026-12-06T23:59:59Z")), "2026-12-06");
        assert_eq!(day_id(&reset, utc("2026-12-07T00:00:00Z")), "2026-12-07");
        assert_eq!(
            next_reset(&reset, utc("2026-12-06T10:00:00Z")),
            utc("2026-12-07T00:00:00Z")
        );
    }

    #[test]
    fn pacific_day_follows_pacific_midnight() {
        // 07:59 UTC is 23:59 the day before in Los Angeles (winter, UTC-8).
        assert_eq!(
            day_id(&pacific(), utc("2026-12-07T07:59:00Z")),
            "2026-12-06"
        );
        assert_eq!(
            day_id(&pacific(), utc("2026-12-07T08:00:00Z")),
            "2026-12-07"
        );
        assert_eq!(
            next_reset(&pacific(), utc("2026-12-07T07:59:00Z")),
            utc("2026-12-07T08:00:00Z")
        );
    }

    #[test]
    fn summer_time_moves_the_reset_by_an_hour() {
        // In July Los Angeles is UTC-7.
        assert_eq!(
            next_reset(&pacific(), utc("2026-07-01T12:00:00Z")),
            utc("2026-07-02T07:00:00Z")
        );
    }

    #[test]
    fn a_reset_time_inside_the_spring_gap_still_resolves() {
        // 02:30 does not exist in Los Angeles on 2026-03-08.
        let reset = DailyReset {
            time: NaiveTime::from_hms_opt(2, 30, 0).unwrap(),
            timezone: chrono_tz::America::Los_Angeles,
        };
        let next = next_reset(&reset, utc("2026-03-07T20:00:00Z"));
        assert_eq!(next, utc("2026-03-08T10:00:00Z")); // 03:00 PDT
    }

    #[test]
    fn a_custom_reset_time() {
        let reset = DailyReset {
            time: NaiveTime::from_hms_opt(7, 30, 0).unwrap(),
            timezone: chrono_tz::UTC,
        };
        assert_eq!(day_id(&reset, utc("2026-12-06T07:29:00Z")), "2026-12-05");
        assert_eq!(day_id(&reset, utc("2026-12-06T07:30:00Z")), "2026-12-06");
    }
}
