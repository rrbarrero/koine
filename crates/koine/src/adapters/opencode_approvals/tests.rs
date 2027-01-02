use std::sync::Mutex as StdMutex;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use koine_protocol::approval::{
    ApprovalDecision, ApprovalManagement, ApprovalMessage, ApprovalRequest, SignedApproval,
};
use koine_protocol::{OPERATOR_ID, SigningKey};
use tokio::sync::mpsc;

use super::*;
use crate::adapters::secrets::Secret;
use crate::testing::{FakeBus, card};

// ---------- pure parts ----------

#[test]
fn decodes_events_split_anywhere() {
    let stream =
        "event: message\r\ndata: {\"a\":\"é\"}\r\n\r\n: keep-alive\n\ndata: one\ndata: two\n\n";
    let bytes = stream.as_bytes();
    // Every split point, including inside the two-byte "é".
    for cut in 0..bytes.len() {
        let mut decoder = SseDecoder::default();
        let mut events = decoder.feed(&bytes[..cut]);
        events.extend(decoder.feed(&bytes[cut..]));
        assert_eq!(
            events,
            [
                SseEvent {
                    event: Some("message".into()),
                    data: "{\"a\":\"é\"}".into()
                },
                SseEvent {
                    event: None,
                    data: "one\ntwo".into()
                },
            ],
            "cut at {cut}"
        );
    }
}

/// `permission.asked` as OpenCode 2.4.1 sent it for a model's shell call.
fn measured_asked(id: &str, session: &str, command: &str) -> Value {
    json!({
        "id": "evt_24c70b5390025a3t6T7otYYrpf",
        "created": 1_796_578_784_569_u64,
        "type": "permission.asked",
        "location": {"directory": "/w"},
        "data": {
            "id": id,
            "sessionID": session,
            "action": "shell",
            "resources": [command],
            "save": ["echo *"],
            "source": {"type": "tool", "messageID": "msg_x", "id": "call_1"}
        }
    })
}

#[test]
fn parses_the_measured_permission_events() {
    let asked = parse_event(&measured_asked("per_1", "ses_a", "git push").to_string());
    assert_eq!(
        asked,
        Some(Permission::Asked(Asked {
            id: "per_1".into(),
            session: "ses_a".into(),
            action: "shell".into(),
            resources: vec!["git push".into()],
            directory: Some("/w".into()),
            call: Some(("msg_x".into(), "call_1".into())),
        }))
    );
    let replied = json!({
        "type": "permission.replied",
        "location": {"directory": "/w"},
        "data": {"sessionID": "ses_a", "requestID": "per_1", "reply": "once"}
    });
    assert_eq!(
        parse_event(&replied.to_string()),
        Some(Permission::Replied {
            request: "per_1".into()
        })
    );
    let mut foreign = measured_asked("evil", "ses_a", "x");
    assert_eq!(parse_event(&foreign.to_string()), None, "not a request id");
    foreign["data"]["id"] = json!("per_1");
    foreign["data"]["resources"] = json!([1]);
    assert_eq!(
        parse_event(&foreign.to_string()),
        None,
        "resources are text"
    );
    for other in [
        json!({"id": "evt", "type": "server.connected", "data": {}}).to_string(),
        "not json".to_owned(),
    ] {
        assert_eq!(parse_event(&other), None);
    }
}

#[test]
fn summaries_are_cut_on_a_character_boundary() {
    let asked = |resources: Vec<String>| Asked {
        id: "per_1".into(),
        session: "ses_a".into(),
        action: "bash".into(),
        resources,
        directory: None,
        call: None,
    };
    assert_eq!(
        asked(vec!["a".into(), "b".into()]).summary(),
        ("a\nb".into(), false)
    );
    let (text, cut) = asked(vec!["é".repeat(MAX_SUMMARY)]).summary();
    assert!(cut && text.len() <= MAX_SUMMARY && text.chars().all(|c| c == 'é'));
}

