//! The record of confirmations over HTTP.

use koine_protocol::approval::{ApprovalMessage, ApprovalRequest, SignedApproval};
use koine_protocol::{AgentIdentity, MessageId, SigningKey};

use super::*;

const RECORD: &str = "/api/v1/admin/confirmations";

struct Bus {
    api: Api,
    s: Session,
    bearer: String,
}

/// `m-ann` of `team`, connected; the panel manages it if `managed`.
async fn bus(managed: bool) -> Bus {
    let api = api();
    let s = login(&api).await;
    let ns = json!({"name": "team"});
    post(&api, &s, "/api/v1/admin/namespaces", ns).await;
    let (_, _, machine) = enroll_machine(&api, &s, "team", "m").await;
    let r = provision(&api, &machine, "m-ann", 51).await;
    let bearer = format!("Bearer {}", r.body["token"].as_str().unwrap());
    let card = Box::new(online("team", "m-ann"));
    api.live.apply(crate::app::live::CardChange::Updated(card));
    let b = Bus { api, s, bearer };
    if managed {
        b.manage(None, true).await;
    }
    b
}

impl Bus {
    async fn manage(&self, conversation: Option<&str>, managed: bool) {
        let uri = "/api/v1/admin/approval-management/team:m-ann";
        let body = json!({"managed": managed, "conversation": conversation});
        let r = put(&self.api, &self.s, uri, body).await;
        assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    }

    async fn agent(&self, method: &str, uri: &str, body: Value) -> Resp {
        let auth = [("authorization", self.bearer.as_str())];
        call(&self.api.public, method, uri, "198.51.100.2", &auth, body).await
    }

    /// Asks the operator about `command`; the request's id.
    async fn ask(&self, n: usize, command: &str) -> String {
        let id = format!("ask-{n}");
        let request = ApprovalRequest {
            id: MessageId::parse(&id).unwrap(),
            agent: AgentIdentity::parse("team:m-ann").unwrap(),
            conversation: "c1".into(),
            tool: "run_command".into(),
            summary: command.into(),
            truncated: false,
            cwd: concat!("/home", "/ana/work").into(),
            expires_at: self.api.world.clock.now() + chrono::Duration::seconds(300),
        };
        let key = SigningKey::from_bytes(&[51; 32]);
        let signed = SignedApproval::new(ApprovalMessage::Request(request), &key);
        let body = serde_json::to_value(&signed).unwrap();
        let r = self.agent("POST", "/api/v1/approvals", body).await;
        assert_eq!(r.status, StatusCode::ACCEPTED, "{:?}", r.body);
        id
    }

    async fn decide(&self, id: &str, approved: bool) {
        let uri = format!("/api/v1/admin/approvals/{id}");
        let r = post(&self.api, &self.s, &uri, json!({"approved": approved})).await;
        assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    }

    async fn read(&self, uri: &str) -> Value {
        let peer = "203.0.113.1";
        let r = call(
            &self.api.public,
            "GET",
            uri,
            peer,
            &self.s.read(),
            Value::Null,
        )
        .await;
        assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
        assert_eq!(r.headers["cache-control"], "no-store", "{uri}");
        r.body
    }

    async fn unseen(&self) -> Value {
        self.read(&format!("{RECORD}/unseen")).await["unseen"].clone()
    }

    fn left(&self) -> Value {
        json!({
            "at": self.api.world.clock.now(), "tool": "run_command", "client": "antigravity",
            "cwd": "/w", "command": "ls", "shape": {"group": "ls", "forms": [], "risky": false},
            "why": "no_rule", "left": "not_managed",
        })
    }
}

#[tokio::test]
async fn each_request_is_recorded_covered_with_how_it_ended() {
    let b = bus(true).await;
    let id = b.ask(1, "TOKEN=hunter2 cargo test -p koined").await;
    let more = json!({
        "request": id, "at": b.api.world.clock.now(), "tool": "run_command",
        "client": "antigravity", "cwd": "", "why": "broken_by_form",
    });
    let r = b.agent("POST", "/api/v1/confirmations", more).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    b.api.world.clock.advance(chrono::Duration::seconds(40));
    b.decide(&id, true).await;

    let all = b.read(&format!("{RECORD}/summary?days=7")).await;
    assert_eq!(all["total"], 1);
    let g = &all["groups"][0];
    assert_eq!(g["group"], "VAR=<x> cargo test -p <x>");
    assert_eq!(g["client"], "antigravity");
    assert_eq!((&g["approved"], &g["waited_secs"]), (&json!(1), &json!(40)));
    assert_eq!(g["forms"], json!({"env_prefix": 1}));
    assert_eq!(g["why"], json!({"broken_by_form": 1}));
    assert_eq!(g["suggestion"]["kind"], "habit");
    assert_eq!(all["agents"][0]["agent"], "team:m-ann");

    let uri =
        format!("{RECORD}?tool=run_command&group=VAR%3D%3Cx%3E%20cargo%20test%20-p%20%3Cx%3E");
    let list = b.read(&uri).await;
    let c = &list["confirmations"][0];
    assert_eq!(c["command"], "TOKEN=[hidden] cargo test -p koined");
    assert_eq!(c["cwd"], "~/work");
    assert_eq!(c["decided_by"], "admin");
    assert!(!list.to_string().contains("hunter2"));
    let audit = b.api.world.store.recent_events(50).unwrap();
    assert!(!audit.iter().any(|e| e.subject.contains("cargo")));
}

