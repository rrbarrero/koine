//! `koine init` against a fake enrollment endpoint (axum on loopback).

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::post;
use serde_json::{Value, json};

use super::*;

const INVITE: &str = "kinv_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

#[derive(Default)]
struct Fake {
    /// Agent id fixed by the invitation.
    fixed: Option<String>,
    /// Answer every request with this code.
    fail: Option<&'static str>,
    requests: Vec<Value>,
}

type Shared = Arc<Mutex<Fake>>;

async fn enroll(State(state): State<Shared>, Json(req): Json<Value>) -> impl IntoResponse {
    let mut s = state.lock().unwrap();
    s.requests.push(req.clone());
    if let Some(code) = s.fail {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "refused", "code": code})),
        )
            .into_response();
    }
    if req["invite_token"] != INVITE {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "unknown invitation", "code": "unknown_invite"})),
        )
            .into_response();
    }
    let id = match (s.fixed.clone(), req["agent_id"].as_str()) {
        (Some(f), _) => f,
        (None, Some(id)) => id.to_owned(),
        (None, None) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "agent_id is required", "code": "agent_id_required"})),
            )
                .into_response();
        }
    };
    (
        StatusCode::CREATED,
        Json(json!({
            "agent_id": id, "namespace": "team", "username": format!("team:{id}"),
            "client_id": format!("team:{id}"), "token": "koi_0123456789abcdef.agent-secret",
            "broker_url": "wss://bus.example.com/mqtt", "api_url": "https://bus.example.com",
        })),
    )
        .into_response()
}

async fn serve(fake: Fake) -> (String, Shared) {
    let state = Arc::new(Mutex::new(fake));
    let app = Router::new()
        .route("/api/v1/enroll", post(enroll))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), state)
}

fn args(url: &str, extra: &[&str]) -> InitArgs {
    use clap::Parser;
    let mut argv = vec!["koine", "init", "--url", url, "--target", "codex"];
    argv.extend_from_slice(extra);
    match crate::config::Cli::try_parse_from(argv).unwrap().command {
        crate::config::Command::Init(a) => a,
        _ => unreachable!(),
    }
}

struct World {
    tmp: tempfile::TempDir,
    stdin: std::io::Cursor<Vec<u8>>,
    out: Vec<u8>,
    env_token: Option<String>,
    tty: bool,
    prompted: usize,
}

impl World {
    fn new() -> Self {
        crate::adapters::tls::install_crypto_provider();
        Self {
            tmp: tempfile::tempdir().unwrap(),
            stdin: std::io::Cursor::new(Vec::new()),
            out: Vec::new(),
            env_token: None,
            tty: false,
            prompted: 0,
        }
    }

    fn dirs(&self) -> ProfileDir {
        ProfileDir::new(self.tmp.path().join("config"))
    }

    async fn run(&mut self, a: &InitArgs) -> anyhow::Result<ProfileRef> {
        let prompted = &mut self.prompted;
        let mut prompt = || {
            *prompted += 1;
            Ok(format!("{INVITE}\n"))
        };
        let m = Machine {
            dirs: ProfileDir::new(self.tmp.path().join("config")),
            home: self.tmp.path().join("home"),
            host: "Mac.lan".into(),
            cwd: "/work/api".into(),
            env_token: self.env_token.take(),
            stdin: &mut self.stdin,
            stdin_is_tty: self.tty,
            prompt: &mut prompt,
            out: &mut self.out,
        };
        run(a, m).await
    }

    fn output(&self) -> String {
        String::from_utf8(self.out.clone()).unwrap()
    }

    fn token_file(&self, mode: u32) -> String {
        let path = self.tmp.path().join(format!("invite-{mode:o}.tok"));
        std::fs::write(&path, format!("{INVITE}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        path.display().to_string()
    }
}

#[tokio::test]
async fn enrolls_from_a_private_file_and_saves_a_private_profile() {
    let (url, state) = serve(Fake {
        fixed: Some("dev".into()),
        ..Fake::default()
    })
    .await;
    let mut w = World::new();
    let file = w.token_file(0o600);
    let r = w
        .run(&args(&url, &["--invite-token-file", &file]))
        .await
        .unwrap();
    assert_eq!(r.to_string(), "team/dev");

    let profile = w.dirs().load(&r).unwrap();
    assert_eq!(profile.token, "koi_0123456789abcdef.agent-secret");
    assert_eq!(profile.broker_url, "wss://bus.example.com/mqtt");
    assert_eq!(profile.target, "codex");
    let key = profile.signing_key().unwrap();
    let sent = &state.lock().unwrap().requests[0];
    assert_eq!(
        sent["public_key"],
        key.public_key().to_string(),
        "the key we keep is the one enrolled"
    );
    assert_eq!(sent["agent_id"], Value::Null);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&w.dirs().profile_path(&r)), 0o600);
        assert_eq!(mode(&w.dirs().key_path(&r)), 0o600);
        assert_eq!(
            w.dirs().profile_path(&r),
            w.tmp.path().join("config/profiles/team/dev.json")
        );
        assert_eq!(
            w.dirs().key_path(&r),
            w.tmp.path().join("config/keys/team/dev.key")
        );
    }
    let out = w.output();
    assert!(
        out.contains("[mcp_servers.koine]") && out.contains("--profile\", \"team/dev\""),
        "{out}"
    );
    assert!(
        !out.contains("agent-secret") && !out.contains(INVITE),
        "no secrets printed: {out}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_readable_token_file_is_refused_before_any_request() {
    let (url, state) = serve(Fake::default()).await;
    let mut w = World::new();
    let file = w.token_file(0o644);
    let err = w
        .run(&args(&url, &["--invite-token-file", &file]))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("chmod 600"), "{err}");
    assert!(state.lock().unwrap().requests.is_empty());
    assert!(w.dirs().list().unwrap().is_empty());
}

