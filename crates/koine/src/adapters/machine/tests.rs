//! Agent creation by a machine against a fake bus (axum on loopback).

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::post;
use serde_json::{Value, json};

use super::*;

const MACHINE_TOKEN: &str = "koi_00000000000000aa.machine-secret";

#[derive(Default)]
struct Fake {
    requests: Vec<Value>,
    /// Answer this many requests with 429 first.
    throttle: usize,
    /// Answer every request with 401.
    refuse: bool,
}

type Shared = Arc<Mutex<Fake>>;

async fn create(
    State(state): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<Value>,
) -> impl IntoResponse {
    // Let concurrent callers overlap if the lock does not serialize them.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let mut s = state.lock().unwrap();
    s.requests.push(req.clone());
    if s.throttle > 0 {
        s.throttle -= 1;
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [("retry-after", "0")],
            Json(json!({})),
        )
            .into_response();
    }
    let auth = headers.get("authorization").and_then(|v| v.to_str().ok());
    if s.refuse || auth != Some(&format!("Bearer {MACHINE_TOKEN}")) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "unauthorized", "code": "unauthorized"})),
        )
            .into_response();
    }
    let id = req["agent_id"].as_str().unwrap();
    (
        StatusCode::CREATED,
        Json(json!({
            "agent_id": id, "namespace": "team", "username": format!("team:{id}"),
            "client_id": format!("team:{id}"), "token": format!("koi_0123456789abcdef.{id}"),
            "broker_url": "wss://bus.example.com/mqtt", "api_url": "https://bus.example.com",
        })),
    )
        .into_response()
}

async fn serve(fake: Fake) -> (String, Shared) {
    let state = Arc::new(Mutex::new(fake));
    let app = Router::new()
        .route("/api/v1/machine/agents", post(create))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), state)
}

struct World {
    tmp: tempfile::TempDir,
}

impl World {
    fn new() -> Self {
        crate::adapters::tls::install_crypto_provider();
        Self {
            tmp: tempfile::tempdir().unwrap(),
        }
    }

    fn dirs(&self) -> ProfileDir {
        ProfileDir::new(self.tmp.path().join("config"))
    }

    fn machine(&self, url: &str, name: &str) -> ProfileRef {
        let m = MachineProfile {
            namespace: "team".parse().unwrap(),
            name: name.parse().unwrap(),
            token: MACHINE_TOKEN.into(),
            broker_url: "wss://bus.example.com/mqtt".into(),
            api_url: url.into(),
            ca_cert: None,
        };
        self.dirs().save_machine(&m).unwrap();
        m.reference()
    }

    fn project(&self, path: &str) -> PathBuf {
        let root = self.tmp.path().join(path);
        std::fs::create_dir_all(root.join(".git")).unwrap();
        crate::adapters::profiles::project_root(&root).unwrap()
    }
}

#[tokio::test]
async fn the_first_bridge_creates_and_binds_the_projects_agent() {
    let (url, state) = serve(Fake::default()).await;
    let w = World::new();
    w.machine(&url, "ser5");
    let root = w.project("work/koine");

    let p = project_profile(&w.dirs(), Target::Claude, &root, None)
        .await
        .unwrap();
    assert_eq!(p.reference().to_string(), "team/ser5-claude-koine");
    assert_eq!(p.token, "koi_0123456789abcdef.ser5-claude-koine");
    assert_eq!(p.target, "claude");
    let sent = state.lock().unwrap().requests[0].clone();
    assert_eq!(sent["agent_id"], "ser5-claude-koine");
    assert_eq!(
        sent["public_key"],
        p.signing_key().unwrap().public_key().to_string(),
        "the key kept is the one registered"
    );
    assert_eq!(
        w.dirs().project_binding(Target::Claude, &root).unwrap(),
        Some(p.reference())
    );

    let again = project_profile(&w.dirs(), Target::Claude, &root, None)
        .await
        .unwrap();
    assert_eq!(again, p);
    assert_eq!(
        state.lock().unwrap().requests.len(),
        1,
        "reused, not created again"
    );

    let codex = project_profile(&w.dirs(), Target::Codex, &root, None)
        .await
        .unwrap();
    assert_eq!(codex.reference().to_string(), "team/ser5-codex-koine");
}