#[tokio::test]
async fn unanswered_and_withdrawn_ones_say_so() {
    let b = bus(true).await;
    b.ask(1, "ls").await;
    let gone = b.ask(2, "ls").await;
    let uri = format!("/api/v1/approvals/{gone}");
    b.agent("DELETE", &uri, Value::Null).await;
    b.api.world.clock.advance(chrono::Duration::seconds(301));
    let g = b.read(&format!("{RECORD}/summary")).await["groups"][0].clone();
    assert_eq!((&g["expired"], &g["in_client"]), (&json!(1), &json!(1)));
    assert_eq!(g["waiting"], 0);
}

#[tokio::test]
async fn what_does_not_reach_the_panel_is_told_until_it_is_managed() {
    let b = bus(false).await;
    for _ in 0..2 {
        let r = b.agent("POST", "/api/v1/confirmations", b.left()).await;
        assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    }
    let unseen = b.unseen().await;
    assert_eq!(unseen[0]["agent"], "team:m-ann");
    assert_eq!(unseen[0]["count"], 2);
    let g = b.read(&format!("{RECORD}/summary")).await["groups"][0].clone();
    assert_eq!(
        g["suggestion"],
        json!({"kind": "manage", "agents": ["team:m-ann"]})
    );

    b.api.world.clock.advance(chrono::Duration::seconds(1));
    b.manage(None, true).await;
    assert_eq!(b.unseen().await, json!([]), "from now on they arrive");
    b.api.world.clock.advance(chrono::Duration::seconds(1));
    b.manage(None, false).await;
    b.api.world.clock.advance(chrono::Duration::seconds(1));
    b.agent("POST", "/api/v1/confirmations", b.left()).await;
    assert_eq!(b.unseen().await[0]["count"], 1);

    let hide = format!("{RECORD}/unseen/team:m-ann/hide");
    let peer = "203.0.113.1";
    let r = call(&b.api.public, "POST", &hide, peer, &b.s.read(), Value::Null).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "no CSRF");
    let r = post(&b.api, &b.s, &hide, Value::Null).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    b.agent("POST", "/api/v1/confirmations", b.left()).await;
    assert_eq!(b.unseen().await, json!([]));
}

#[tokio::test(start_paused = true)]
async fn an_older_bridge_that_asks_and_sends_nothing_is_noticed() {
    let b = bus(false).await;
    let asks = "/api/v1/approvals/management";
    let settle = async || tokio::time::sleep(std::time::Duration::from_secs(11)).await;
    b.agent("GET", asks, Value::Null).await;
    assert_eq!(b.unseen().await, json!([]), "its request may still come");
    settle().await;
    assert_eq!(b.unseen().await[0]["count"], 1);

    // One managed conversation: its request does come, and is not counted,
    // but the others still do not arrive.
    b.api.world.clock.advance(chrono::Duration::seconds(1));
    b.manage(Some("c1"), true).await;
    b.agent("GET", asks, Value::Null).await;
    b.ask(1, "ls").await;
    settle().await;
    assert_eq!(b.unseen().await[0]["count"], 1);
    b.manage(None, true).await;
    assert_eq!(b.unseen().await, json!([]), "all of them do");

    // A bridge that reports it is not counted twice.
    b.manage(None, false).await;
    b.api.world.clock.advance(chrono::Duration::seconds(1));
    b.agent("GET", asks, Value::Null).await;
    b.agent("POST", "/api/v1/confirmations", b.left()).await;
    settle().await;
    assert_eq!(b.unseen().await[0]["count"], 1);
}

#[tokio::test]
async fn reports_are_checked_and_only_for_the_operator_to_read() {
    let b = bus(true).await;
    let peer = "203.0.113.1";
    let uri = "/api/v1/confirmations";
    let r = call(&b.api.public, "POST", uri, peer, &[], b.left()).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    for (field, value) in [
        ("tool", json!("")),
        ("command", json!("x".repeat(501))),
        ("cwd", json!("a\nb")),
    ] {
        let mut report = b.left();
        report[field] = value;
        let r = b.agent("POST", uri, report).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{field}");
    }
    for path in ["", "/summary", "/unseen"] {
        let r = b
            .agent("GET", &format!("{RECORD}{path}"), Value::Null)
            .await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{path}");
    }
    // What a bridge forgot to cover is covered here.
    let mut report = b.left();
    report["command"] = json!("curl -H 'Authorization: Bearer hunter2'");
    b.agent("POST", uri, report).await;
    let list = b.read(&format!("{RECORD}?tool=run_command&group=ls")).await;
    assert_eq!(list["total"], 1);
    assert!(!list.to_string().contains("hunter2"));
}

#[tokio::test]
async fn an_agents_record_goes_with_it_and_old_ones_go() {
    let b = bus(true).await;
    b.ask(1, "ls").await;
    let store = &b.api.world.store.inner;
    let now = b.api.world.clock.now();
    use crate::ports::ConfirmationStore;
    let day = chrono::Duration::days(1);
    assert_eq!(store.confirmations(now - day, None).unwrap().len(), 1);
    store.prune_confirmations(now - day, 10).unwrap();
    assert_eq!(store.confirmations(now - day, None).unwrap().len(), 1);
    store.prune_confirmations(now + day, 10).unwrap();
    assert!(store.confirmations(now - day, None).unwrap().is_empty());
}
