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
    ));
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    task.abort();
    let sent = waker.0.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].0, "team:due");
    assert!(sent[0].1.contains("session_status"));
}
