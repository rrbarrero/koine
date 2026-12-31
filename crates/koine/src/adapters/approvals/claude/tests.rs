use std::collections::BTreeMap;
use std::sync::Mutex;

use axum::extract::{Path as Id, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use koine_protocol::approval::{
    ApprovalDecision, ApprovalManagement, ApprovalMessage, ApprovalRequest, SignedApproval,
};

use super::*;

fn asked(tool: &str, input: Value) -> HookInput {
    serde_json::from_value(json!({
        "hook_event_name": "PermissionRequest", "session_id": "s", "transcript_path": "",
        "cwd": "/work", "permission_mode": "default", "tool_name": tool, "tool_input": input,
        "permission_suggestions": [],
    }))
    .unwrap()
}

fn tea() -> Value {
    json!({"questions": [{"question": "Tea or coffee?", "header": "Drink", "multiSelect": false,
        "options": [{"label": "Tea", "description": "hot"}, {"label": "Coffee", "description": ""}]}]})
}

#[test]
fn all_there_is_to_read_goes_whole_and_with_its_secrets_covered() {
    let of = |tool: &str, input| asked(tool, input).request(10);
    let bash = of(
        "Bash",
        json!({"command": "git push origin main", "description": "Push"}),
    );
    let bash = bash.unwrap();
    assert_eq!(bash.summary, "git push origin main");
    assert!(bash.claude.unwrap().detail.is_none());

    let long = format!("echo start\n{}\necho end", "echo middle\n".repeat(900));
    let long = of("Bash", json!({"command": long})).unwrap();
    let whole = long.claude.unwrap().detail.unwrap();
    assert!(long.summary.len() <= MAX_SUMMARY && whole.ends_with("echo end"));

    let plan = "\n# Move the files\n\n1. Copy\n   - keep the dates\n2. export API_TOKEN=hunter2";
    let plan = of(PLAN_TOOL, json!({"plan": plan, "planFilePath": "/p"})).unwrap();
    let whole = plan.claude.unwrap().detail.unwrap();
    assert_eq!(plan.summary, "Move the files");
    assert!(
        whole.contains("\n   - keep the dates\n") && !whole.contains("hunter2"),
        "{whole}"
    );

    let edit = of(
        "Edit",
        json!({"file_path": "/work/a", "old_string": "x", "new_string": "y"}),
    );
    assert_eq!(edit.unwrap().summary, "/work/a");

    let asks = of(QUESTION_TOOL, tea()).unwrap().claude.unwrap().questions;
    assert_eq!(asks[0].options[1].label, "Coffee");

    // What cannot be shown whole, or answered as it is, stays in the terminal.
    assert!(of(PLAN_TOOL, json!({"plan": "x".repeat(MAX_DETAIL + 1)})).is_err());
    assert!(of(PLAN_TOOL, json!({"plan": " "})).is_err());
    let mut secret = tea();
    secret["questions"][0]["options"][0]["label"] = json!("password=hunter2");
    assert!(of(QUESTION_TOOL, secret).is_err());
}

#[test]
fn answers_are_as_claude_code_takes_them() {
    let decision = |v: Option<Value>| v.unwrap()["hookSpecificOutput"]["decision"].clone();
    let plan = asked(PLAN_TOOL, json!({"plan": "p", "planFilePath": "/p"}));
    let yes = decision(plan.response(HookDecision::AutoApprove));
    assert_eq!(
        yes,
        json!({"behavior": "allow", "updatedInput": {"plan": "p", "planFilePath": "/p"}})
    );
    let no = HookDecision::Deny {
        reason: "Not yet".into(),
    };
    assert_eq!(
        decision(plan.response(no)),
        json!({"behavior": "deny", "message": "Not yet"})
    );
    assert_eq!(plan.response(HookDecision::Ask), None);

    let question = asked(QUESTION_TOOL, tea());
    let answers = BTreeMap::from([("Tea or coffee?".to_owned(), "Tea".to_owned())]);
    let said = decision(question.response(HookDecision::Answered { answers }));
    assert_eq!(
        said["updatedInput"]["answers"],
        json!({"Tea or coffee?": "Tea"})
    );
    assert_eq!(said["updatedInput"]["questions"], tea()["questions"]);
    // A Yes without answers says nothing.
    assert_eq!(question.response(HookDecision::AutoApprove), None);
}

/// Whether it is a yes, and the answers to its questions.
type Answer = (bool, BTreeMap<String, String>);

/// A koined with the operator's answer in `decision`, if any.
#[derive(Clone)]
struct Koined {
    managed: bool,
    decision: Arc<Mutex<Option<Answer>>>,
    requests: Arc<Mutex<Vec<ApprovalRequest>>>,
    withdrawn: Arc<Mutex<Vec<String>>>,
    recorded: Arc<Mutex<usize>>,
}

async fn begin(State(k): State<Koined>, Json(s): Json<SignedApproval>) -> StatusCode {
    if let ApprovalMessage::Request(r) = s.message {
        k.requests.lock().unwrap().push(r);
    }
    StatusCode::ACCEPTED
}

async fn status(State(k): State<Koined>, Id(id): Id<String>) -> axum::response::Response {
    let Some((approved, answers)) = k.decision.lock().unwrap().clone() else {
        return StatusCode::NO_CONTENT.into_response();
    };
    let agent = k.requests.lock().unwrap()[0].agent.clone();
    let decision = ApprovalDecision {
        id: koine_protocol::MessageId::parse(id).unwrap(),
        agent,
        approved,
        reason: None,
        answers,
    };
    let key = SigningKey::from_bytes(&[9; 32]);
    Json(SignedApproval::new(
        ApprovalMessage::Decision(decision),
        &key,
    ))
    .into_response()
}

async fn withdraw(State(k): State<Koined>, Id(id): Id<String>) -> StatusCode {
    k.withdrawn.lock().unwrap().push(id);
    StatusCode::NO_CONTENT
}

struct World {
    koined: Koined,
    dir: tempfile::TempDir,
    _bridge: ApprovalServer,
}

async fn world(managed: bool, knows_prompts: bool) -> World {
    let mut card = crate::testing::card("operator");
    card.public_key = Some(SigningKey::from_bytes(&[9; 32]).public_key());
    card.prompts = knows_prompts;
    let koined = Koined {
        managed,
        decision: Arc::default(),
        requests: Arc::default(),
        withdrawn: Arc::default(),
        recorded: Arc::default(),
    };
    let router = Router::new()
        .route(
            "/api/v1/approvals/management",
            get(|State(k): State<Koined>| async move {
                Json(ApprovalManagement {
                    managed: k.managed,
                    ..ApprovalManagement::default()
                })
            }),
        )
        .route("/api/v1/approvals", post(begin))
        .route("/api/v1/approvals/{id}", get(status).delete(withdraw))
        .route(
            "/api/v1/confirmations",
            post(|State(k): State<Koined>| async move { *k.recorded.lock().unwrap() += 1 }),
        )
        .with_state(koined.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = ApprovalClient::new(
        crate::testing::http(),
        &api,
        Secret::new("test-token".into()),
        SigningKey::from_bytes(&[3; 32]),
        Arc::new(crate::testing::FakeBus::new("me", vec![card])),
    )
    .unwrap()
    .with_telemetry(crate::app::telemetry::Telemetry::disabled(), "claude");
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), Permissions::from_mode(0o700)).unwrap();
    std::fs::create_dir(dir.path().join("sessions")).unwrap();
    let bridge = ApprovalBridge::serve(client, ApprovalSocket::bind(dir.path()).unwrap()).unwrap();
    World {
        koined,
        dir,
        _bridge: bridge,
    }
}

