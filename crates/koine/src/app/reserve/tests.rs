use std::sync::Mutex as StdMutex;

use async_trait::async_trait;
use koine_protocol::AgentKind;
use koine_protocol::telemetry::Batch;

use super::*;
use crate::ports::{SinkError, TelemetrySink};

fn at(s: &str) -> DateTime<Utc> {
    s.parse().unwrap()
}

const NOW: &str = "2026-12-08T12:00:00Z";

/// A Codex-like reading: a 5-hour and a weekly window.
fn reading(short: f64, long: f64, measured: &str) -> AgentQuota {
    AgentQuota {
        source: AgentKind::Codex,
        plan: None,
        measured_at: at(measured),
        windows: vec![
            QuotaWindow::normalized(
                "5h",
                None,
                short,
                Some(at("2026-12-08T14:00:00Z")),
                Some(5 * 3600),
                false,
            )
            .unwrap(),
            QuotaWindow::normalized(
                "7d",
                None,
                long,
                Some(at("2026-12-11T09:00:00Z")),
                Some(7 * 86_400),
                false,
            )
            .unwrap(),
        ],
        account: None,
    }
}

fn gate() -> QuotaGate {
    QuotaGate::new(
        QuotaReserve {
            short: 0.15,
            long: 0.05,
        },
        GateSettings {
            margin: 0.02,
            max_age: Duration::minutes(5),
        },
    )
}

#[test]
fn each_window_pauses_below_its_own_reserve_plus_the_margin() {
    let now = at(NOW);
    let g = gate();
    // 5h threshold 0.17, 7d threshold 0.07.
    g.observe(&reading(0.18, 0.08, NOW), now);
    assert_eq!(g.pause(), None);
    g.observe(&reading(0.16, 0.50, "2026-12-08T12:00:01Z"), now);
    let pause = g.pause().expect("the margin counts");
    assert_eq!(pause.windows, ["5h"]);
    assert_eq!(pause.until, Some(at("2026-12-08T14:00:00Z")));
    assert_eq!(pause.since, now);
    // A long window only needs its own, smaller reserve.
    let g = gate();
    g.observe(&reading(0.90, 0.08, NOW), now);
    assert_eq!(g.pause(), None);
    g.observe(&reading(0.90, 0.06, "2026-12-08T12:00:01Z"), now);
    assert_eq!(g.pause().unwrap().windows, ["7d"]);
}

#[test]
fn every_window_counts_and_the_pause_lasts_until_the_last_reset() {
    let now = at(NOW);
    let g = gate();
    g.observe(&reading(0.10, 0.01, NOW), now);
    let pause = g.pause().unwrap();
    assert_eq!(pause.windows, ["5h", "7d"]);
    assert_eq!(pause.until, Some(at("2026-12-11T09:00:00Z")));
    // A low window without a reset time leaves the end unknown.
    let mut quota = reading(0.10, 0.90, NOW);
    quota.windows[0].resets_at = None;
    let g = gate();
    g.observe(&quota, now);
    assert_eq!(g.pause().unwrap().until, None);
    // A disabled window never pauses.
    let mut quota = reading(0.10, 0.90, NOW);
    quota.windows[0].disabled = true;
    let g = gate();
    g.observe(&quota, now);
    assert_eq!(g.pause(), None);
}

#[test]
fn only_a_fresh_reading_above_every_threshold_resumes() {
    let now = at(NOW);
    let g = gate();
    g.observe(&reading(0.10, 0.50, "2026-12-08T11:58:00Z"), now);
    assert!(g.pause().is_some());
    // Above the threshold but measured too long ago: still paused.
    let later = at("2026-12-08T12:20:00Z");
    g.observe(&reading(0.90, 0.50, "2026-12-08T12:10:00Z"), later);
    assert!(g.pause().is_some(), "a stale reading never resumes");
    // An older reading than the last is ignored.
    g.observe(&reading(0.90, 0.50, "2026-12-08T12:05:00Z"), later);
    assert!(g.pause().is_some());
    // Fresh and above: resumes.
    g.observe(&reading(0.90, 0.50, "2026-12-08T12:19:00Z"), later);
    assert_eq!(g.pause(), None);
}

