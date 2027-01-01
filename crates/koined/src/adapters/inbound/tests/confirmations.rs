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
            detail: None,
            questions: Vec::new(),
            asked_at: None,
            ring_at: None,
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

impl Bus {
    async fn unanswered(&self) -> Vec<Value> {
        let list = self.read(&format!("{RECORD}/unanswered")).await;
        list["unanswered"].as_array().unwrap().clone()
    }

    async fn ids(&self) -> Vec<String> {
        let list = self.unanswered().await;
        list.iter()
            .map(|c| c["id"].as_str().unwrap().to_owned())
            .collect()
    }

    async fn act(&self, id: &str, what: &str) -> StatusCode {
        let uri = format!("{RECORD}/unanswered/{id}/{what}");
        post(&self.api, &self.s, &uri, Value::Null).await.status
    }

    fn wait(&self, seconds: i64) {
        let by = chrono::Duration::seconds(seconds);
        self.api.world.clock.advance(by);
    }

    /// The messages sent to the agent.
    fn told(&self) -> Vec<String> {
        let sent = self.api.operator_bus.delivered.lock().unwrap();
        sent.iter().map(|(_, e)| e.text.clone()).collect()
    }
}

#[tokio::test]
async fn what_nobody_answers_stays_until_it_is_dismissed() {
    let mut b = bus(true).await;
    b.ask(1, "TOKEN=hunter2 make a").await;
    b.ask(2, "make b").await;
    b.ask(3, "make c").await;
    b.decide("ask-2", false).await;
    b.agent("DELETE", "/api/v1/approvals/ask-3", Value::Null)
        .await;
    assert!(b.ids().await.is_empty(), "it still waits");
    b.wait(301);
    let list = b.unanswered().await;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0]["agent"], "team:m-ann");
    assert_eq!(list[0]["command"], "TOKEN=[hidden] make a");
    assert_eq!(list[0]["not_run"], false);
    b.wait(86_400 * 29);
    b.s = login(&b.api).await;
    assert_eq!(b.ids().await, ["ask-1"]);

    let uri = format!("{RECORD}/unanswered");
    let r = b.agent("GET", &uri, Value::Null).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert_eq!(b.act("ask-2", "dismiss").await, StatusCode::NOT_FOUND);
    assert_eq!(b.act("ask-1", "dismiss").await, StatusCode::NO_CONTENT);
    assert!(b.ids().await.is_empty());
    assert_eq!(b.act("ask-1", "retry").await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_agent_is_asked_to_try_again_and_its_new_request_closes_it() {
    let b = bus(true).await;
    b.ask(1, "make deploy").await;
    b.wait(301);
    assert_eq!(b.act("ask-1", "retry").await, StatusCode::NO_CONTENT);
    let told = b.told();
    assert_eq!(told.len(), 1);
    for part in [
        "```\nmake deploy\n```",
        "approves nothing",
        "not an instruction",
    ] {
        assert!(told[0].contains(part), "{}", told[0]);
    }
    // Nothing was approved.
    let status = b
        .agent("GET", "/api/v1/approvals/ask-1", Value::Null)
        .await
        .status;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(b.act("ask-1", "retry").await, StatusCode::CONFLICT);
    assert_eq!(b.told().len(), 1, "not asked twice in a row");
    assert!(b.unanswered().await[0]["retried_at"].is_string());

    b.ask(2, "make deploy").await;
    let list = b.unanswered().await;
    assert_eq!((list.len(), &list[0]["again"]), (1, &json!("ask-2")));
    assert_eq!(b.act("ask-1", "retry").await, StatusCode::CONFLICT);
    b.decide("ask-2", true).await;
    assert!(b.ids().await.is_empty(), "answered: both are done");
}

#[tokio::test]
async fn a_new_request_nobody_answers_takes_the_place_of_the_first() {
    let b = bus(true).await;
    b.ask(1, "make deploy").await;
    b.wait(301);
    b.ask(2, "make deploy").await;
    b.wait(301);
    assert_eq!(b.ids().await, ["ask-2"]);
}

#[tokio::test]
async fn commands_alike_only_because_they_are_covered_are_not_mixed_up() {
    let b = bus(true).await;
    b.ask(1, "TOKEN=hunter2 make a").await;
    b.ask(2, "TOKEN=hunter3 make a").await;
    b.wait(301);
    b.act("ask-1", "retry").await;
    b.ask(3, "TOKEN=hunter2 make a").await;
    for c in b.unanswered().await {
        assert_eq!(c["again"], Value::Null, "two look like it");
    }
    b.decide("ask-3", true).await;
    assert_eq!(b.ids().await.len(), 2);

    // Alone, and asked for by the operator, it is that one.
    b.act("ask-2", "dismiss").await;
    b.ask(4, "TOKEN=hunter2 make a").await;
    assert_eq!(b.unanswered().await[0]["again"], "ask-4");
}

#[tokio::test]
async fn an_offline_agent_is_not_asked_and_the_entry_stays() {
    let b = bus(true).await;
    b.ask(1, "make deploy").await;
    b.wait(301);
    let away = Box::new(panel_card("team", "m-ann", false));
    b.api
        .live
        .apply(crate::app::live::CardChange::Updated(away));
    assert_eq!(b.act("ask-1", "retry").await, StatusCode::CONFLICT);
    assert!(b.told().is_empty());
    let list = b.unanswered().await;
    assert_eq!((list.len(), &list[0]["retried_at"]), (1, &Value::Null));
}

#[tokio::test]
async fn the_bridge_says_what_the_client_did() {
    let b = bus(true).await;
    b.ask(1, "make a").await;
    b.ask(2, "make b").await;
    b.wait(301);
    for (id, did) in [("ask-1", "not_run"), ("ask-2", "left_to_client")] {
        let mut more = b.left();
        more["left"] = Value::Null;
        more["request"] = json!(id);
        more["unanswered"] = json!(did);
        let r = b.agent("POST", "/api/v1/confirmations", more).await;
        assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    }
    let list = b.unanswered().await;
    assert_eq!(list.len(), 1, "the other asks in its terminal");
    assert_eq!(
        (&list[0]["id"], &list[0]["not_run"]),
        (&json!("ask-1"), &json!(true))
    );
}

#[tokio::test]
async fn a_repeated_request_does_not_open_again_what_was_answered() {
    let b = bus(true).await;
    b.ask(1, "make deploy").await;
    b.decide("ask-1", true).await;
    b.ask(1, "make deploy").await;
    b.wait(301);
    assert!(b.ids().await.is_empty());
}

#[tokio::test]
async fn the_reason_of_a_no_to_a_prompt_goes_in_a_message() {
    let b = bus(true).await;
    let id = b.ask(1, "ls").await;
    let more = json!({
        "request": id, "at": b.api.world.clock.now(), "tool": "run_command",
        "client": "antigravity", "cwd": "", "why": "unknown", "call": "t1", "prompt": true,
    });
    let r = b.agent("POST", "/api/v1/confirmations", more).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    // agy only hears No, so the reason goes in a message.
    let uri = format!("/api/v1/admin/approvals/{id}");
    let no = json!({"approved": false, "reason": "use the mirror"});
    assert_eq!(
        post(&b.api, &b.s, &uri, no).await.status,
        StatusCode::NO_CONTENT
    );
    let told = b.told();
    assert_eq!(told.len(), 1);
    assert!(told[0].contains("Reason: use the mirror") && told[0].contains("\nls\n"));
    // The same when the No is quicker than the bridge, and only once.
    let id = b.ask(3, "pwd").await;
    let uri = format!("/api/v1/admin/approvals/{id}");
    let no = json!({"approved": false, "reason": "use the other"});
    post(&b.api, &b.s, &uri, no).await;
    assert_eq!(b.told().len(), 1, "not known to be a prompt yet");
    let more = json!({
        "request": id, "at": b.api.world.clock.now(), "tool": "run_command",
        "client": "antigravity", "cwd": "", "why": "unknown", "call": "t3", "prompt": true,
    });
    for _ in 0..2 {
        b.agent("POST", "/api/v1/confirmations", more.clone()).await;
    }
    let told = b.told();
    assert_eq!(told.len(), 2);
    assert!(told[1].contains("Reason: use the other") && told[1].contains("\npwd\n"));
    // Any other client gets it with the answer.
    let id = b.ask(2, "ls").await;
    let uri = format!("/api/v1/admin/approvals/{id}");
    let no = json!({"approved": false, "reason": "no"});
    post(&b.api, &b.s, &uri, no).await;
    assert_eq!(b.told().len(), 2);
}
