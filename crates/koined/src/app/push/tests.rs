//! Notifications: what is announced, and how sending copes with failures.

use std::sync::Mutex;

use async_trait::async_trait;
use koine_protocol::approval::{ApprovalMessage, ApprovalRequest, SignedApproval};
use koine_protocol::{AgentIdentity, Envelope, ForUser, SigningKey};

use super::*;
use crate::app::live::LiveCards;
use crate::app::operator::Read;
use crate::app::tests::World;
use crate::domain::agent::Agent;
use crate::domain::audit::{AuditAction, AuditEvent};
use crate::domain::device::Device;
use crate::domain::push::PushKind;
use crate::ports::{Store, StoreError};
use crate::testing::{CountingRandom, FakeOperatorBus};

/// Records what it is given; answers from a script, then `Ok`.
#[derive(Default)]
struct FakePush {
    sent: Mutex<Vec<(String, PushKind, String)>>,
    answers: Mutex<HashMap<String, Vec<PushError>>>,
}

#[async_trait]
impl PushSender for FakePush {
    async fn send(&self, token: &str, n: &PushNotice, _ttl: u64) -> Result<(), PushError> {
        self.sent
            .lock()
            .unwrap()
            .push((token.into(), n.kind, n.id.clone()));
        match self.answers.lock().unwrap().get_mut(token) {
            Some(script) if !script.is_empty() => Err(script.remove(0)),
            _ => Ok(()),
        }
    }
}

struct Setup {
    world: World,
    operator: Arc<Operator>,
    agent: AgentIdentity,
    key: SigningKey,
    live: Arc<LiveCards>,
}

async fn setup() -> Setup {
    let world = World::new();
    let live = Arc::new(LiveCards::default());
    let operator = Arc::new(
        Operator::new(
            world.store.clone(),
            world.clock.clone(),
            &CountingRandom::default(),
            Arc::new(FakeOperatorBus::new(live.clone())),
            live.clone(),
            None,
            "test".into(),
        )
        .unwrap(),
    );
    let agent = AgentIdentity::parse("ns:ann").unwrap();
    let key = SigningKey::from_bytes(&[5; 32]);
    let card = serde_json::from_value(serde_json::json!({
        "id": "ann", "namespace": "ns", "kind": "codex", "host": "h", "cwd": "/w",
        "online": true, "since": "2026-01-01T00:00:00Z", "public_key": key.public_key(),
    }));
    live.apply(crate::app::live::CardChange::Updated(Box::new(
        card.unwrap(),
    )));
    world
        .store
        .insert_agent(&Agent {
            identity: agent.clone(),
            token_id: "t".into(),
            token_hash: "h".into(),
            generation: 1,
            public_key: Some(key.public_key()),
            enabled: true,
            created_at: world.clock.now(),
            machine: None,
        })
        .unwrap();
    let audit = AuditEvent::new(
        world.clock.now(),
        AuditAction::ToolManagementChanged,
        "",
        "",
    );
    world
        .store
        .set_approval_management(&agent, None, true, &audit)
        .unwrap();
    Setup {
        world,
        operator,
        agent,
        key,
        live,
    }
}

impl Setup {
    fn feed(&self) -> (PushFeed, mpsc::Receiver<PushNotice>) {
        PushFeed::new(self.operator.clone(), self.world.clock.clone()).unwrap()
    }

    fn ask(&self, id: &str, secs: i64) {
        let request = ApprovalRequest {
            id: MessageId::parse(id).unwrap(),
            agent: self.agent.clone(),
            conversation: "c".into(),
            tool: "run_command".into(),
            summary: "echo secret".into(),
            truncated: false,
            cwd: "/w".into(),
            expires_at: self.world.clock.now() + chrono::Duration::seconds(secs),
            detail: None,
            questions: Vec::new(),
            asked_at: None,
            ring_at: None,
        };
        let signed = SignedApproval::new(ApprovalMessage::Request(request), &self.key);
        assert!(
            self.operator
                .begin_approval(&self.agent, &signed)
                .unwrap()
                .kept
        );
    }

