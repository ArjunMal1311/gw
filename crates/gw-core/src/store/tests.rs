//! One set of tests, run against both stores. The Redis runs need a Redis server:
//! `GW_TEST_REDIS_URL=redis://127.0.0.1:6391/0 cargo test`; without it they are skipped.
//! Each test uses its own service name, so tests don't disturb each other.

use std::time::Duration;

use chrono::{DateTime, Duration as Span, Utc};

use super::*;
use crate::service::Limit;

const T0: &str = "2026-12-06T10:00:30Z";

fn at(offset_seconds: i64) -> DateTime<Utc> {
    T0.parse::<DateTime<Utc>>().unwrap() + Span::seconds(offset_seconds)
}

fn keys(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|k| k.to_string()).collect()
}

struct Ask<'a> {
    service: &'a str,
    resource: Option<&'a str>,
    keys: &'a [String],
    limit: Limit,
    day: &'a str,
    now: DateTime<Utc>,
}

impl Ask<'_> {
    async fn pick(&self, store: &dyn Store) -> Pick {
        store
            .pick(&PickRequest {
                service: self.service,
                resource: self.resource,
                keys: self.keys,
                limit: self.limit,
                now: self.now,
                day: self.day,
                next_reset: "2026-12-07T00:00:00Z".parse().unwrap(),
            })
            .await
            .unwrap()
    }
}

fn ask<'a>(service: &'a str, keys: &'a [String]) -> Ask<'a> {
    Ask {
        service,
        resource: Some("model-a"),
        keys,
        limit: Limit::default(),
        day: "2026-12-06",
        now: at(0),
    }
}

fn picked(pick: Pick) -> String {
    match pick {
        Pick::Key(k) => k,
        Pick::Wait(w) => panic!("expected a key, had to wait {w:?}"),
    }
}

fn waited(pick: Pick) -> Duration {
    match pick {
        Pick::Wait(w) => w,
        Pick::Key(k) => panic!("expected to wait, got key {k}"),
    }
}

// ---- the shared tests ----

async fn spreads_calls_over_all_keys(store: &dyn Store, service: &str) {
    let ids = keys(&["k1", "k2", "k3"]);
    let request = ask(service, &ids);
    let mut seen: Vec<String> = Vec::new();
    for _ in 0..3 {
        seen.push(picked(request.pick(store).await));
    }
    seen.sort();
    assert_eq!(seen, ids);
}

async fn per_minute_limit_waits_for_the_next_minute(store: &dyn Store, service: &str) {
    let ids = keys(&["k1"]);
    let mut request = ask(service, &ids);
    request.limit.requests_per_minute = Some(2);
    picked(request.pick(store).await);
    picked(request.pick(store).await);
    // T0 is 30s into the minute, so the next minute starts in 30s.
    assert_eq!(waited(request.pick(store).await), Duration::from_secs(30));
    request.now = at(30);
    picked(request.pick(store).await);
}

async fn per_day_limit_waits_for_the_reset(store: &dyn Store, service: &str) {
    let ids = keys(&["k1"]);
    let mut request = ask(service, &ids);
    request.limit.requests_per_day = Some(1);
    picked(request.pick(store).await);
    let wait = waited(request.pick(store).await);
    assert_eq!(wait, Duration::from_secs(14 * 3600 - 30)); // until midnight UTC
    request.day = "2026-12-07";
    picked(request.pick(store).await);
}

async fn limits_count_each_model_separately(store: &dyn Store, service: &str) {
    let ids = keys(&["k1"]);
    let mut request = ask(service, &ids);
    request.limit.requests_per_minute = Some(1);
    picked(request.pick(store).await);
    request.resource = Some("model-b");
    picked(request.pick(store).await);
    request.resource = None;
    picked(request.pick(store).await);
}

async fn a_resting_key_is_skipped(store: &dyn Store, service: &str) {
    let ids = keys(&["k1", "k2"]);
    let request = ask(service, &ids);
    store
        .set_cooldown(service, "k1", None, FailureReason::AuthDead, 600, at(0))
        .await
        .unwrap();
    for _ in 0..4 {
        assert_eq!(picked(request.pick(store).await), "k2");
    }
}

async fn a_model_rest_only_blocks_that_model(store: &dyn Store, service: &str) {
    let ids = keys(&["k1"]);
    let mut request = ask(service, &ids);
    store
        .set_cooldown(
            service,
            "k1",
            Some("model-a"),
            FailureReason::NotFound,
            60,
            at(0),
        )
        .await
        .unwrap();
    assert_eq!(waited(request.pick(store).await), Duration::from_secs(60));
    request.resource = Some("model-b");
    picked(request.pick(store).await);
    request.resource = Some("model-a");
    request.now = at(61);
    picked(request.pick(store).await);
}