#[test]
fn a_fresh_reading_after_the_reset_resumes_and_a_stale_one_after_it_does_not_pause() {
    let g = gate();
    g.observe(&reading(0.10, 0.50, NOW), at(NOW));
    assert!(g.pause().is_some());
    // The 5h window reset at 14:00 and the next fresh reading confirms it.
    let after = at("2026-12-08T14:01:00Z");
    let mut fresh = reading(1.0, 0.50, "2026-12-08T14:00:30Z");
    fresh.windows[0].resets_at = None;
    g.observe(&fresh, after);
    assert_eq!(g.pause(), None);

    // A bridge starting with an old low reading whose window has reset
    // does not pause on it: that value is no longer true.
    let g = gate();
    g.observe(&reading(0.10, 0.50, NOW), at("2026-12-08T15:00:00Z"));
    assert_eq!(g.pause(), None);
    // A stale low reading whose window has not reset still pauses.
    let g = gate();
    g.observe(&reading(0.10, 0.50, NOW), at("2026-12-08T13:00:00Z"));
    assert!(g.pause().is_some());
}

#[test]
fn a_new_reserve_from_koined_applies_to_the_last_reading() {
    let now = at(NOW);
    let g = gate();
    g.observe(&reading(0.20, 0.50, NOW), now);
    assert_eq!(g.pause(), None);
    g.set_reserve(
        QuotaReserve {
            short: 0.25,
            long: 0.05,
        },
        now,
    );
    assert!(g.pause().is_some());
    g.set_reserve(QuotaReserve::default(), now);
    assert_eq!(g.pause(), None);
}

#[test]
fn subscribers_see_each_change_once_and_the_status_shows_the_reading() {
    let now = at(NOW);
    let g = gate();
    let mut rx = g.subscribe();
    g.observe(&reading(0.10, 0.50, NOW), now);
    assert!(rx.has_changed().unwrap());
    assert!(rx.borrow_and_update().is_some());
    // The same pause again is not a change.
    g.observe(&reading(0.10, 0.50, "2026-12-08T12:00:10Z"), now);
    assert!(!rx.has_changed().unwrap());
    let status = g.status(now);
    assert_eq!(status["fresh"], true);
    assert_eq!(status["reserve"]["short"], 0.15);
    assert_eq!(status["paused"]["windows"][0], "5h");
    assert_eq!(status["reading"]["windows"][0]["remaining"], 0.10);
}

#[derive(Default)]
struct Batches(StdMutex<Vec<Batch>>);

#[async_trait]
impl TelemetrySink for Batches {
    async fn send(&self, batch: &Batch) -> Result<(), SinkError> {
        self.0.lock().unwrap().push(batch.clone());
        Ok(())
    }
}

#[tokio::test]
async fn pauses_and_resumes_are_reported_with_the_window_and_threshold() {
    let sink = Arc::new(Batches::default());
    let (telemetry, task) = Telemetry::spawn(sink.clone());
    let g = gate().with_telemetry(telemetry);
    let now = Utc::now();
    let mut quota = reading(0.10, 0.50, NOW);
    quota.measured_at = now;
    g.observe(&quota, now);
    quota.windows[0].remaining = 0.80;
    quota.measured_at = now + Duration::seconds(1);
    g.observe(&quota, now + Duration::seconds(1));
    task.finish(std::time::Duration::from_secs(5)).await;
    let events: Vec<Event> = sink
        .0
        .lock()
        .unwrap()
        .iter()
        .flat_map(|b| b.events.clone())
        .collect();
    let pauses: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::Pause {
                outcome,
                window,
                remaining,
                threshold,
                ..
            } => Some((*outcome, window.as_str(), *remaining, *threshold)),
            _ => None,
        })
        .collect();
    assert_eq!(pauses.len(), 2, "{events:?}");
    assert_eq!(pauses[0].0, PauseOutcome::Paused);
    assert_eq!((pauses[0].1, pauses[0].2), ("5h", 0.10));
    assert!((pauses[0].3 - 0.17).abs() < 1e-9);
    assert_eq!(pauses[1].0, PauseOutcome::Resumed);
    assert_eq!((pauses[1].1, pauses[1].2), ("5h", 0.80));
}

#[test]
fn the_description_names_the_windows_and_the_end() {
    let now = at(NOW);
    let pause = QuotaPause {
        since: now,
        until: Some(at("2026-12-08T14:00:00Z")),
        windows: vec!["5h".into()],
    };
    let text = describe(&pause, now);
    assert!(text.starts_with("paused for quota until "), "{text}");
    assert!(text.ends_with("5h below the reserve"), "{text}");
    let open = QuotaPause {
        until: None,
        ..pause
    };
    assert_eq!(
        describe(&open, now),
        "paused for quota: 5h below the reserve"
    );
}