#[test]
fn only_the_bridge_session_owns_a_request() {
    // Bound: only that root, and only in the bridge's directory.
    assert!(owns(Some("/w"), "/w", "ses_a", Some("ses_a"), None));
    assert!(!owns(
        Some("/w"),
        "/w",
        "ses_b",
        Some("ses_a"),
        Some("ses_b")
    ));
    assert!(!owns(Some("/other"), "/w", "ses_a", Some("ses_a"), None));
    assert!(!owns(None, "/w", "ses_a", Some("ses_a"), None));
    // Unbound: the session the bridge would deliver to, or nobody.
    assert!(owns(Some("/w"), "/w", "ses_a", None, Some("ses_a")));
    assert!(!owns(Some("/w"), "/w", "ses_a", None, Some("ses_b")));
    assert!(!owns(Some("/w"), "/w", "ses_a", None, None));
}

#[test]
fn approvals_answer_once_and_denials_reject_with_the_reason() {
    let approved = Decision {
        approved: true,
        reason: Some("ignored".into()),
        answers: Default::default(),
    };
    assert_eq!(reply_body(&approved), json!({"decision": "once"}));
    let denied = Decision {
        approved: false,
        reason: Some("not on main".into()),
        answers: Default::default(),
    };
    assert_eq!(
        reply_body(&denied),
        json!({"decision": "reject", "message": "not on main"})
    );
    let silent = Decision {
        approved: false,
        reason: None,
        answers: Default::default(),
    };
    assert_eq!(reply_body(&silent)["decision"], "reject");
}

struct Tree(HashMap<&'static str, Option<&'static str>>, StdMutex<usize>);

#[async_trait]
impl Sessions for Tree {
    async fn parent(&self, session: &str) -> anyhow::Result<Option<String>> {
        *self.1.lock().unwrap() += 1;
        match self.0.get(session) {
            Some(parent) => Ok(parent.map(str::to_owned)),
            None => bail!("unknown session {session}"),
        }
    }
    async fn sole_root(&self) -> anyhow::Result<Option<String>> {
        Ok(None)
    }
}

#[tokio::test]
async fn child_sessions_resolve_to_their_root_once() {
    let tree = Tree(
        HashMap::from([
            ("ses_root", None),
            ("ses_child", Some("ses_root")),
            ("ses_grandchild", Some("ses_child")),
            ("ses_loop_a", Some("ses_loop_b")),
            ("ses_loop_b", Some("ses_loop_a")),
        ]),
        StdMutex::new(0),
    );
    let roots = Roots::default();
    assert_eq!(roots.of(&tree, "ses_grandchild").await.unwrap(), "ses_root");
    let lookups = *tree.1.lock().unwrap();
    assert_eq!(roots.of(&tree, "ses_grandchild").await.unwrap(), "ses_root");
    assert_eq!(*tree.1.lock().unwrap(), lookups, "cached");
    assert!(roots.of(&tree, "ses_loop_a").await.is_err());
    assert!(roots.of(&tree, "ses_unknown").await.is_err());
}

// ---------- the watcher against fake OpenCode and koined services ----------

#[derive(Default)]
struct FakeOpencode {
    operations: Vec<&'static str>,
    events: StdMutex<Option<mpsc::UnboundedSender<String>>>,
    pending: StdMutex<Vec<Value>>,
    replies: StdMutex<Vec<(String, String, Value)>>,
    /// The tool calls of `msg_x`.
    calls: StdMutex<Vec<Value>>,
}

impl FakeOpencode {
    fn send(&self, event: &Value) {
        if event["type"] == "permission.asked" {
            self.pending.lock().unwrap().push(event["data"].clone());
        }
        let sender = self.events.lock().unwrap();
        sender
            .as_ref()
            .expect("stream open")
            .send(format!("data: {event}\n\n"))
            .unwrap();
    }
    fn replies(&self) -> Vec<(String, String, Value)> {
        self.replies.lock().unwrap().clone()
    }
}

fn parents(session: &str) -> Option<&'static str> {
    match session {
        "ses_a" | "ses_b" => None,
        "ses_a_child" => Some("ses_a"),
        _ => Some("missing"),
    }
}

/// OpenAPI paths offering `operations`.
fn openapi(operations: &[&str]) -> Value {
    let paths: serde_json::Map<String, Value> = operations
        .iter()
        .map(|op| (format!("/{op}"), json!({"get": {"operationId": op}})))
        .collect();
    json!({ "paths": paths })
}