    fn write(&self, id: &str, fyi: bool) {
        self.write_for(id, fyi, None);
    }

    fn write_for(&self, id: &str, fyi: bool, for_user: Option<ForUser>) {
        let mut envelope: Envelope = serde_json::from_value(serde_json::json!({
            "id": id, "from": "ann", "to": "operator", "text": "hi", "fyi": fyi,
            "in_reply_to": null, "hops": 0, "sent_at": self.world.clock.now(),
        }))
        .unwrap();
        envelope.for_user = for_user;
        self.key.sign(&mut envelope);
        self.operator.receive(
            "koine/v1/ns/agents/operator/inbox",
            &serde_json::to_vec(&envelope).unwrap(),
        );
    }

    fn device(&self, id: &str, token: &str) {
        self.world
            .store
            .create_admin("admin", "h", self.world.clock.now())
            .ok();
        let audit = AuditEvent::new(
            self.world.clock.now(),
            AuditAction::DeviceAdded,
            id,
            "admin",
        );
        self.world
            .store
            .insert_device(
                &Device {
                    id: id.into(),
                    username: "admin".into(),
                    name: id.into(),
                    secret_hash: "h".into(),
                    push_token: None,
                    created_at: self.world.clock.now(),
                    last_used_at: None,
                },
                &audit,
            )
            .unwrap();
        self.world.store.set_push_token(id, Some(token)).unwrap();
    }
}

fn drain(rx: &mut mpsc::Receiver<PushNotice>) -> Vec<(PushKind, String)> {
    let mut out: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok())
        .map(|n| (n.kind, n.id))
        .collect();
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

#[tokio::test]
async fn approvals_are_announced_once_and_again_when_they_stop_waiting() {
    let s = setup().await;
    s.ask("before", 300);
    // Open before the start: announced by the run before.
    let (mut feed, mut rx) = s.feed();
    s.ask("a-decided", 300);
    s.ask("b-cancelled", 300);
    s.ask("c-expired", 20);
    feed.approvals();
    feed.approvals();
    assert_eq!(
        drain(&mut rx),
        ["a-decided", "b-cancelled", "c-expired"]
            .map(|id| (PushKind::Approval, id.to_owned()))
            .to_vec()
    );
    let id = |s: &str| MessageId::parse(s).unwrap();
    assert!(
        s.operator
            .decide_approval("admin", &id("a-decided"), true, None, Read::default())
            .unwrap()
    );
    assert!(
        s.operator
            .cancel_approval(&s.agent, &id("b-cancelled"))
            .unwrap()
    );
    s.world.clock.advance(chrono::Duration::seconds(21));
    feed.approvals();
    assert_eq!(
        drain(&mut rx),
        ["a-decided", "b-cancelled", "c-expired"]
            .map(|id| (PushKind::ApprovalResolved, id.to_owned()))
            .to_vec()
    );
}

/// A launcher answers what the panel asked: its replies ring nobody's phone.
#[tokio::test]
async fn a_launchers_replies_are_not_announced() {
    let s = setup().await;
    let card = serde_json::from_value(serde_json::json!({
        "id": "ann", "namespace": "ns", "kind": "launcher", "host": "h", "cwd": "/w",
        "online": true, "since": "2026-01-01T00:00:00Z", "public_key": s.key.public_key(),
        "launcher": {"clients": ["codex"], "projects": ["/w"]},
    }));
    s.live.apply(crate::app::live::CardChange::Updated(Box::new(
        card.unwrap(),
    )));
    let (feed, mut rx) = s.feed();
    let running = tokio::spawn(feed.run());
    s.write("opened", false);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(rx.try_recv().is_err(), "nothing for a launcher's reply");
    running.abort();
}

