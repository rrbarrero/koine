use std::sync::Arc;

use koine_protocol::QuotaPause;
use serde_json::json;

use super::*;
use crate::adapters::outbound::sqlite::SqliteStore;
use crate::testing::FakeClock;

fn reserves() -> (Reserves, Arc<SqliteStore>) {
    let store = Arc::new(SqliteStore::in_memory().unwrap());
    (
        Reserves::new(store.clone(), store.clone(), Arc::new(FakeClock::new())),
        store,
    )
}

#[test]
fn every_client_has_the_default_until_an_administrator_changes_it() {
    let (r, store) = reserves();
    let all = r.all().unwrap();
    assert_eq!(all.reserves.len(), 2);
    assert_eq!(
        all.get("codex"),
        QuotaReserve {
            short: 0.15,
            long: 0.05
        }
    );
    assert_eq!(all.get("antigravity"), QuotaReserve::default());

    let set = QuotaReserve {
        short: 0.25,
        long: 0.1,
    };
    r.set("ada", "codex", set).unwrap();
    assert_eq!(r.all().unwrap().get("codex"), set);
    assert_eq!(r.all().unwrap().get("antigravity"), QuotaReserve::default());
    let audit = store.recent_events(10).unwrap();
    assert_eq!(audit[0].action, AuditAction::QuotaReserveChanged);
    assert_eq!(
        (audit[0].subject.as_str(), audit[0].actor.as_str()),
        ("codex", "ada")
    );
}

#[test]
fn unknown_clients_and_out_of_range_reserves_are_refused() {
    let (r, _) = reserves();
    assert!(matches!(
        r.set("ada", "claude", QuotaReserve::default()),
        Err(ReserveError::UnknownClient(_))
    ));
    for bad in [
        QuotaReserve {
            short: 0.95,
            long: 0.05,
        },
        QuotaReserve {
            short: 0.15,
            long: -0.01,
        },
        QuotaReserve {
            short: f64::NAN,
            long: 0.05,
        },
    ] {
        assert!(matches!(
            r.set("ada", "codex", bad),
            Err(ReserveError::Invalid)
        ));
    }
    assert_eq!(r.all().unwrap().get("codex"), QuotaReserve::default());
}

fn card(id: &str, online: bool, until: Option<&str>) -> AgentCard {
    let mut card: AgentCard = serde_json::from_value(json!({
        "id": id, "namespace": "team", "kind": "codex", "host": "h", "cwd": "/srv/w",
        "online": online, "since": "2026-12-08T10:00:00Z",
    }))
    .unwrap();
    card.quota_pause = until.map(|u| QuotaPause {
        since: "2026-12-08T10:00:00Z".parse().unwrap(),
        until: Some(u.parse().unwrap()),
        windows: vec!["5h".into()],
    });
    card
}

#[test]
fn paused_agents_are_woken_once_their_reset_passes_and_again_only_much_later() {
    let at = |s: &str| -> DateTime<Utc> { s.parse().unwrap() };
    let cards = vec![
        card("due", true, Some("2026-12-08T12:00:00Z")),
        card("later", true, Some("2026-12-08T15:00:00Z")),
        card("offline", false, Some("2026-12-08T11:00:00Z")),
        card("running", true, None),
    ];
    let mut woken = HashMap::new();
    let ids = |due: Vec<(AgentIdentity, DateTime<Utc>)>| -> Vec<String> {
        due.into_iter().map(|(a, _)| a.to_string()).collect()
    };
    assert_eq!(
        ids(due_wakes(&cards, at("2026-12-08T11:59:00Z"), &mut woken)),
        Vec::<String>::new()
    );
    assert_eq!(
        ids(due_wakes(&cards, at("2026-12-08T12:00:30Z"), &mut woken)),
        ["team:due"]
    );
    // Still paused on the next ticks: not woken again right away.
    assert!(due_wakes(&cards, at("2026-12-08T12:01:00Z"), &mut woken).is_empty());
    assert!(due_wakes(&cards, at("2026-12-08T12:20:00Z"), &mut woken).is_empty());
    // Its client never reported: woken again after a while.
    assert_eq!(
        ids(due_wakes(&cards, at("2026-12-08T12:31:00Z"), &mut woken)),
        ["team:due"]
    );
    // A new pause with another reset is a new wake.
    let moved = vec![card("due", true, Some("2026-12-08T12:40:00Z"))];
    assert_eq!(
        ids(due_wakes(&moved, at("2026-12-08T12:41:00Z"), &mut woken)),
        ["team:due"]
    );
    // Resumed: forgotten.
    assert!(
        due_wakes(
            &[card("due", true, None)],
            at("2026-12-08T12:42:00Z"),
            &mut woken
        )
        .is_empty()
    );
    assert!(woken.is_empty());
}

