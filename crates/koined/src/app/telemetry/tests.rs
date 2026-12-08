use std::sync::Arc;

use chrono::Duration;
use koine_protocol::AgentIdentity;
use koine_protocol::telemetry::{
    Batch, DeliveryOutcome, Event, FailureClass, InvalidEvent, MAX_BATCH,
};

use super::*;
use crate::adapters::outbound::sqlite::SqliteStore;
use crate::domain::telemetry::{Publish, Recipient, Source};
use crate::testing::FakeClock;

fn telemetry(enabled: bool, retention: Retention) -> (Telemetry, Arc<SqliteStore>, Arc<FakeClock>) {
    let store = Arc::new(SqliteStore::in_memory().unwrap());
    let clock = Arc::new(FakeClock::new());
    (
        Telemetry::new(store.clone(), clock.clone(), enabled, retention),
        store,
        clock,
    )
}

fn agent(s: &str) -> AgentIdentity {
    AgentIdentity::parse(s).unwrap()
}

fn delivery(clock: &FakeClock, ok: bool) -> Event {
    Event::Delivery {
        at: clock.now(),
        outcome: if ok {
            DeliveryOutcome::Ok
        } else {
            DeliveryOutcome::Failed
        },
        reason: (!ok).then_some(FailureClass::Transient),
        latency_ms: 40,
        bound: true,
    }
}

fn all(t: &Telemetry) -> Vec<StoredEvent> {
    t.query(EventQuery {
        limit: 1000,
        ..EventQuery::default()
    })
    .unwrap()
}

#[test]
fn a_batch_is_stored_under_the_callers_identity_with_its_losses() {
    let (t, _, clock) = telemetry(true, Retention::default());
    let me = agent("ns:a");
    let batch = Batch {
        events: vec![delivery(&clock, true), delivery(&clock, false)],
        dropped: 7,
    };
    assert_eq!(t.ingest(&me, &batch).unwrap(), 2);
    let stored = all(&t);
    assert_eq!(stored.len(), 3);
    assert!(
        stored
            .iter()
            .all(|e| e.agent == me && e.source == Source::Bridge)
    );
    assert_eq!(stored[0].kind, "lost");
    assert_eq!(stored[0].data["count"], 7);
    assert_eq!(stored[1].data["reason"], "transient");
    assert!(stored[1].data.get("type").is_none() && stored[1].data.get("at").is_none());
    assert_eq!(t.accepted(), 2);
    assert_eq!(t.reported_lost(), 7);
}

#[test]
fn large_invalid_and_disabled_batches_are_refused_whole() {
    let (t, _, clock) = telemetry(true, Retention::default());
    let me = agent("ns:a");
    let big = Batch {
        events: vec![delivery(&clock, true); MAX_BATCH + 1],
        dropped: 0,
    };
    assert!(matches!(t.ingest(&me, &big), Err(IngestError::TooLarge)));
    let stale = Batch {
        events: vec![
            delivery(&clock, true),
            Event::Stop {
                at: clock.now() - Duration::days(3),
                clean: true,
            },
        ],
        dropped: 0,
    };
    assert!(matches!(
        t.ingest(&me, &stale),
        Err(IngestError::Invalid {
            index: 1,
            reason: InvalidEvent::Time
        })
    ));
    assert!(all(&t).is_empty(), "nothing of a refused batch is kept");

    let (off, _, clock) = telemetry(false, Retention::default());
    let batch = Batch {
        events: vec![delivery(&clock, true)],
        dropped: 0,
    };
    assert!(matches!(
        off.ingest(&me, &batch),
        Err(IngestError::Disabled)
    ));
}

#[test]
fn each_agent_has_its_own_rate() {
    let (t, _, clock) = telemetry(true, Retention::default());
    let full = Batch {
        events: vec![delivery(&clock, true); MAX_BATCH],
        dropped: 0,
    };
    for _ in 0..3 {
        t.ingest(&agent("ns:a"), &full).unwrap();
    }
    assert!(matches!(
        t.ingest(&agent("ns:a"), &full),
        Err(IngestError::RateLimited(_))
    ));
    t.ingest(&agent("ns:b"), &full).unwrap();
    clock.advance(Duration::minutes(1));
    t.ingest(&agent("ns:a"), &full).unwrap();
}