async fn waits_for_the_soonest_key(store: &dyn Store, service: &str) {
    let ids = keys(&["k1", "k2"]);
    let request = ask(service, &ids);
    for (key, seconds) in [("k1", 300), ("k2", 40)] {
        store
            .set_cooldown(service, key, None, FailureReason::RateLimit, seconds, at(0))
            .await
            .unwrap();
    }
    assert_eq!(waited(request.pick(store).await), Duration::from_secs(40));
}

async fn rests_are_capped_and_never_shortened(store: &dyn Store, service: &str) {
    let ids = keys(&["k1"]);
    let request = ask(service, &ids);
    let rest = |seconds| {
        store.set_cooldown(
            service,
            "k1",
            None,
            FailureReason::RateLimit,
            seconds,
            at(0),
        )
    };
    rest(99_999).await.unwrap();
    assert_eq!(waited(request.pick(store).await), Duration::from_secs(3600));
    rest(5).await.unwrap();
    assert_eq!(waited(request.pick(store).await), Duration::from_secs(3600));
}

async fn a_zero_rest_is_not_stored(store: &dyn Store, service: &str) {
    let ids = keys(&["k1"]);
    store
        .set_cooldown(service, "k1", None, FailureReason::Unknown, 0, at(0))
        .await
        .unwrap();
    picked(ask(service, &ids).pick(store).await);
}

async fn failure_streaks_grow_and_reset(store: &dyn Store, service: &str) {
    let streak = || store.note_failure(service, "k1", Some("m"), at(0));
    assert_eq!(streak().await.unwrap(), 1);
    assert_eq!(streak().await.unwrap(), 2);
    store.note_success(service, "k1", Some("m")).await.unwrap();
    assert_eq!(streak().await.unwrap(), 1);
    // Another model has its own streak.
    let other = store.note_failure(service, "k1", Some("n"), at(0)).await;
    assert_eq!(other.unwrap(), 1);
}

async fn states_show_reasons_and_todays_use(store: &dyn Store, service: &str) {
    let ids = keys(&["k1", "k2"]);
    let request = ask(service, &ids);
    picked(request.pick(store).await);
    picked(request.pick(store).await);
    store
        .set_cooldown(
            service,
            "k2",
            Some("model-a"),
            FailureReason::QuotaExhausted,
            120,
            at(0),
        )
        .await
        .unwrap();
    let states = store
        .key_states(service, &ids, "2026-12-06", at(1))
        .await
        .unwrap();
    assert_eq!(states.len(), 2);
    assert_eq!(states[0].used_today.get("model-a"), Some(&1));
    assert!(states[0].cooldowns.is_empty());
    let rest = &states[1].cooldowns[0];
    assert_eq!(rest.reason, FailureReason::QuotaExhausted);
    assert_eq!(rest.resource.as_deref(), Some("model-a"));
    assert_eq!(rest.until, at(120));

    // After it ends, it is no longer reported.
    let later = store
        .key_states(service, &ids, "2026-12-06", at(121))
        .await
        .unwrap();
    assert!(later[1].cooldowns.is_empty());
}

// ---- running them on both stores ----

async fn redis_store(service: &str) -> Option<RedisStore> {
    let url = std::env::var("GW_TEST_REDIS_URL").ok()?;
    let store = RedisStore::connect(&url).await.expect("test Redis");
    // Start clean: remove anything an earlier run left for this service.
    let client = ::redis::Client::open(url.as_str()).unwrap();
    let mut connection = client.get_multiplexed_async_connection().await.unwrap();
    let old: Vec<String> = ::redis::cmd("KEYS")
        .arg(format!("{}:*", names::base(service)))
        .query_async(&mut connection)
        .await
        .unwrap();
    if !old.is_empty() {
        let _: () = ::redis::cmd("DEL")
            .arg(old)
            .query_async(&mut connection)
            .await
            .unwrap();
    }
    Some(store)
}

macro_rules! on_both_stores {
    ($($name:ident),* $(,)?) => {
        mod memory_store {
            $(
                #[tokio::test]
                async fn $name() {
                    super::$name(&super::MemoryStore::new(), stringify!($name)).await;
                }
            )*
        }
        mod redis_store {
            $(
                #[tokio::test]
                async fn $name() {
                    let service = concat!("test-", stringify!($name));
                    match super::redis_store(service).await {
                        Some(store) => super::$name(&store, service).await,
                        None => eprintln!("skipped: set GW_TEST_REDIS_URL to run"),
                    }
                }
            )*
        }
    };
}

on_both_stores!(
    spreads_calls_over_all_keys,
    per_minute_limit_waits_for_the_next_minute,
    per_day_limit_waits_for_the_reset,
    limits_count_each_model_separately,
    a_resting_key_is_skipped,
    a_model_rest_only_blocks_that_model,
    waits_for_the_soonest_key,
    rests_are_capped_and_never_shortened,
    a_zero_rest_is_not_stored,
    failure_streaks_grow_and_reset,
    states_show_reasons_and_todays_use,
);