#[derive(Default)]
struct Recorded(std::sync::Mutex<Vec<(String, String)>>);

#[async_trait]
impl Waker for Recorded {
    async fn wake(&self, agent: &AgentIdentity, text: String) -> Result<(), String> {
        self.0.lock().unwrap().push((agent.to_string(), text));
        Ok(())
    }
}

#[tokio::test]
async fn the_scheduler_sends_the_wake_through_the_operator() {
    let live = Arc::new(LiveCards::default());
    let clock = Arc::new(FakeClock::new());
    let until = clock.now() - Duration::minutes(1);
    live.apply(crate::app::live::CardChange::Updated(Box::new(card(
        "due",
        true,
        Some(&until.to_rfc3339()),
    ))));
    let waker = Arc::new(Recorded::default());
    let task = tokio::spawn(wake_at_resets(
        live,
        waker.clone(),
        clock,
        std::time::Duration::from_millis(10),
        Some(Arc::new(Paused) as Arc<dyn crate::app::tasks::quota::PausedWork>),
    ));
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    task.abort();
    let sent = waker.0.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].0, "team:due");
    assert!(sent[0].1.contains("session_status"));
    assert!(
        sent[0].1.contains("Subtask tk-0a1b2c3d-2 is still yours"),
        "{}",
        sent[0].1
    );
}

/// `team:due` has subtask `tk-0a1b2c3d-2` paused.
struct Paused;

impl crate::app::tasks::quota::PausedWork for Paused {
    fn paused_subtask(&self, agent: &koine_protocol::AgentIdentity) -> Option<String> {
        (agent.to_string() == "team:due").then(|| "tk-0a1b2c3d-2".into())
    }
}

fn reserves_with_clock() -> (Reserves, Arc<SqliteStore>, Arc<FakeClock>) {
    let store = Arc::new(SqliteStore::in_memory().unwrap());
    let clock = Arc::new(FakeClock::new());
    (
        Reserves::new(store.clone(), store.clone(), clock.clone()),
        store,
        clock,
    )
}

fn agent(id: &str) -> AgentIdentity {
    AgentIdentity::parse(&format!("team:{id}")).unwrap()
}

#[test]
fn an_override_lasts_until_the_pause_ends_or_a_day_and_only_its_agent_sees_it() {
    let (r, store, clock) = reserves_with_clock();
    let now = clock.now();
    let (ada, bob) = (agent("ada"), agent("bob"));

    // The pause gives its end: the override lasts until then.
    let reset = now + Duration::hours(3);
    assert_eq!(r.ignore("root", &ada, Some(reset)).unwrap(), reset);
    assert_eq!(r.for_agent(&ada).unwrap().ignore_until, Some(reset));
    assert_eq!(r.for_agent(&bob).unwrap().ignore_until, None);
    assert_eq!(r.overrides().unwrap(), vec![(ada.clone(), reset)]);

    // No end, or one already past: a day.
    for pause_until in [None, Some(now - Duration::minutes(1))] {
        assert_eq!(
            r.ignore("root", &bob, pause_until).unwrap(),
            now + OVERRIDE_CAP
        );
    }

    // Each change is audited, with who did it and for whom.
    let audit = store.recent_events(10).unwrap();
    assert!(
        audit
            .iter()
            .filter(|e| e.action == AuditAction::QuotaOverrideSet)
            .all(|e| e.actor == "root")
    );
    assert_eq!(
        audit
            .iter()
            .filter(|e| e.action == AuditAction::QuotaOverrideSet)
            .count(),
        3
    );

    // It ends by itself at its time.
    clock.advance(Duration::hours(3));
    assert_eq!(r.for_agent(&ada).unwrap().ignore_until, None);
    assert_eq!(
        r.overrides().unwrap(),
        vec![(bob.clone(), now + OVERRIDE_CAP)]
    );
    // Removing an expired one changes nothing and is not audited.
    assert!(!r.stop_ignoring("root", &ada).unwrap());
    assert!(
        !store
            .recent_events(10)
            .unwrap()
            .iter()
            .any(|e| e.action == AuditAction::QuotaOverrideCleared)
    );
}

#[test]
fn an_administrator_withdraws_an_override_and_it_is_audited() {
    let (r, store, _) = reserves_with_clock();
    let ada = agent("ada");
    r.ignore("root", &ada, None).unwrap();
    assert!(r.stop_ignoring("eve", &ada).unwrap());
    assert_eq!(r.for_agent(&ada).unwrap().ignore_until, None);
    let audit = store.recent_events(10).unwrap();
    assert_eq!(audit[0].action, AuditAction::QuotaOverrideCleared);
    assert_eq!(
        (audit[0].subject.as_str(), audit[0].actor.as_str()),
        ("team:ada", "eve")
    );
    assert!(!r.stop_ignoring("eve", &ada).unwrap());
}