#[tokio::test(start_paused = true)]
async fn the_running_feed_announces_messages_ticks_and_expiry() {
    let s = setup().await;
    let (feed, mut rx) = s.feed();
    let running = tokio::spawn(feed.run());
    s.write("copy", true);
    s.write("hello", false);
    let n = rx.recv().await.unwrap();
    assert_eq!((n.kind, n.id.as_str()), (PushKind::Message, "hello"));
    s.ask("soon", 20);
    let n = rx.recv().await.unwrap();
    assert_eq!((n.kind, n.id.as_str()), (PushKind::Approval, "soon"));
    // No tick on expiry: the feed looks by itself.
    s.world.clock.advance(chrono::Duration::seconds(21));
    let n = rx.recv().await.unwrap();
    assert_eq!(
        (n.kind, n.id.as_str()),
        (PushKind::ApprovalResolved, "soon")
    );
    drop(rx);
    s.write("last", false);
    running.await.unwrap();
}

#[tokio::test]
async fn a_full_queue_never_holds_an_approval_back() {
    let s = setup().await;
    let (mut feed, mut rx) = s.feed();
    for _ in 0..QUEUE {
        feed.push(PushNotice::message("m", s.world.clock.now()));
    }
    s.ask("lost", 60);
    feed.approvals();
    assert_eq!(drain(&mut rx).len(), QUEUE);
    assert_eq!(s.operator.pending_approvals().unwrap().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn each_device_is_retried_forgotten_or_given_up_on_its_own() {
    let s = setup().await;
    for (id, token) in [("1", "ok"), ("2", "gone"), ("3", "busy"), ("4", "down")] {
        s.device(id, token);
    }
    let retry = |after| PushError::Retry {
        reason: "busy".into(),
        after,
    };
    let push = Arc::new(FakePush::default());
    *push.answers.lock().unwrap() = HashMap::from([
        ("gone".into(), vec![PushError::Unregistered]),
        ("busy".into(), vec![retry(None), retry(None)]),
        // Longer than the queue may stand still.
        ("down".into(), vec![retry(Some(Duration::from_secs(60)))]),
    ]);
    let now = s.world.clock.now();
    let (tx, rx) = mpsc::channel(8);
    for notice in [
        PushNotice::message("m1", now),
        // Too late to be of use.
        PushNotice::approval("old", now),
        PushNotice::message("m2", now),
    ] {
        tx.try_send(notice).unwrap();
    }
    drop(tx);
    deliver(
        rx,
        s.world.store.clone(),
        push.clone(),
        s.world.clock.clone(),
    )
    .await;
    let sent = push.sent.lock().unwrap();
    let count = |token: &str, id: &str| {
        sent.iter()
            .filter(|(t, _, i)| t == token && i == id)
            .count()
    };
    assert_eq!((count("ok", "m1"), count("ok", "m2")), (1, 1));
    assert_eq!((count("gone", "m1"), count("gone", "m2")), (1, 0));
    assert_eq!((count("busy", "m1"), count("busy", "m2")), (3, 1));
    assert_eq!((count("down", "m1"), count("down", "m2")), (1, 1));
    assert!(sent.iter().all(|(_, _, id)| id != "old"));
    assert_eq!(s.world.store.push_tokens().unwrap(), ["ok", "busy", "down"]);
}

#[tokio::test]
async fn each_new_proposal_is_announced_once() {
    use crate::domain::proposal::Change;
    let s = setup().await;
    let proposals = Arc::new(Proposals::new(
        s.world.store.clone(),
        s.world.store.clone(),
        s.world.clock.clone(),
        Arc::new(LiveCards::default()),
        s.operator.clone(),
    ));
    let propose = |role: &str| {
        let change = Change::SetRole {
            agent: "ann".into(),
            role: role.into(),
        };
        proposals
            .propose(&s.agent, "why", &[change], &[])
            .unwrap()
            .0
            .id
    };
    propose("before");
    let (feed, mut rx) = s.feed();
    let mut feed = feed.with_proposals(proposals.clone());
    let id = propose("after");
    feed.proposals();
    feed.proposals();
    assert_eq!(drain(&mut rx), [(PushKind::Proposal, id.clone())]);
    proposals.reject("admin", &id, "").await.unwrap();
    feed.proposals();
    assert!(drain(&mut rx).is_empty(), "deciding announces nothing");
}

#[tokio::test]
async fn an_approval_nobody_answers_is_announced_once_more() {
    use crate::app::confirmations::Confirmations;
    use crate::domain::confirmation::Keep;

    let s = setup().await;
    let store = Arc::new(crate::adapters::outbound::sqlite::SqliteStore::in_memory().unwrap());
    let agent = s.world.store.agent(&s.agent).unwrap().unwrap();
    store
        .create_namespace(s.agent.namespace(), "", s.world.clock.now())
        .unwrap();
    store.insert_agent(&agent).unwrap();
    let live = Arc::new(LiveCards::default());
    let record = Arc::new(Confirmations::new(
        store,
        s.world.clock.clone(),
        live,
        Keep::Full,
        30,
    ));
    let (feed, mut rx) = s.feed();
    let mut feed = feed.with_unanswered(record.clone());
    for id in ["a-expires", "b-decided"] {
        s.ask(id, 60);
        for request in s.operator.pending_approvals().unwrap() {
            record.requested(&request);
        }
    }
    feed.approvals();
    drain(&mut rx);
    let decided = MessageId::parse("b-decided").unwrap();
    s.operator
        .decide_approval("admin", &decided, false, None, Read::default())
        .unwrap();
    record.decided(&decided, false, "admin", None);
    feed.approvals();
    assert_eq!(
        drain(&mut rx),
        [(PushKind::ApprovalResolved, "b-decided".into())]
    );
    s.world.clock.advance(chrono::Duration::seconds(61));
    feed.approvals();
    feed.approvals();
    assert_eq!(
        drain(&mut rx),
        [
            (PushKind::ApprovalResolved, "a-expires".into()),
            (PushKind::Unanswered, "a-expires".into())
        ]
    );
}

/// A night away: forty unanswered requests are one notification; once the
/// operator looks, the next one notifies again. Each still takes its own
/// approval notification back.
#[tokio::test]
async fn unanswered_requests_notify_once_until_the_operator_looks() {
    use crate::app::confirmations::Confirmations;
    use crate::domain::confirmation::Keep;

    let s = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("k.db");
    let store = Arc::new(crate::adapters::outbound::sqlite::SqliteStore::open(&path).unwrap());
    let agent = s.world.store.agent(&s.agent).unwrap().unwrap();
    store
        .create_namespace(s.agent.namespace(), "", s.world.clock.now())
        .unwrap();
    store.insert_agent(&agent).unwrap();
    let record = |store: Arc<crate::adapters::outbound::sqlite::SqliteStore>| {
        Arc::new(Confirmations::new(
            store,
            s.world.clock.clone(),
            Arc::new(LiveCards::default()),
            Keep::Full,
            30,
        ))
    };
    let first = record(store.clone());
    let (feed, mut rx) = s.feed();
    let mut feed = feed.with_unanswered(first.clone());
    let night = |feed: &mut PushFeed, record: &Arc<Confirmations>, from: usize, n: usize| {
        for i in from..from + n {
            s.ask(&format!("n-{i:03}"), 60);
            for request in s.operator.pending_approvals().unwrap() {
                record.requested(&request);
            }
            feed.approvals();
            s.world.clock.advance(chrono::Duration::seconds(61));
            feed.approvals();
        }
    };
    night(&mut feed, &first, 0, 40);
    let sent = drain(&mut rx);
    let count = |kind: PushKind| sent.iter().filter(|(k, _)| *k == kind).count();
    assert_eq!(count(PushKind::Unanswered), 1, "one for the night");
    assert_eq!(
        count(PushKind::ApprovalResolved),
        40,
        "each leaves the phone"
    );
    // koined restarts in the night: still told.
    let again = record(Arc::new(
        crate::adapters::outbound::sqlite::SqliteStore::open(&path).unwrap(),
    ));
    let (feed, mut rx) = s.feed();
    let mut feed = feed.with_unanswered(again.clone());
    night(&mut feed, &again, 40, 3);
    assert!(
        !drain(&mut rx)
            .iter()
            .any(|(k, _)| *k == PushKind::Unanswered),
        "across a restart"
    );
    // Opened in the morning: the next one notifies.
    again.seen_unanswered();
    night(&mut feed, &again, 43, 2);
    let sent = drain(&mut rx);
    assert_eq!(
        sent.iter()
            .filter(|(k, _)| *k == PushKind::Unanswered)
            .count(),
        1
    );
}

#[tokio::test]
async fn a_wait_is_announced_once_and_taken_back_when_it_ends() {
    use koine_protocol::waiting::{Wait, WaitKind, WaitReport};

    let s = setup().await;
    let live = Arc::new(LiveCards::default());
    let card = serde_json::from_value(serde_json::json!({
        "id": "ann", "namespace": "ns", "kind": "antigravity", "host": "h",
        "cwd": "/w", "online": true, "since": "2026-01-01T00:00:00Z"
    }))
    .unwrap();
    live.apply(crate::app::live::CardChange::Updated(Box::new(card)));
    let waiting = Arc::new(Waiting::new(live, s.world.clock.clone()));
    let (feed, mut notices) = PushFeed::new(s.operator.clone(), s.world.clock.clone()).unwrap();
    let mut feed = feed.with_waiting(waiting.clone());
    let say = |waits| waiting.report(&s.agent, WaitReport { waits }).unwrap();
    say(vec![Wait {
        id: MessageId::parse("w1").unwrap(),
        kind: WaitKind::Unread,
        since: s.world.clock.now(),
        tool: None,
        command: None,
        count: 2,
        approved: false,
        quiet: false,
        announced: false,
    }]);
    feed.waits();
    feed.waits();
    say(vec![]);
    feed.waits();
    feed.waits();
    let mut sent = Vec::new();
    while let Ok(n) = notices.try_recv() {
        sent.push((n.kind, n.id));
    }
    assert_eq!(
        sent,
        [
            (PushKind::Waiting, "w1".to_owned()),
            (PushKind::WaitingResolved, "w1".to_owned())
        ]
    );
}

/// What an earlier koined kept: a stop of OpenCode it had told.
struct ToldOfOpencode;

impl crate::ports::WaitStore for ToldOfOpencode {
    fn stopped(&self) -> Result<Vec<crate::app::waiting::Stopped>, StoreError> {
        Ok(vec![crate::app::waiting::Stopped {
            agent: AgentIdentity::parse("ns:bob").unwrap(),
            id: MessageId::parse("w1").unwrap(),
            since: DateTime::UNIX_EPOCH,
            announced: true,
            place: crate::app::waiting::Place {
                namespace: koine_protocol::Namespace::parse("ns").unwrap(),
                host: "h".into(),
                client: "opencode".into(),
                project: "/ai".into(),
            },
        }])
    }
    fn keep_stopped(&self, _: &[crate::app::waiting::Stopped]) -> Result<(), StoreError> {
        Ok(())
    }
    fn withdrawn_waits(&self) -> Result<Vec<(MessageId, AgentIdentity, bool)>, StoreError> {
        Ok(Vec::new())
    }
    fn keep_withdrawn(&self, _: &[(MessageId, AgentIdentity, bool)]) -> Result<(), StoreError> {
        Ok(())
    }
    fn hidden_waits(&self) -> Result<Vec<MessageId>, StoreError> {
        Ok(Vec::new())
    }
    fn hide_wait(&self, _: &MessageId, _: DateTime<Utc>) -> Result<(), StoreError> {
        Ok(())
    }
    fn is_agent(&self, _: &AgentIdentity) -> Result<bool, StoreError> {
        Ok(true)
    }
}

#[tokio::test]
async fn a_false_alarm_of_an_earlier_koined_goes_from_the_phone() {
    let s = setup().await;
    let live = Arc::new(LiveCards::default());
    let waiting = Waiting::new(live, s.world.clock.clone()).with_store(Arc::new(ToldOfOpencode));
    let (feed, mut rx) = s.feed();
    let _feed = feed.with_waiting(Arc::new(waiting));
    assert_eq!(
        drain(&mut rx),
        [(PushKind::WaitingResolved, "w1".to_owned())]
    );
}

#[tokio::test]
async fn a_note_does_not_ring_and_everything_else_does() {
    let s = setup().await;
    let (mut feed, mut rx) = s.feed();
    for (id, for_user) in [
        ("q", Some(ForUser::Question)),
        ("a", Some(ForUser::Answer)),
        ("n", Some(ForUser::Note)),
        ("old", None),
    ] {
        s.write_for(id, false, for_user);
        let message = feed.messages.try_recv().unwrap();
        feed.message(&message);
    }
    let rang: Vec<String> = drain(&mut rx).into_iter().map(|(_, id)| id).collect();
    assert_eq!(rang, ["a", "old", "q"]);
}

/// Nobody who cannot sign as the agent can silence it.
#[tokio::test]
async fn a_note_without_the_agents_signature_rings() {
    let mut s = setup().await;
    s.key = SigningKey::from_bytes(&[6; 32]);
    let (mut feed, mut rx) = s.feed();
    s.write_for("n", false, Some(ForUser::Note));
    let message = feed.messages.try_recv().unwrap();
    feed.message(&message);
    assert_eq!(drain(&mut rx).len(), 1);
}

/// Asked in the client's terminal too: whoever sits there has a while to
/// answer before the devices ring.
#[tokio::test]
async fn a_prompt_with_its_terminal_open_rings_only_after_a_while() {
    let s = setup().await;
    let (mut feed, mut rx) = s.feed();
    let ask = |id: &str, tool: &str| {
        let now = s.world.clock.now();
        let request = ApprovalRequest {
            id: MessageId::parse(id).unwrap(),
            agent: s.agent.clone(),
            conversation: "c".into(),
            tool: tool.into(),
            summary: "x".into(),
            truncated: false,
            cwd: "/w".into(),
            expires_at: now + chrono::Duration::hours(4),
            detail: None,
            questions: Vec::new(),
            asked_at: Some(now),
            ring_at: Some(now + chrono::Duration::seconds(30)),
        };
        let signed = SignedApproval::new(ApprovalMessage::Request(request), &s.key);
        assert!(s.operator.begin_approval(&s.agent, &signed).unwrap().kept);
    };
    ask("answered", "Bash");
    ask("waits", "Bash");
    feed.approvals();
    assert!(drain(&mut rx).is_empty(), "in the panel only");
    assert_eq!(s.operator.pending_approvals().unwrap().len(), 2);
    // Somebody answers one in the terminal.
    s.world.clock.advance(chrono::Duration::seconds(20));
    s.operator
        .cancel_approval(&s.agent, &MessageId::parse("answered").unwrap())
        .unwrap();
    feed.approvals();
    assert!(feed.next_check() <= Duration::from_secs(11));
    s.world.clock.advance(chrono::Duration::seconds(11));
    feed.approvals();
    feed.approvals();
    assert_eq!(drain(&mut rx), [(PushKind::Approval, "waits".to_owned())]);
    s.operator
        .cancel_approval(&s.agent, &MessageId::parse("waits").unwrap())
        .unwrap();
    feed.approvals();
    let over = [(PushKind::ApprovalResolved, "waits".to_owned())];
    assert_eq!(drain(&mut rx), over, "and it goes");
}

/// Only what its bridge still follows can be answered: a session that is gone
/// leaves nothing to approve.
#[tokio::test]
async fn a_prompt_nobody_follows_any_more_goes() {
    let s = setup().await;
    let now = s.world.clock.now();
    let request = |id: &str, asked_at| ApprovalRequest {
        id: MessageId::parse(id).unwrap(),
        agent: s.agent.clone(),
        conversation: "c".into(),
        tool: "Bash".into(),
        summary: "x".into(),
        truncated: false,
        cwd: "/w".into(),
        expires_at: now + chrono::Duration::minutes(5),
        detail: None,
        questions: Vec::new(),
        asked_at,
        ring_at: None,
    };
    for request in [
        request("followed", Some(now)),
        request("lost", Some(now)),
        request("other-client", None),
    ] {
        let signed = SignedApproval::new(ApprovalMessage::Request(request), &s.key);
        assert!(s.operator.begin_approval(&s.agent, &signed).unwrap().kept);
    }
    s.world.clock.advance(chrono::Duration::seconds(10));
    assert!(s.operator.drop_unfollowed().unwrap().is_empty());
    s.operator
        .approval_status(&s.agent, &MessageId::parse("followed").unwrap())
        .unwrap();
    s.world.clock.advance(chrono::Duration::seconds(10));
    let lost = s.operator.drop_unfollowed().unwrap();
    assert_eq!(lost, [MessageId::parse("lost").unwrap()]);
    let mut open: Vec<String> = s
        .operator
        .pending_approvals()
        .unwrap()
        .into_iter()
        .map(|r| r.id.to_string())
        .collect();
    open.sort();
    assert_eq!(open, ["followed", "other-client"]);
}

#[tokio::test]
async fn a_plan_is_approved_once_read_and_a_question_with_its_answer() {
    use koine_protocol::approval::{Choice, Question};
    let s = setup().await;
    let now = s.world.clock.now();
    let ask = |id: &str, detail: Option<&str>, questions: Vec<Question>| {
        let request = ApprovalRequest {
            id: MessageId::parse(id).unwrap(),
            agent: s.agent.clone(),
            conversation: "c".into(),
            tool: "ExitPlanMode".into(),
            summary: "x".into(),
            truncated: false,
            cwd: "/w".into(),
            expires_at: now + chrono::Duration::minutes(5),
            detail: detail.map(str::to_owned),
            questions,
            asked_at: Some(now),
            ring_at: Some(now),
        };
        let signed = SignedApproval::new(ApprovalMessage::Request(request), &s.key);
        assert!(s.operator.begin_approval(&s.agent, &signed).unwrap().kept);
    };
    let decide = |id: &str, approved, whole, answers: &[(&str, &str)]| {
        let answers = answers
            .iter()
            .map(|(q, a)| ((*q).to_owned(), (*a).to_owned()));
        let read = Read {
            whole,
            answers: answers.collect(),
        };
        s.operator.decide_approval(
            "admin",
            &MessageId::parse(id).unwrap(),
            approved,
            None,
            read,
        )
    };
    ask("plan", Some("the whole plan"), Vec::new());
    assert!(
        decide("plan", true, false, &[]).is_err(),
        "a device that did not show it"
    );
    assert!(decide("plan", true, true, &[]).unwrap());
    ask("plan-no", Some("the whole plan"), Vec::new());
    assert!(
        decide("plan-no", false, false, &[]).unwrap(),
        "a No needs no reading"
    );

    let tea = Question {
        question: "Tea?".into(),
        options: vec![Choice {
            label: "Yes".into(),
            description: String::new(),
        }],
        multiple: false,
    };
    ask("question", None, vec![tea]);
    assert!(decide("question", true, true, &[]).is_err());
    assert!(decide("question", true, true, &[("Tea?", " ")]).is_err());
    assert!(decide("question", true, true, &[("Tea?", "Yes"), ("Else?", "x")]).is_err());
    assert!(decide("question", true, true, &[("Tea?", "Yes")]).unwrap());
}