impl World {
    fn session(&self, status: &str) {
        let file = self.dir.path().join("sessions/7.json");
        std::fs::write(file, json!({"status": status}).to_string()).unwrap();
    }

    async fn hook(&self, input: &HookInput) -> (Option<Value>, String) {
        answer(input, self.dir.path(), self.dir.path(), 7).await
    }
}

async fn until(what: impl Fn() -> bool) {
    timeout(Duration::from_secs(10), async {
        while !what() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("it happens in time");
}

#[tokio::test]
async fn the_operator_answers_a_prompt_and_a_question() {
    let w = world(true, true).await;
    w.session("waiting");
    *w.koined.decision.lock().unwrap() = Some((true, BTreeMap::new()));
    let (answer, why) = w.hook(&asked("Bash", json!({"command": "make"}))).await;
    assert!(answer.is_some(), "{why}");
    assert_eq!(
        answer.unwrap()["hookSpecificOutput"]["decision"]["behavior"],
        "allow"
    );
    {
        let sent = w.koined.requests.lock().unwrap();
        let (at, ring) = (sent[0].asked_at.unwrap(), sent[0].ring_at.unwrap());
        assert_eq!((ring - at).num_seconds(), 30, "whoever is there goes first");
        assert!((sent[0].expires_at - at).num_hours() >= 3);
    }
    until(|| *w.koined.recorded.lock().unwrap() == 1).await;

    let answers = BTreeMap::from([("Tea or coffee?".to_owned(), "Tea".to_owned())]);
    *w.koined.decision.lock().unwrap() = Some((true, answers));
    let (answer, _) = w.hook(&asked(QUESTION_TOOL, tea())).await;
    let input = &answer.unwrap()["hookSpecificOutput"]["decision"]["updatedInput"];
    assert_eq!(input["answers"]["Tea or coffee?"], "Tea");
    assert_eq!(
        *w.koined.recorded.lock().unwrap(),
        1,
        "a question is not in the record"
    );
}

#[tokio::test]
async fn an_answer_in_the_terminal_withdraws_the_request() {
    let w = world(true, true).await;
    // The session says that it no longer waits.
    w.session("waiting");
    let input = asked("Bash", json!({"command": "make"}));
    let answered = async {
        until(|| w.koined.requests.lock().unwrap().len() == 1).await;
        tokio::time::sleep(LOOK_EVERY * 2).await;
        assert!(w.koined.withdrawn.lock().unwrap().is_empty());
        w.session("busy");
    };
    let ((answer, why), ()) = tokio::join!(w.hook(&input), answered);
    assert_eq!((answer, why.as_str()), (None, "answered in the terminal"));
    until(|| w.koined.withdrawn.lock().unwrap().len() == 1).await;

    // Or the transcript says that this call started, not another line.
    w.session("waiting");
    let transcript = w.dir.path().join("t.jsonl");
    std::fs::write(&transcript, "{}\n").unwrap();
    let mut input = asked("Bash", json!({"command": "make"}));
    input.transcript_path = transcript.clone();
    let line = |command: &str| json!({"type": "call-started", "name": "Bash", "input": {"command": command}});
    let answered = async {
        until(|| w.koined.requests.lock().unwrap().len() == 2).await;
        let mut file = OpenOptions::new().append(true).open(&transcript).unwrap();
        writeln!(file, "{}\n{}", json!({"type": "ai-title"}), line("ls")).unwrap();
        tokio::time::sleep(LOOK_EVERY * 3).await;
        assert_eq!(w.koined.withdrawn.lock().unwrap().len(), 1);
        writeln!(file, "{}", line("make")).unwrap();
    };
    let ((answer, _), ()) = tokio::join!(w.hook(&input), answered);
    assert_eq!(answer, None);
    until(|| w.koined.withdrawn.lock().unwrap().len() == 2).await;
}

#[tokio::test]
async fn a_hook_that_is_killed_withdraws_the_request() {
    let w = world(true, true).await;
    let input = asked("Bash", json!({"command": "make"}));
    {
        let hook = w.hook(&input);
        tokio::pin!(hook);
        tokio::select! {
            _ = &mut hook => panic!("nobody answered"),
            () = until(|| w.koined.requests.lock().unwrap().len() == 1) => {}
        }
        // Dropped here, as when a No in the terminal ends its process.
    }
    until(|| w.koined.withdrawn.lock().unwrap().len() == 1).await;
}

#[tokio::test]
async fn a_subagent_rings_at_once_and_waits_less() {
    let w = world(true, true).await;
    w.session("waiting");
    let mut input = asked("Bash", json!({"command": "make"}));
    input.agent_id = Some("a1".into());
    *w.koined.decision.lock().unwrap() = Some((false, BTreeMap::new()));
    let (answer, _) = w.hook(&input).await;
    assert_eq!(
        answer.unwrap()["hookSpecificOutput"]["decision"]["behavior"],
        "deny"
    );
    let sent = w.koined.requests.lock().unwrap();
    assert_eq!(sent[0].ring_at, sent[0].asked_at);
    assert!((sent[0].expires_at - sent[0].asked_at.unwrap()).num_minutes() < 10);
}

#[tokio::test]
async fn nothing_is_said_when_off_nor_to_an_older_koined_nor_without_a_bridge() {
    for (managed, knows) in [(false, true), (true, false)] {
        let w = world(managed, knows).await;
        w.session("waiting");
        let begun = std::time::Instant::now();
        let (answer, _) = w.hook(&asked("Bash", json!({"command": "make"}))).await;
        assert_eq!(answer, None);
        assert!(begun.elapsed() < Duration::from_secs(1));
        assert!(w.koined.requests.lock().unwrap().is_empty());
        assert_eq!(*w.koined.recorded.lock().unwrap(), 0, "nor recorded");
    }
    let empty = tempfile::tempdir().unwrap();
    let input = asked("Bash", json!({"command": "make"}));
    let (answer, why) = answer(&input, empty.path(), empty.path(), 7).await;
    assert!(answer.is_none() && why.starts_with("no bridge"), "{why}");
}

/// Serves a real session, by hand: KOINE_TRY is a state directory where `pid`
/// says the Claude Code process, and `decision` the operator's answer. What
/// koined would hear goes to `log.jsonl`.
#[tokio::test]
#[ignore = "by hand, with Claude Code"]
async fn serve_a_real_session() {
    let state = PathBuf::from(std::env::var_os("KOINE_TRY").expect("KOINE_TRY"));
    let read = |name: &str| std::fs::read_to_string(state.join(name)).ok();
    let log = |what: &str| {
        let line = json!({"t": Utc::now().timestamp_millis() as f64 / 1000.0, "kind": "in", "hook_event_name": what});
        let file = OpenOptions::new()
            .append(true)
            .create(true)
            .open(state.join("log.jsonl"));
        writeln!(file.unwrap(), "{line}").unwrap();
    };
    let w = world(read("off").is_none(), true).await;
    let client = loop {
        if let Some(pid) = read("pid").and_then(|p| p.trim().parse::<u32>().ok()) {
            break pid;
        }
        tokio::time::sleep(LOOK_EVERY).await;
    };
    create_dir(&state.join("approvals")).unwrap();
    let dir = socket_dir(&state, client);
    create_dir(&dir).unwrap();
    std::fs::rename(w.dir.path().join(SOCKET), dir.join(SOCKET)).unwrap();
    let (mut asked, mut gone) = (0, 0);
    while read("stop").is_none() {
        if let Some(d) = read("decision") {
            *w.koined.decision.lock().unwrap() = Some(serde_json::from_str(&d).unwrap());
        }
        let requests = w.koined.requests.lock().unwrap().clone();
        for r in &requests[asked..] {
            log(&format!(
                "koined: asked {}",
                serde_json::to_string(r).unwrap()
            ));
        }
        asked = requests.len();
        let now = w.koined.withdrawn.lock().unwrap().len();
        if now > gone {
            log("koined: withdrawn");
        }
        gone = now;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
