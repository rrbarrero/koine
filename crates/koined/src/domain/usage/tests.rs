use super::*;

fn t(min: i64) -> DateTime<Utc> {
    "2026-12-09T10:00:00Z".parse::<DateTime<Utc>>().unwrap() + Duration::minutes(min)
}

fn id(s: &str) -> AgentIdentity {
    AgentIdentity::parse(&format!("default:{s}")).unwrap()
}

fn reading(agent: &str, min: i64, remaining: f64, account: Option<&str>) -> Reading {
    Reading {
        agent: id(agent),
        at: t(min),
        window: "5h".into(),
        remaining,
        resets_at: Some(t(300)),
        account: account.map(str::to_owned),
    }
}

fn turn(agent: &str, min: i64, kind: TurnKind) -> TurnRow {
    TurnRow {
        agent: id(agent),
        at: t(min),
        kind,
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn spread_takes_the_nearest_rank() {
    let s = Spread::of((1..=10).map(f64::from).collect()).unwrap();
    assert_eq!((s.samples, s.p50, s.p90, s.max), (10, 5.0, 9.0, 10.0));
    assert_eq!(Spread::of(vec![]), None);
}

#[test]
fn an_episode_spent_with_a_koine_turn_counts_per_turn_and_one_without_is_direct() {
    let mut rows = Rows {
        readings: vec![
            reading("a", 0, 1.00, None),
            // Quiet interval with the turn in it, then two drops.
            reading("a", 5, 1.00, None),
            reading("a", 6, 0.97, None),
            reading("a", 7, 0.95, None),
            // Unchanged: the episode ends.
            reading("a", 12, 0.95, None),
            // Drops with no turn: the client used directly.
            reading("a", 13, 0.93, None),
            reading("a", 18, 0.93, None),
        ],
        turns: vec![turn("a", 4, TurnKind::Taken)],
        ..Rows::default()
    };
    let u = usage(&rows, t(-60), t(60));
    let q = &u.quota[0];
    assert_eq!(q.owner, QuotaOwner::Agent(id("a")));
    assert_eq!((q.readings, q.turns), (7, 1));
    assert_eq!(q.koine.episodes, 1);
    assert!(close(q.koine.spent, 0.05));
    assert_eq!(q.direct.episodes, 1);
    assert!(close(q.direct.spent, 0.02));
    assert!(close(q.per_turn.unwrap().p50, 0.05));

    // A refunded turn did not start: the same spend is then direct.
    rows.turns.push(turn("a", 4, TurnKind::Refunded));
    let q = &usage(&rows, t(-60), t(60)).quota[0];
    assert_eq!((q.turns, q.koine.episodes, q.direct.episodes), (0, 0, 2));
    assert_eq!(q.per_turn, None);
}

#[test]
fn a_reset_or_a_long_gap_is_not_spend() {
    let mut after_reset = reading("a", 2, 0.90, None);
    after_reset.resets_at = Some(t(600));
    let rows = Rows {
        readings: vec![
            reading("a", 0, 0.50, None),
            // The window reset in between: the jump up and the next drop
            // are not one episode.
            after_reset,
            // 20 minutes without readings: unknown.
            Reading {
                at: t(22),
                remaining: 0.80,
                resets_at: Some(t(600)),
                ..reading("a", 0, 0.0, None)
            },
        ],
        turns: vec![turn("a", 1, TurnKind::Taken)],
        ..Rows::default()
    };
    let q = &usage(&rows, t(-60), t(60)).quota[0];
    assert_eq!(q.koine, Spend::default());
    assert_eq!(q.direct, Spend::default());
}

#[test]
fn agents_on_one_account_share_its_readings_and_turns() {
    let acct = Some("k1");
    let rows = Rows {
        readings: vec![
            reading("a", 0, 0.80, acct),
            reading("b", 1, 0.80, acct),
            reading("a", 2, 0.76, acct),
            reading("b", 3, 0.74, acct),
            reading("a", 8, 0.74, acct),
            // Another agent with no account is its own quota.
            reading("c", 0, 0.50, None),
            reading("c", 1, 0.40, None),
        ],
        turns: vec![
            turn("a", 1, TurnKind::Taken),
            turn("b", 2, TurnKind::Taken),
            turn("c", 1, TurnKind::Refused),
        ],
        ..Rows::default()
    };
    let u = usage(&rows, t(-60), t(60));
    let shared = u
        .quota
        .iter()
        .find(|q| q.owner == QuotaOwner::Account("k1".into()))
        .unwrap();
    assert_eq!(shared.agents, vec![id("a"), id("b")]);
    assert_eq!(shared.turns, 2);
    assert!(close(shared.koine.spent, 0.06));
    assert!(close(shared.per_turn.unwrap().p50, 0.03));
    let alone = u
        .quota
        .iter()
        .find(|q| q.owner == QuotaOwner::Agent(id("c")))
        .unwrap();
    assert_eq!(alone.turns, 0);
    assert!(close(alone.direct.spent, 0.10));
}

fn pause(agent: &str, min: i64, paused: bool, remaining: f64) -> PauseRow {
    PauseRow {
        agent: id(agent),
        at: t(min),
        paused,
        window: "5h".into(),
        remaining,
        threshold: 0.17,
    }
}

#[test]
fn pauses_last_until_resumed_or_the_bridge_restarts_and_show_what_was_spent_after() {
    let rows = Rows {
        readings: vec![
            reading("a", 11, 0.15, None),
            reading("a", 12, 0.12, None),
            reading("a", 30, 0.30, None),
        ],
        pauses: vec![
            // Before the window and still on at its start.
            pause("b", -30, true, 0.10),
            pause("a", 10, true, 0.16),
            // Another window while paused: the same pause.
            pause("a", 15, true, 0.04),
            pause("a", 20, false, 0.30),
        ],
        life: vec![LifeRow {
            agent: id("b"),
            at: t(5),
            stop_clean: Some(true),
        }],
        ..Rows::default()
    };
    let u = usage(&rows, t(0), t(60));
    assert_eq!(u.pauses.len(), 2);
    let a = &u.pauses[0];
    assert_eq!((a.agent.clone(), a.at), (id("a"), t(10)));
    assert!(close(a.lowest, 0.12) && close(a.spent_after, 0.04));
    assert_eq!(
        (a.ended_at, a.ended, a.paused_secs),
        (Some(t(20)), Some("resumed"), 600)
    );
    let b = &u.pauses[1];
    assert_eq!((b.ended, b.paused_secs), (Some("stopped"), 300));
    let per = |who: &str| u.agents.iter().find(|x| x.agent == Some(id(who))).unwrap();
    assert_eq!((per("a").pauses, per("a").paused_secs), (1, 600));
    // A pause that started before the window counts its time, not itself.
    assert_eq!((per("b").pauses, per("b").paused_secs), (0, 300));

    // Still paused at the end of the window.
    let open = Rows {
        pauses: vec![pause("a", 50, true, 0.1)],
        ..Rows::default()
    };
    let p = &usage(&open, t(0), t(60)).pauses[0];
    assert_eq!((p.ended, p.paused_secs), (None, 600));
}

fn delivery(agent: &str, min: i64, failure: Option<&str>, latency_ms: u64) -> DeliveryRow {
    DeliveryRow {
        agent: id(agent),
        at: t(min),
        failure: failure.map(str::to_owned),
        latency_ms,
        bound: failure.is_none(),
    }
}

#[test]
fn deliveries_messages_and_stops_add_up_per_agent() {
    let rows = Rows {
        deliveries: vec![
            delivery("a", 0, None, 100),
            delivery("a", 1, Some("transient"), 5),
            delivery("a", 2, Some("transient"), 5),
            delivery("a", 63, Some("timeout"), 30_000),
            delivery("a", 64, None, 300),
            delivery("a", 65, Some("permanent"), 5),
        ],
        life: vec![LifeRow {
            agent: id("a"),
            at: t(70),
            stop_clean: Some(false),
        }],
        pairs: vec![
            Pair {
                from: id("a"),
                to: Some(id("b")),
                allowed: 4,
                denied: 1,
            },
            Pair {
                from: id("b"),
                to: None,
                allowed: 9,
                denied: 0,
            },
        ],
        lost: HashMap::from([(id("a"), 3)]),
        ..Rows::default()
    };
    let u = usage(&rows, t(0), t(120));
    let a = u.agents.iter().find(|x| x.agent == Some(id("a"))).unwrap();
    assert_eq!(a.delivered, 2);
    assert_eq!(
        (a.failed.transient, a.failed.timeout, a.failed.permanent),
        (2, 1, 1)
    );
    assert_eq!(a.longest_failure_run, 3);
    assert_eq!(a.unbound, 4);
    assert_eq!(a.latency_ms.unwrap().max, 300.0);
    assert_eq!((a.unclean_stops, a.lost, a.sent, a.denied), (1, 3, 4, 1));
    let b = u.agents.iter().find(|x| x.agent == Some(id("b"))).unwrap();
    // A broadcast reaches no one agent.
    assert_eq!((b.received, b.sent), (4, 9));
    assert_eq!(u.failures_by_hour[10], 2);
    assert_eq!(u.failures_by_hour[11], 2);
    // Busiest pair first.
    assert_eq!(u.pairs[0].from, id("b"));
}