#[tokio::test]
async fn another_project_with_the_same_directory_name_gets_a_suffix() {
    let (url, _) = serve(Fake::default()).await;
    let w = World::new();
    w.machine(&url, "ser5");
    let first = project_profile(&w.dirs(), Target::Claude, &w.project("a/api"), None)
        .await
        .unwrap();
    let second = project_profile(&w.dirs(), Target::Claude, &w.project("b/api"), None)
        .await
        .unwrap();
    assert_eq!(first.agent_id.as_str(), "ser5-claude-api");
    let id = second.agent_id.as_str();
    assert!(
        id.starts_with("ser5-claude-api-") && id.len() == "ser5-claude-api-".len() + 16,
        "{id}"
    );
}

#[tokio::test]
async fn bridges_starting_together_create_one_agent() {
    let (url, state) = serve(Fake::default()).await;
    let w = World::new();
    w.machine(&url, "ser5");
    let root = w.project("work/koine");
    let dirs = w.dirs();
    let (a, b) = tokio::join!(
        project_profile(&dirs, Target::Claude, &root, None),
        project_profile(&dirs, Target::Claude, &root, None),
    );
    assert_eq!(a.unwrap(), b.unwrap());
    assert_eq!(state.lock().unwrap().requests.len(), 1);
}

#[tokio::test]
async fn throttling_is_retried_and_refusals_explain_what_to_do() {
    let (url, state) = serve(Fake {
        throttle: 2,
        ..Fake::default()
    })
    .await;
    let w = World::new();
    w.machine(&url, "ser5");
    let root = w.project("work/koine");
    project_profile(&w.dirs(), Target::Claude, &root, None)
        .await
        .unwrap();
    assert_eq!(state.lock().unwrap().requests.len(), 3);

    let (url, _) = serve(Fake {
        refuse: true,
        ..Fake::default()
    })
    .await;
    let w = World::new();
    w.machine(&url, "ser5");
    let root = w.project("work/koine");
    let err = project_profile(&w.dirs(), Target::Claude, &root, None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("koine init"), "{err}");
    assert!(w.dirs().list().unwrap().is_empty(), "nothing saved");
    assert_eq!(
        w.dirs().project_binding(Target::Claude, &root).unwrap(),
        None
    );
}

#[tokio::test]
async fn the_machine_must_be_enrolled_and_unambiguous() {
    let (url, state) = serve(Fake::default()).await;
    let w = World::new();
    let root = w.project("work/koine");
    let err = project_profile(&w.dirs(), Target::Codex, &root, None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("koine init"), "{err}");

    w.machine(&url, "ser5");
    w.machine(&url, "laptop");
    let err = project_profile(&w.dirs(), Target::Codex, &root, None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("KOINE_MACHINE"), "{err}");
    assert!(state.lock().unwrap().requests.is_empty());
    let p = project_profile(&w.dirs(), Target::Codex, &root, Some("team/laptop"))
        .await
        .unwrap();
    assert_eq!(p.agent_id.as_str(), "laptop-codex-koine");
}

#[test]
fn ids_keep_the_machine_prefix() {
    let name: AgentId = "m".repeat(32).parse().unwrap();
    let root = Path::new(&"/work/".to_owned()).join("d".repeat(80));
    let free = agent_id(&name, Target::Antigravity, &root, |_| false);
    assert!(
        free.as_str().starts_with(&format!("{name}-antigravity-")),
        "{free}"
    );
    assert_eq!(free.as_str().len(), 64);
    let taken = agent_id(&name, Target::Antigravity, &root, |_| true);
    assert!(taken.as_str().starts_with(&format!("{name}-")), "{taken}");
    assert_eq!(taken.as_str().len(), 64);
}