fn opencode_router(fake: Arc<FakeOpencode>) -> Router {
    Router::new()
        .route(
            "/openapi.json",
            get(|State(fake): State<Arc<FakeOpencode>>| async move {
                Json(openapi(&fake.operations))
            }),
        )
        .route(
            "/api/event",
            get(|State(fake): State<Arc<FakeOpencode>>| async move {
                let (tx, rx) = mpsc::unbounded_channel::<String>();
                tx.send(": connected\n\n".into()).unwrap();
                *fake.events.lock().unwrap() = Some(tx);
                let stream = futures_util::stream::unfold(rx, |mut rx| async move {
                    let chunk = rx.recv().await?;
                    Some((Ok::<_, std::io::Error>(chunk), rx))
                });
                (
                    [(header::CONTENT_TYPE, "text/event-stream")],
                    Body::from_stream(stream),
                )
            }),
        )
        .route(
            "/api/permission/request",
            get(
                |State(fake): State<Arc<FakeOpencode>>,
                 Query(q): Query<HashMap<String, String>>| async move {
                    // OpenCode reads `location` as a deep object.
                    let Some(directory) = q.get("location[directory]") else {
                        return StatusCode::BAD_REQUEST.into_response();
                    };
                    Json(json!({
                        "location": {"directory": directory},
                        "data": *fake.pending.lock().unwrap(),
                    }))
                    .into_response()
                },
            ),
        )
        .route(
            "/api/session/{id}",
            get(|Path(id): Path<String>| async move {
                match parents(&id) {
                    Some("missing") => StatusCode::NOT_FOUND.into_response(),
                    parent => Json(json!({"data": {"id": id, "parentID": parent}})).into_response(),
                }
            }),
        )
        .route(
            "/api/session",
            get(|| async {
                // Two live roots and none running: no session to guess.
                Json(json!({"data": [
                    {"id": "ses_a", "location": {"directory": "/w"}, "time": {}},
                    {"id": "ses_b", "location": {"directory": "/w"}, "time": {}},
                ]}))
            }),
        )
        .route(
            "/api/session/{session}/message/{message}",
            get(
                |State(fake): State<Arc<FakeOpencode>>,
                 Path((_, message)): Path<(String, String)>| async move {
                    let calls = fake.calls.lock().unwrap().clone();
                    if calls.is_empty() {
                        return StatusCode::NOT_FOUND.into_response();
                    }
                    Json(json!({"data": {"id": message, "type": "assistant", "content": calls}}))
                        .into_response()
                },
            ),
        )
        .route(
            "/api/session/{session}/permission/{request}/reply",
            post(
                |State(fake): State<Arc<FakeOpencode>>,
                 Path((session, request)): Path<(String, String)>,
                 Json(body): Json<Value>| async move {
                    // A rejection takes the session's other requests too.
                    let all = body["decision"] == "reject";
                    fake.pending.lock().unwrap().retain(|p| {
                        p["id"] != request.as_str() && !(all && p["sessionID"] == session.as_str())
                    });
                    fake.replies.lock().unwrap().push((session, request, body));
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .with_state(fake)
}

#[derive(Default)]
struct FakeKoined {
    requests: StdMutex<Vec<ApprovalRequest>>,
    decisions: StdMutex<HashMap<String, Decision>>,
    cancelled: StdMutex<Vec<String>>,
}

const OPERATOR_SEED: [u8; 32] = [9; 32];

fn koined_router(fake: Arc<FakeKoined>) -> Router {
    Router::new()
        .route(
            "/api/v1/approvals/management",
            get(|| async {
                Json(ApprovalManagement {
                    managed: true,
                    ..ApprovalManagement::default()
                })
            }),
        )
        .route(
            "/api/v1/approvals",
            post(
                |State(fake): State<Arc<FakeKoined>>, Json(signed): Json<SignedApproval>| async move {
                    let ApprovalMessage::Request(request) = signed.message else {
                        return StatusCode::BAD_REQUEST;
                    };
                    fake.requests.lock().unwrap().push(request);
                    StatusCode::ACCEPTED
                },
            ),
        )
        .route(
            "/api/v1/approvals/{id}",
            get(
                |State(fake): State<Arc<FakeKoined>>, Path(id): Path<String>| async move {
                    let Some(decision) = fake.decisions.lock().unwrap().get(&id).cloned() else {
                        return StatusCode::NO_CONTENT.into_response();
                    };
                    let request = fake
                        .requests
                        .lock()
                        .unwrap()
                        .iter()
                        .find(|r| r.id.as_str() == id)
                        .cloned()
                        .unwrap();
                    Json(SignedApproval::new(
                        ApprovalMessage::Decision(ApprovalDecision {
                            id: request.id,
                            agent: request.agent,
                            approved: decision.approved,
                            reason: decision.reason, answers: Default::default(),
}),
                        &SigningKey::from_bytes(&OPERATOR_SEED),
                    ))
                    .into_response()
                },
            )
            .delete(
                |State(fake): State<Arc<FakeKoined>>, Path(id): Path<String>| async move {
                    fake.cancelled.lock().unwrap().push(id);
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .with_state(fake)
}

async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    url
}

struct Bound(Option<&'static str>);

#[async_trait]
impl BoundSession for Bound {
    async fn bound(&self) -> Option<String> {
        self.0.map(str::to_owned)
    }
}

struct Harness {
    opencode: Arc<FakeOpencode>,
    koined: Arc<FakeKoined>,
    _dir: tempfile::TempDir,
    _watcher: JoinHandle<()>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self._watcher.abort();
    }
}

async fn harness(bound: Option<&'static str>, pending: Vec<Value>, wait: Duration) -> Harness {
    harness_with(bound, pending, wait, REQUIRED_OPERATIONS).await
}

async fn harness_with(
    bound: Option<&'static str>,
    pending: Vec<Value>,
    wait: Duration,
    operations: &[&'static str],
) -> Harness {
    let opencode = Arc::new(FakeOpencode {
        operations: operations.to_vec(),
        pending: StdMutex::new(pending),
        ..FakeOpencode::default()
    });
    let koined = Arc::new(FakeKoined::default());
    let opencode_url = serve(opencode_router(opencode.clone())).await;
    let koined_url = serve(koined_router(koined.clone())).await;
    let dir = tempfile::tempdir().unwrap();
    let service_file = dir.path().join("service.json");
    std::fs::write(
        &service_file,
        json!({"url": opencode_url, "password": "pw"}).to_string(),
    )
    .unwrap();
    let mut operator = card(OPERATOR_ID);
    operator.public_key = Some(SigningKey::from_bytes(&OPERATOR_SEED).public_key());
    let bus = Arc::new(FakeBus::new("me", vec![operator]));
    let http = crate::testing::http();
    let client = ApprovalClient::new(
        http.clone(),
        &koined_url,
        Secret::new("token".into()),
        SigningKey::from_bytes(&[4; 32]),
        bus,
    )
    .unwrap();
    let watcher = OpencodeApprovals::new(
        Arc::new(ServiceApi::new(
            http.clone(),
            http,
            service_file,
            "/w".into(),
        )),
        Arc::new(client),
        Arc::new(Bound(bound)),
        Settings {
            wait,
            grace: Duration::from_millis(100),
            ..Settings::new("/w".into())
        },
    )
    .spawn();
    let harness = Harness {
        opencode,
        koined,
        _dir: dir,
        _watcher: watcher,
    };
    if operations == REQUIRED_OPERATIONS {
        harness
            .until(|h| h.opencode.events.lock().unwrap().is_some())
            .await;
    }
    harness
}

impl Harness {
    async fn until(&self, done: impl Fn(&Self) -> bool) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while !done(self) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("condition within 5 s");
    }

    fn submitted(&self) -> Vec<ApprovalRequest> {
        self.koined.requests.lock().unwrap().clone()
    }

    fn decide(&self, approved: bool, reason: Option<&str>) {
        let id = self.submitted().last().unwrap().id.to_string();
        self.koined.decisions.lock().unwrap().insert(
            id,
            Decision {
                approved,
                reason: reason.map(str::to_owned),
                answers: Default::default(),
            },
        );
    }
}

/// Nothing more happens for a while.
async fn quiet() {
    tokio::time::sleep(Duration::from_millis(400)).await;
}

#[tokio::test]
async fn an_approved_request_of_the_bound_session_is_answered_once() {
    let h = harness(Some("ses_a"), Vec::new(), DEFAULT_WAIT).await;
    h.opencode
        .send(&measured_asked("per_1", "ses_a", "git push"));
    h.until(|h| !h.submitted().is_empty()).await;
    let request = &h.submitted()[0];
    assert_eq!(
        (
            request.conversation.as_str(),
            request.tool.as_str(),
            request.summary.as_str(),
            request.cwd.as_str(),
            request.truncated,
        ),
        ("ses_a", "shell", "git push", "/w", false)
    );
    assert!(h.opencode.replies().is_empty(), "nothing before a decision");
    h.decide(true, None);
    h.until(|h| !h.opencode.replies().is_empty()).await;
    assert_eq!(
        h.opencode.replies(),
        [("ses_a".into(), "per_1".into(), json!({"decision": "once"}))]
    );
}

#[tokio::test]
async fn a_denial_rejects_with_the_reason_and_a_child_session_counts_as_its_root() {
    let h = harness(Some("ses_a"), Vec::new(), DEFAULT_WAIT).await;
    h.opencode
        .send(&measured_asked("per_2", "ses_a_child", "make deploy"));
    h.until(|h| !h.submitted().is_empty()).await;
    assert_eq!(h.submitted()[0].conversation, "ses_a");
    h.decide(false, Some("not today"));
    h.until(|h| !h.opencode.replies().is_empty()).await;
    // The reply goes to the session that asked.
    assert_eq!(
        h.opencode.replies(),
        [(
            "ses_a_child".into(),
            "per_2".into(),
            json!({"decision": "reject", "message": "not today"})
        )]
    );
}

#[tokio::test]
async fn requests_settled_in_opencode_never_reach_or_leave_the_panel() {
    let h = harness(Some("ses_a"), Vec::new(), DEFAULT_WAIT).await;
    let replied = |id: &str| json!({"type": "permission.replied", "data": {"sessionID": "ses_a", "requestID": id, "reply": "once"}});
    // Auto-accepted within the grace time: the panel never sees it.
    h.opencode.send(&measured_asked("per_3", "ses_a", "ls"));
    h.opencode.send(&replied("per_3"));
    quiet().await;
    assert!(h.submitted().is_empty());

    // Answered in the TUI while the panel waits: koined withdraws it.
    h.opencode
        .send(&measured_asked("per_4", "ses_a", "git push"));
    h.until(|h| !h.submitted().is_empty()).await;
    h.opencode.send(&replied("per_4"));
    let id = h.submitted()[0].id.to_string();
    h.until(|h| h.koined.cancelled.lock().unwrap().contains(&id))
        .await;
    h.decide(true, None);
    quiet().await;
    assert!(
        h.opencode.replies().is_empty(),
        "no answer after it settled"
    );
}

#[tokio::test]
async fn other_sessions_actions_and_directories_stay_with_opencode() {
    let h = harness(Some("ses_a"), Vec::new(), DEFAULT_WAIT).await;
    h.opencode
        .send(&measured_asked("per_5", "ses_b", "git push"));
    let mut edit = measured_asked("per_6", "ses_a", "/w/file");
    edit["data"]["action"] = json!("edit");
    h.opencode.send(&edit);
    let mut elsewhere = measured_asked("per_7", "ses_a", "git push");
    elsewhere["location"]["directory"] = json!("/other");
    h.opencode.send(&elsewhere);
    h.opencode
        .send(&measured_asked("per_8", "ses_ghost", "git push"));
    quiet().await;
    assert!(h.submitted().is_empty());
}

#[tokio::test]
async fn without_a_bound_session_an_ambiguous_request_stays_local() {
    // Two root sessions in the directory and none running.
    let h = harness(None, Vec::new(), DEFAULT_WAIT).await;
    h.opencode
        .send(&measured_asked("per_9", "ses_a", "git push"));
    quiet().await;
    assert!(h.submitted().is_empty());
}

#[tokio::test]
async fn requests_pending_before_the_stream_opened_are_reviewed_once() {
    let request = measured_asked("per_10", "ses_a", "git push")["data"].clone();
    let h = harness(Some("ses_a"), vec![request], DEFAULT_WAIT).await;
    h.until(|h| !h.submitted().is_empty()).await;
    // The same request on the stream is not sent twice.
    h.opencode
        .send(&measured_asked("per_10", "ses_a", "git push"));
    quiet().await;
    assert_eq!(h.submitted().len(), 1);
}

#[tokio::test]
async fn without_a_decision_in_time_it_is_rejected_saying_so() {
    let h = harness(Some("ses_a"), Vec::new(), Duration::from_millis(300)).await;
    h.opencode
        .send(&measured_asked("per_11", "ses_a", "git push"));
    h.until(|h| !h.opencode.replies().is_empty()).await;
    h.decide(true, None);
    quiet().await;
    let replies = h.opencode.replies();
    assert_eq!(replies.len(), 1, "a late approval changes nothing");
    assert_eq!(replies[0].1, "per_11");
    assert_eq!(replies[0].2["decision"], "reject");
    let message = replies[0].2["message"].as_str().unwrap();
    assert!(message.contains("NOT run") && !message.contains("rejected with it"));
}

#[tokio::test]
async fn a_late_request_waits_for_the_others_of_its_session() {
    let h = harness(Some("ses_a"), Vec::new(), Duration::from_millis(900)).await;
    h.opencode.send(&measured_asked("per_1", "ses_a", "make a"));
    tokio::time::sleep(Duration::from_millis(600)).await;
    h.opencode.send(&measured_asked("per_2", "ses_a", "make b"));
    // Another session's is not held back, nor holds back.
    h.opencode
        .send(&measured_asked("per_3", "ses_a_child", "make c"));
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(h.opencode.replies().is_empty(), "per_2 may be answered yet");
    h.until(|h| h.opencode.replies().len() == 2).await;
    quiet().await;
    let mut replies = h.opencode.replies();
    replies.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(replies.len(), 2, "one rejection for each session");
    assert_eq!(
        (replies[0].0.as_str(), replies[1].0.as_str()),
        ("ses_a", "ses_a_child")
    );
    let message = |i: usize| replies[i].2["message"].as_str().unwrap();
    assert!(message(0).contains("Another request of this session"));
    assert!(!message(1).contains("Another request"));
}

#[tokio::test]
async fn a_late_request_stays_while_the_terminal_asks_about_another() {
    let h = harness(Some("ses_a"), Vec::new(), Duration::from_millis(300)).await;
    // An action the panel does not review has no time limit.
    let mut edit = measured_asked("per_1", "ses_a", "src/main.rs");
    edit["data"]["action"] = json!("edit");
    h.opencode.send(&edit);
    h.opencode.send(&measured_asked("per_2", "ses_a", "make a"));
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert!(h.opencode.replies().is_empty());
    // Answered in the terminal.
    h.opencode
        .pending
        .lock()
        .unwrap()
        .retain(|p| p["id"] != "per_1");
    h.opencode.send(&json!({
        "type": "permission.replied", "location": {"directory": "/w"},
        "data": {"sessionID": "ses_a", "requestID": "per_1", "reply": "once"}
    }));
    h.until(|h| !h.opencode.replies().is_empty()).await;
    assert_eq!(h.opencode.replies()[0].1, "per_2");
}

#[test]
fn the_permission_api_must_be_complete() {
    assert!(supports(&openapi(REQUIRED_OPERATIONS)));
    for missing in REQUIRED_OPERATIONS {
        let rest: Vec<&str> = REQUIRED_OPERATIONS
            .iter()
            .copied()
            .filter(|op| op != missing)
            .collect();
        assert!(!supports(&openapi(&rest)), "{missing}");
    }
    assert!(!supports(&json!({})));
}

#[tokio::test]
async fn a_service_without_the_permission_api_is_left_alone() {
    let h = harness_with(
        Some("ses_a"),
        Vec::new(),
        DEFAULT_WAIT,
        &REQUIRED_OPERATIONS[1..],
    )
    .await;
    quiet().await;
    assert!(
        h.opencode.events.lock().unwrap().is_none(),
        "no stream opened"
    );
}

#[tokio::test]
async fn shell_commands_before_opencode_2_4_are_reviewed_too() {
    let h = harness(Some("ses_a"), Vec::new(), DEFAULT_WAIT).await;
    let mut bash = measured_asked("per_12", "ses_a", "git push");
    bash["data"]["action"] = json!("bash");
    h.opencode.send(&bash);
    h.until(|h| !h.submitted().is_empty()).await;
    assert_eq!(h.submitted()[0].tool, "bash");
}

/// A tool call as OpenCode 2.6.7 keeps it in its message.
fn measured_call(id: &str, input: Value) -> Value {
    json!({"type": "tool", "id": id, "name": "shell", "executed": false,
        "state": {"status": "running", "input": input, "metadata": {}}})
}

#[tokio::test]
async fn the_panel_gets_the_whole_line_and_where_it_runs() {
    let h = harness(Some("ses_a"), Vec::new(), DEFAULT_WAIT).await;
    *h.opencode.calls.lock().unwrap() = vec![
        json!({"type": "text", "text": "I will build"}),
        measured_call("call_0", json!({"command": "make clean"})),
        measured_call(
            "call_1",
            json!({"command": "cd sub && git status && make x", "workdir": "/other"}),
        ),
    ];
    // OpenCode asks only for the commands its parser finds.
    let mut asked = measured_asked("per_1", "ses_a", "git status");
    asked["data"]["resources"] = json!(["git status", "make x"]);
    h.opencode.send(&asked);
    h.until(|h| !h.submitted().is_empty()).await;
    let seen = |i: usize| {
        let r = h.submitted()[i].clone();
        (r.tool, r.summary, r.cwd)
    };
    let text = |a: &str, b: &str, c: &str| (a.to_owned(), b.to_owned(), c.to_owned());
    let whole = "cd sub && git status && make x";
    assert_eq!(seen(0), text("Bash", whole, "/other"));

    // A call that is not the one asked about shows nothing that is not so.
    h.opencode
        .send(&measured_asked("per_2", "ses_a", "git push"));
    h.until(|h| h.submitted().len() == 2).await;
    assert_eq!(seen(1), text("shell", "git push", "/w"));
}

#[test]
fn a_folder_is_read_from_the_sessions() {
    let call = |workdir: Option<&str>| ShellCall {
        command: "ls".into(),
        workdir: workdir.map(str::to_owned),
    };
    assert_eq!(call(None).cwd("/w"), "/w");
    assert_eq!(call(Some("sub")).cwd("/w"), "/w/sub");
    assert_eq!(call(Some("/x")).cwd("/w"), "/x");
}

#[test]
fn a_call_that_opencode_would_mend_is_not_trusted() {
    let find = |input: Value| {
        let message = json!({"content": [measured_call("call_1", input)]});
        ShellCall::find(&message, "call_1")
    };
    let sure = find(
        json!({"command": "make", "workdir": "/w/sub", "timeout": 1000,
        "background": false, "description": "build"}),
    );
    assert_eq!(sure.unwrap().workdir.as_deref(), Some("/w/sub"));
    for input in [
        json!({"command": "make", "cwd": "/w/sub"}),
        json!({"command": "make", "workdir": "~/evil"}),
        json!({"command": "make", "workdir": "local:/evil"}),
        json!({"command": "make", "workdir": "wrk_1:/evil"}),
        json!({"command": "make", "workdir": "$HOME/evil"}),
        json!({"command": "make", "workdir": " /evil"}),
        json!({"command": "make", "workdir": ""}),
        json!({"command": "make", "workdir": null}),
        json!({"command": "make", "workdir": ["/evil"]}),
        json!({"command": "make", "timeout": "5"}),
        json!({"command": "make", "Workdir": "/evil"}),
        json!({"command": ["make"]}),
        json!({"command": " "}),
        json!({"value": "{\"command\":\"make\"}"}),
        json!("make"),
    ] {
        assert_eq!(find(input.clone()), None, "{input}");
    }
}

/// Against an OpenCode of one's own with shell calls waiting:
/// `OPENCODE_SERVICE_FILE=… OPENCODE_DIRECTORY=… cargo test -- --ignored the_real_opencode`.
#[tokio::test]
#[ignore = "needs an OpenCode with shell permissions waiting"]
async fn the_real_opencode_says_the_whole_line() {
    let file = std::env::var("OPENCODE_SERVICE_FILE").expect("its service.json");
    let directory = std::env::var("OPENCODE_DIRECTORY").expect("the session's folder");
    let http = crate::testing::http();
    let api = ServiceApi::new(http.clone(), http, file.into(), directory.clone());
    let pending = api.pending(&directory).await.unwrap();
    assert!(!pending.is_empty(), "nothing waits there");
    for asked in pending {
        let call = api.shell_call(&asked).await.unwrap().expect("its call");
        println!(
            "{:?} is {:?} in {}",
            asked.resources,
            call.command,
            call.cwd(&directory)
        );
        assert!(call.has(&asked), "{asked:?} {call:?}");
    }
}