#[test]
fn queries_filter_by_agent_type_time_and_page() {
    let (t, store, clock) = telemetry(true, Retention::default());
    let start = clock.now();
    t.ingest(
        &agent("ns:a"),
        &Batch {
            events: vec![delivery(&clock, true)],
            dropped: 0,
        },
    )
    .unwrap();
    clock.advance(Duration::minutes(10));
    store
        .append_events(&[StoredEvent::publish(&Publish {
            at: clock.now(),
            from: agent("ns:a"),
            to: Recipient::Broadcast,
            allowed: false,
        })])
        .unwrap();
    t.ingest(
        &agent("ns:b"),
        &Batch {
            events: vec![delivery(&clock, false)],
            dropped: 0,
        },
    )
    .unwrap();
    let q = |query: EventQuery| t.query(query).unwrap();
    let of_a = q(EventQuery {
        agent: Some(agent("ns:a")),
        limit: 10,
        ..EventQuery::default()
    });
    assert_eq!(of_a.len(), 2);
    assert_eq!(of_a[0].source, Source::Broker);
    assert_eq!(
        of_a[0].data,
        serde_json::json!({"to": "broadcast", "allowed": false})
    );
    let publishes = q(EventQuery {
        kind: Some("publish".into()),
        limit: 10,
        ..EventQuery::default()
    });
    assert_eq!(publishes.len(), 1);
    let early = q(EventQuery {
        until: Some(start + Duration::minutes(5)),
        limit: 10,
        ..EventQuery::default()
    });
    assert_eq!(early.len(), 1);
    assert_eq!(early[0].agent, agent("ns:a"));
    let first_page = q(EventQuery {
        limit: 2,
        ..EventQuery::default()
    });
    let second_page = q(EventQuery {
        before_id: Some(first_page[1].id),
        limit: 2,
        ..EventQuery::default()
    });
    assert_eq!(second_page.len(), 1);
    assert!(second_page[0].id < first_page[1].id);
}

#[test]
fn retention_removes_old_events_and_keeps_the_newest_rows() {
    let (t, store, clock) = telemetry(
        true,
        Retention {
            max_age: Duration::days(30),
            max_rows: 3,
        },
    );
    let publish = |at| {
        StoredEvent::publish(&Publish {
            at,
            from: agent("ns:a"),
            to: Recipient::Broadcast,
            allowed: true,
        })
    };
    let old = clock.now() - Duration::days(31);
    store.append_events(&[publish(old), publish(old)]).unwrap();
    let recent: Vec<_> = (0..4)
        .map(|i| publish(clock.now() - Duration::minutes(i)))
        .collect();
    store.append_events(&recent).unwrap();
    assert_eq!(t.prune().unwrap(), 3);
    let kept = all(&t);
    assert_eq!(kept.len(), 3);
    assert!(kept.iter().all(|e| e.at > old));
    // The oldest of the recent ones (the first stored) went.
    assert_eq!(kept.last().unwrap().at, clock.now() - Duration::minutes(1));
}

#[tokio::test]
async fn broker_events_are_written_in_the_background() {
    let store = Arc::new(SqliteStore::in_memory().unwrap());
    let events = BrokerEvents::spawn(store.clone(), 16);
    let clock = FakeClock::new();
    for _ in 0..3 {
        events.record(Publish {
            at: clock.now(),
            from: agent("ns:a"),
            to: Recipient::Agent(koine_protocol::AgentId::parse("b").unwrap()),
            allowed: true,
        });
    }
    let stored = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let rows = store
                .query_events(&EventQuery {
                    limit: 10,
                    ..EventQuery::default()
                })
                .unwrap();
            if rows.len() == 3 {
                break rows;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(stored[0].data["to"]["agent"], "b");
    assert_eq!(events.dropped(), 0);
}