#[test]
fn an_override_lifts_the_pause_until_its_time_or_its_withdrawal() {
    let now = at(NOW);
    let g = gate();
    let mut rx = g.subscribe();
    g.observe(&reading(0.10, 0.50, NOW), now);
    assert!(rx.borrow_and_update().is_some());
    assert!(g.watching(now), "paused: an override may come");

    let until = at("2026-12-08T14:00:00Z");
    g.set_ignore_until(Some(until), now);
    assert_eq!(g.pause_at(now), None);
    assert!(rx.has_changed().unwrap());
    assert!(
        rx.borrow_and_update().is_none(),
        "the card and the hooks see no pause"
    );
    let status = g.status(now);
    assert!(status["paused"].is_null());
    assert_eq!(status["ignoring_reserve_until"], "2026-12-08T14:00:00Z");
    // Readings keep counting meanwhile, without lifting the override.
    g.observe(&reading(0.05, 0.50, "2026-12-08T12:01:00Z"), now);
    assert_eq!(g.pause_at(now), None);
    assert!(!rx.has_changed().unwrap());

    // Withdrawn: the pause is back at once.
    g.set_ignore_until(None, now);
    assert!(g.pause_at(now).is_some());
    assert!(rx.borrow_and_update().is_some());

    // Expired: back to the normal rule at its time.
    g.set_ignore_until(Some(until), now);
    assert_eq!(g.pause_at(now), None);
    let later = at("2026-12-08T14:00:01Z");
    assert!(
        g.pause_at(later).is_some(),
        "the brake does not wait for the tick"
    );
    g.tick(later);
    assert!(
        rx.borrow_and_update().is_some(),
        "the card and the hooks see it again"
    );
    assert!(g.status(later)["ignoring_reserve_until"].is_null());
    // An override already over when it arrives changes nothing.
    g.set_ignore_until(Some(at("2026-12-08T13:00:00Z")), later);
    assert!(g.pause_at(later).is_some());
}

#[tokio::test]
async fn overrides_are_reported_when_applied_withdrawn_and_expired() {
    let sink = Arc::new(Batches::default());
    let (telemetry, task) = Telemetry::spawn(sink.clone());
    let g = gate().with_telemetry(telemetry);
    let now = Utc::now();
    let until = now + Duration::hours(1);
    g.set_ignore_until(Some(until), now);
    g.set_ignore_until(None, now);
    g.set_ignore_until(Some(now + Duration::seconds(1)), now);
    g.tick(now + Duration::seconds(2));
    task.finish(std::time::Duration::from_secs(5)).await;
    let outcomes: Vec<_> = sink
        .0
        .lock()
        .unwrap()
        .iter()
        .flat_map(|b| b.events.clone())
        .filter_map(|e| match e {
            Event::Override { outcome, until, .. } => Some((outcome, until.is_some())),
            _ => None,
        })
        .collect();
    assert_eq!(
        outcomes,
        [
            (OverrideOutcome::Applied, true),
            (OverrideOutcome::Withdrawn, false),
            (OverrideOutcome::Applied, true),
            (OverrideOutcome::Expired, false),
        ]
    );
}

struct Answers(StdMutex<koine_protocol::QuotaReserves>);

#[async_trait]
impl crate::ports::ReserveSource for Answers {
    async fn fetch(&self) -> anyhow::Result<koine_protocol::QuotaReserves> {
        Ok(self.0.lock().unwrap().clone())
    }
}

