//! Sessions an agent asks to open, with the operator's approval.

use koine_protocol::launch::{LaunchCommand, LaunchedSession, LauncherInfo};
use koine_protocol::{AgentCard, AgentKind, Envelope, MessageId, SigningKey};

use super::*;

const PEER: &str = "203.0.113.1";

struct World {
    api: Api,
    s: Session,
    bearer: String,
    launcher: SigningKey,
}

impl World {
    /// Agent `tools:host-codex`, and a launcher on the machine `lenovo-7`,
    /// which the panel calls Lenovo.
    async fn new() -> Self {
        let api = api();
        let s = login(&api).await;
        let ns = json!({"name": "tools"});
        post(&api, &s, "/api/v1/admin/namespaces", ns).await;
        let (_, _, machine) = enroll_machine(&api, &s, "tools", "host").await;
        let enrolled = provision(&api, &machine, "host-codex", 11).await;
        let bearer = format!("Bearer {}", enrolled.body["token"].as_str().unwrap());
        let launcher = SigningKey::from_bytes(&[7; 32]);
        let w = Self {
            api,
            s,
            bearer,
            launcher,
        };
        w.apply(online("tools", "host-codex"));
        w.launcher_with(Vec::new());
        let label = json!({"label": "Lenovo"});
        let r = put(&w.api, &w.s, "/api/v1/admin/host-labels/lenovo-7", label).await;
        assert!(r.status.is_success(), "{}", r.body);
        tokio::spawn(w.api.operator.clone().tell_opens());
        tokio::spawn(w.api.operator.clone().deliver_first_messages());
        tokio::task::yield_now().await;
        w
    }

    fn apply(&self, card: AgentCard) {
        let change = crate::app::live::CardChange::Updated(Box::new(card));
        self.api.live.apply(change);
    }

    fn launcher_with(&self, sessions: Vec<LaunchedSession>) {
        let mut card = online("tools", "l-lenovo");
        card.kind = AgentKind::Other("launcher".into());
        card.host = "lenovo-7".into();
        card.public_key = Some(self.launcher.public_key());
        card.launcher = Some(LauncherInfo {
            clients: vec!["claude".into(), "codex".into()],
            projects: vec!["/srv/u/prueba".into(), "/srv/u/web".into()],
            sessions,
            ..Default::default()
        });
        self.apply(card);
    }

    async fn ask(&self, machine: &str, client: &str, folder: &str) -> Resp {
        let body = json!({"machine": machine, "client": client, "folder": folder, "first_message": "Haz la prueba"});
        let headers = [("authorization", self.bearer.as_str())];
        call(
            &self.api.public,
            "POST",
            "/api/v1/sessions",
            PEER,
            &headers,
            body,
        )
        .await
    }

    async fn pending(&self) -> Vec<Value> {
        let r = get(&self.api, &self.s, "/api/v1/admin/approvals").await;
        r.body.as_array().unwrap().clone()
    }

    async fn decide(&self, body: Value) -> StatusCode {
        let id = self.pending().await[0]["id"].as_str().unwrap().to_owned();
        let uri = format!("/api/v1/admin/approvals/{id}");
        post(&self.api, &self.s, &uri, body).await.status
    }

    /// What the operator sent since the last time.
    async fn sent(&self) -> Vec<Envelope> {
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        let mut all = self.api.operator_bus.delivered.lock().unwrap();
        all.drain(..).map(|(_, e)| e).collect()
    }
}

#[tokio::test]
async fn an_agent_asks_the_operator_approves_and_the_session_opens() {
    let w = World::new().await;
    let r = w.ask("lenovo", "Claude Code", "prueba").await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.body);
    assert!(w.sent().await.is_empty(), "nothing opens before the yes");
    let pending = w.pending().await;
    assert_eq!(pending[0]["tool"], "koine_open_session");
    assert_eq!(pending[0]["agent"], "tools:host-codex");
    let said = "Open claude on lenovo-7\nin /srv/u/prueba\nand tell it:\nHaz la prueba";
    assert_eq!(pending[0]["summary"], said);
    let again = w.ask("Lenovo", "claude", "/srv/u/prueba").await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST, "asked already");

    assert_eq!(
        w.decide(json!({"approved": true})).await,
        StatusCode::NO_CONTENT
    );
    let sent = w.sent().await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    let start = LaunchCommand::Start {
        client: "claude".into(),
        project: "/srv/u/prueba".into(),
    };
    assert_eq!(sent[0].launch, Some(start));

    // Its agent connects: it gets its message, and who asked hears of it.
    let mut new = online("tools", "lenovo-claude-prueba");
    new.kind = AgentKind::Claude;
    new.host = "lenovo-7".into();
    new.cwd = "/srv/u/prueba".into();
    new.since = w.api.world.clock.now();
    w.apply(new.clone());
    let sent = w.sent().await;
    let to = |id: &str| {
        let one = sent.iter().find(|e| e.to.as_ref().unwrap().as_str() == id);
        one.unwrap_or_else(|| panic!("nothing to {id}: {sent:?}"))
            .text
            .clone()
    };
    assert_eq!(to("lenovo-claude-prueba"), "Haz la prueba");
    let told = to("host-codex");
    assert!(
        told.contains("its agent is connected: ") && told.contains("lenovo-claude-prueba"),
        "{told}"
    );
    new.description = "changed".into();
    w.apply(new);
    assert!(w.sent().await.is_empty(), "told once");
}