#[tokio::test]
async fn stdin_env_and_prompt_sources() {
    let (url, state) = serve(Fake {
        fixed: Some("dev".into()),
        ..Fake::default()
    })
    .await;

    let mut w = World::new();
    w.stdin = std::io::Cursor::new(format!("{INVITE}\nignored\n").into_bytes());
    w.run(&args(&url, &["--invite-token-stdin"])).await.unwrap();

    let mut w = World::new();
    w.env_token = Some(INVITE.into());
    w.run(&args(&url, &[])).await.unwrap();

    let mut w = World::new();
    w.tty = true;
    w.run(&args(&url, &[])).await.unwrap();
    assert_eq!(w.prompted, 1, "asked without echo");

    let mut w = World::new();
    let err = w.run(&args(&url, &[])).await.unwrap_err();
    assert!(err.to_string().contains("--invite-token-file"), "{err}");
    assert_eq!(
        state.lock().unwrap().requests.len(),
        3,
        "no request without a token"
    );

    let mut w = World::new();
    w.env_token = Some("koi_not_an_invite".into());
    let err = w.run(&args(&url, &[])).await.unwrap_err();
    assert!(err.to_string().contains("kinv_"), "{err}");
}

#[tokio::test]
async fn an_open_invitation_gets_the_default_id_or_the_requested_one() {
    let (url, state) = serve(Fake::default()).await;
    let mut w = World::new();
    w.env_token = Some(INVITE.into());
    let r = w.run(&args(&url, &[])).await.unwrap();
    assert_eq!(r.to_string(), "team/mac_lan-codex-api");
    let ids: Vec<Value> = state
        .lock()
        .unwrap()
        .requests
        .iter()
        .map(|r| r["agent_id"].clone())
        .collect();
    assert_eq!(ids, [Value::Null, json!("mac_lan-codex-api")]);

    let mut w = World::new();
    w.env_token = Some(INVITE.into());
    let r = w
        .run(&args(&url, &["--agent-id", "reviewer"]))
        .await
        .unwrap();
    assert_eq!(r.to_string(), "team/reviewer");
}

#[tokio::test]
async fn refusals_explain_what_to_do() {
    for (code, hint) in [
        ("already_used", "already used"),
        ("expired", "expired"),
        ("agent_exists", "--agent-id"),
    ] {
        let (url, _) = serve(Fake {
            fail: Some(code),
            ..Fake::default()
        })
        .await;
        let mut w = World::new();
        w.env_token = Some(INVITE.into());
        let err = w.run(&args(&url, &[])).await.unwrap_err();
        assert!(err.to_string().contains(hint), "{code}: {err}");
        assert!(w.dirs().list().unwrap().is_empty(), "nothing saved");
    }
}

#[tokio::test]
async fn an_old_profile_with_the_same_name_is_kept_aside() {
    let (url, _) = serve(Fake {
        fixed: Some("dev".into()),
        ..Fake::default()
    })
    .await;
    let mut w = World::new();
    w.env_token = Some(INVITE.into());
    let r = w.run(&args(&url, &[])).await.unwrap();
    let first_key = w.dirs().load(&r).unwrap().signing_key().unwrap().to_bytes();
    w.env_token = Some(INVITE.into());
    w.run(&args(&url, &[])).await.unwrap();
    assert_ne!(
        w.dirs().load(&r).unwrap().signing_key().unwrap().to_bytes(),
        first_key
    );
    let kept: Vec<_> = std::fs::read_dir(w.tmp.path().join("config/profiles/team"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with("dev.json.bak-"))
        .collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(w.output().contains("moved to"));
}

#[tokio::test]
async fn write_config_and_url_rules() {
    let (url, _) = serve(Fake {
        fixed: Some("dev".into()),
        ..Fake::default()
    })
    .await;
    let mut w = World::new();
    w.env_token = Some(INVITE.into());
    w.run(&args(&url, &["--write-config"])).await.unwrap();
    let toml = std::fs::read_to_string(w.tmp.path().join("home/.codex/config.toml")).unwrap();
    assert!(toml.contains("\"--profile\", \"team/dev\""), "{toml}");

    let mut w = World::new();
    w.env_token = Some(INVITE.into());
    let err = w.run(&args(&url, &["--install-hook"])).await.unwrap_err();
    assert!(err.to_string().contains("antigravity"), "{err}");

    assert!(api_base("http://bus.example.com").is_err());
    assert!(api_base("ftp://localhost").is_err());
    assert_eq!(
        api_base("https://bus.example.com/koine").unwrap().as_str(),
        "https://bus.example.com/koine/"
    );
    assert!(api_base("http://127.0.0.1:8080").is_ok());
}