#[tokio::test]
async fn a_paused_bridge_asks_often_so_an_override_and_its_withdrawal_apply_soon() {
    let g = gate();
    let now = Utc::now();
    let mut quota = reading(0.10, 0.50, NOW);
    quota.measured_at = now;
    for w in &mut quota.windows {
        w.resets_at = Some(now + Duration::hours(1));
    }
    g.observe(&quota, now);
    let source = Arc::new(Answers(StdMutex::new(Default::default())));
    let task = tokio::spawn(follow_reserves(
        g.clone(),
        source.clone(),
        "codex".into(),
        std::time::Duration::from_secs(3600),
        std::time::Duration::from_millis(20),
    ));
    let wait_for = |want_paused: bool| {
        let g = g.clone();
        async move {
            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                while g.pause().is_some() != want_paused {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await
            .is_ok()
        }
    };
    assert!(wait_for(true).await);
    source.0.lock().unwrap().ignore_until = Some(now + Duration::hours(1));
    assert!(
        wait_for(false).await,
        "the override applies without waiting 5 minutes"
    );
    source.0.lock().unwrap().ignore_until = None;
    assert!(wait_for(true).await, "and so does its withdrawal");
    task.abort();
}

#[tokio::test]
async fn a_pause_names_the_subtask_the_agent_holds() {
    use crate::ports::{TaskApi, TaskApiError};
    struct Listed;
    #[async_trait::async_trait]
    impl TaskApi for Listed {
        async fn get(&self, path: &[&str]) -> Result<serde_json::Value, TaskApiError> {
            assert_eq!(path, ["tasks"]);
            Ok(serde_json::json!({"tasks": [
                {"id": "tk-11111111", "your_subtask": null},
                {"id": "tk-0a1b2c3d", "your_subtask": "tk-0a1b2c3d-2"},
            ]}))
        }
        async fn post(
            &self,
            _: &[&str],
            _: serde_json::Value,
        ) -> Result<serde_json::Value, TaskApiError> {
            unreachable!()
        }
    }
    assert_eq!(
        super::my_subtask(Some(&Listed)).await,
        Ok(Some("tk-0a1b2c3d-2".to_owned()))
    );
    assert_eq!(super::my_subtask(None).await, Err(()));
}

#[tokio::test]
async fn the_pause_is_marked_first_and_its_subtask_followed_at_each_refresh() {
    use crate::ports::{PauseMarker, TaskApi, TaskApiError};
    /// koined: down at first, then the subtask, then given to someone else.
    struct Koined(StdMutex<u32>);
    #[async_trait]
    impl TaskApi for Koined {
        async fn get(&self, _: &[&str]) -> Result<serde_json::Value, TaskApiError> {
            let mut n = self.0.lock().unwrap();
            *n += 1;
            match *n {
                1 => Err(TaskApiError::Refused("down".into())),
                2 => Ok(serde_json::json!({"tasks": [{"your_subtask": "tk-0a1b2c3d-2"}]})),
                _ => Ok(serde_json::json!({"tasks": [{"your_subtask": null}]})),
            }
        }
        async fn post(
            &self,
            _: &[&str],
            _: serde_json::Value,
        ) -> Result<serde_json::Value, TaskApiError> {
            unreachable!()
        }
    }
    #[derive(Default)]
    struct Marks(StdMutex<Vec<Option<String>>>);
    impl PauseMarker for Marks {
        fn mark(&self, pause: Option<&QuotaPause>, subtask: Option<&str>) -> anyhow::Result<()> {
            assert!(pause.is_some());
            self.0.lock().unwrap().push(subtask.map(str::to_owned));
            Ok(())
        }
    }
    let g = gate();
    g.observe(&reading(0.10, 0.50, NOW), at(NOW));
    assert!(g.pause().is_some());
    let marks = Arc::new(Marks::default());
    let task = tokio::spawn(publish_pauses(
        g,
        Arc::new(crate::testing::FakeBus::new("me", vec![])),
        Some(marks.clone()),
        std::time::Duration::from_millis(30),
        Some(Arc::new(Koined(StdMutex::new(0)))),
    ));
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    task.abort();
    let mut marks = marks.0.lock().unwrap().clone();
    // Marked before asking koined, without a subtask while koined does not
    // answer; named once koined does; dropped once it is someone else's.
    assert_eq!(marks[0], None, "{marks:?}");
    marks.dedup();
    let sub = Some("tk-0a1b2c3d-2".to_owned());
    assert_eq!(marks[..3], [None, sub, None], "{marks:?}");
}

#[tokio::test]
async fn a_resume_is_published_while_koined_is_still_answering() {
    use crate::ports::{BusPort, TaskApi, TaskApiError};
    /// koined that never answers.
    struct Stuck;
    #[async_trait]
    impl TaskApi for Stuck {
        async fn get(&self, _: &[&str]) -> Result<serde_json::Value, TaskApiError> {
            std::future::pending().await
        }
        async fn post(
            &self,
            _: &[&str],
            _: serde_json::Value,
        ) -> Result<serde_json::Value, TaskApiError> {
            unreachable!()
        }
    }
    let g = gate();
    let now = at(NOW);
    let bus = Arc::new(crate::testing::FakeBus::new("me", vec![]));
    let task = tokio::spawn(publish_pauses(
        g.clone(),
        bus.clone() as Arc<dyn BusPort>,
        None,
        std::time::Duration::from_secs(60),
        Some(Arc::new(Stuck)),
    ));
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    g.observe(&reading(0.10, 0.50, NOW), now);
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    g.observe(&reading(0.90, 0.50, "2026-12-08T12:00:01Z"), now);
    // Well before koined's 5 s: the card is paused, then resumed.
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    task.abort();
    let pauses = bus.pause_updates();
    assert_eq!(pauses.len(), 2, "{pauses:?}");
    assert!(pauses[0].is_some() && pauses[1].is_none(), "{pauses:?}");
}