#[tokio::test]
async fn a_no_and_a_refusal_reach_who_asked() {
    let w = World::new().await;
    assert_eq!(
        w.ask("lenovo", "codex", "web").await.status,
        StatusCode::ACCEPTED
    );
    let no = json!({"approved": false, "reason": "hoy no"});
    assert_eq!(w.decide(no).await, StatusCode::NO_CONTENT);
    let sent = w.sent().await;
    assert_eq!(sent.len(), 1, "no launch: {sent:?}");
    assert!(
        sent[0].text.ends_with("The user said no: hoy no."),
        "{}",
        sent[0].text
    );

    w.ask("lenovo", "codex", "web").await;
    w.decide(json!({"approved": true})).await;
    let order = w.sent().await.remove(0);
    let mut answer = Envelope {
        id: MessageId::parse("r1").unwrap(),
        from: order.to.clone().unwrap(),
        to: Some(order.from.clone()),
        in_reply_to: Some(order.id.clone()),
        text: "Not done: tmux is\u{202e} missing\n".into(),
        launch: None,
        signature: None,
        ..order
    };
    w.launcher.sign(&mut answer);
    let bytes = serde_json::to_vec(&answer).unwrap();
    w.api
        .operator
        .receive("koine/v1/tools/agents/operator/inbox", &bytes);
    let sent = w.sent().await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(
        sent[0].text.ends_with("it did not open: tmux is missing"),
        "{}",
        sent[0].text
    );
}

#[tokio::test]
async fn only_what_the_machine_offers_can_be_asked() {
    let w = World::new().await;
    for (machine, client, folder, why) in [
        ("toaster", "claude", "prueba", "these can: Lenovo"),
        ("lenovo", "vim", "prueba", "it has: claude, codex"),
        ("lenovo", "claude", "/srv/u", "does not offer the folder"),
        (
            "lenovo",
            "claude",
            "/srv/u/prueba/../..",
            "does not offer the folder",
        ),
    ] {
        let r = w.ask(machine, client, folder).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
        let said = r.body["error"].as_str().unwrap().to_owned();
        assert!(said.contains(why), "{said}");
    }
    w.launcher_with(vec![LaunchedSession {
        name: "koine-claude-prueba-1".into(),
        client: "claude".into(),
        project: "/srv/u/prueba".into(),
        started_at: chrono::DateTime::UNIX_EPOCH,
    }]);
    let r = w.ask("lenovo", "claude", "prueba").await;
    assert!(
        r.body["error"].as_str().unwrap().contains("already open"),
        "{}",
        r.body
    );
    assert!(w.pending().await.is_empty());
    let none = [("authorization", "Bearer nope")];
    let r = call(
        &w.api.public,
        "POST",
        "/api/v1/sessions",
        PEER,
        &none,
        json!({"machine": "lenovo", "client": "claude", "folder": "prueba"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_first_message_with_what_is_not_seen_is_refused() {
    let w = World::new().await;
    let ask = async |text: &str| {
        let body = json!({"machine": "lenovo", "client": "claude", "folder": "prueba", "first_message": text});
        let headers = [("authorization", w.bearer.as_str())];
        let r = call(
            &w.api.public,
            "POST",
            "/api/v1/sessions",
            PEER,
            &headers,
            body,
        )
        .await;
        r.status
    };
    for hidden in [
        '\u{e0041}',
        '\u{202e}',
        '\u{200b}',
        '\u{e0101}',
        '\u{fe01}',
        '\u{3164}',
        '\r',
        '\u{1b}',
    ] {
        let text = format!("Haz{hidden} la prueba");
        assert_eq!(ask(&text).await, StatusCode::BAD_REQUEST, "{hidden:?}");
    }
    assert!(w.pending().await.is_empty());
    let fine = "Haz la prueba:\n\t- así, ¿vale? \u{2764}\u{fe0f}";
    assert_eq!(ask(fine).await, StatusCode::ACCEPTED);
}
