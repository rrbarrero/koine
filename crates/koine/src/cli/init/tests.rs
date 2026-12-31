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
    /// Machine name fixed by the invitation.
    fixed: Option<String>,
    /// Answer every request with this code.
    fail: Option<&'static str>,
    requests: Vec<Value>,
}

type Shared = Arc<Mutex<Fake>>;

async fn enroll(State(state): State<Shared>, Json(req): Json<Value>) -> impl IntoResponse {
    let mut s = state.lock().unwrap();
    s.requests.push(req.clone());
    let refuse = |code: &str| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "refused", "code": code})),
        )
            .into_response()
    };
    if let Some(code) = s.fail {
        return refuse(code);
    }
    if req["invite_token"] != INVITE || req["machine"] != true {
        return refuse("unknown_invite");
    }
    let name = match (s.fixed.clone(), req["name"].as_str()) {
        (Some(f), _) => f,
        (None, Some(n)) => n.to_owned(),
        (None, None) => return refuse("name_required"),
    };
    (
        StatusCode::CREATED,
        Json(json!({
            "kind": "machine", "namespace": "team", "machine": name,
            "token": "koi_00000000000000aa.machine-secret",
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
    let mut argv = vec!["koine", "init", "--url", url];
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
        let m = Host {
            dirs: ProfileDir::new(self.tmp.path().join("config")),
            home: self.tmp.path().join("home"),
            opencode_dir: self.tmp.path().join("home/.config/opencode"),
            host: "Mac.lan".into(),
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
async fn connects_the_machine_with_its_hostname_and_creates_no_agent() {
    let (url, state) = serve(Fake::default()).await;
    let mut w = World::new();
    let file = w.token_file(0o600);
    let r = w
        .run(&args(&url, &["--invite-token-file", &file]))
        .await
        .unwrap();
    assert_eq!(r.to_string(), "team/mac_lan");
    let sent = state.lock().unwrap().requests.clone();
    assert_eq!(sent.len(), 2, "first without a name, then the hostname");
    assert_eq!(
        (&sent[0]["machine"], &sent[0]["name"]),
        (&json!(true), &Value::Null)
    );
    assert_eq!(sent[1]["name"], "mac_lan");

    let m = w.dirs().load_machine(&r).unwrap();
    assert_eq!(m.token, "koi_00000000000000aa.machine-secret");
    assert_eq!(m.broker_url, "wss://bus.example.com/mqtt");
    assert!(w.dirs().list().unwrap().is_empty(), "no agent yet");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = w.dirs().machine_path(&r);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let out = w.output();
    assert!(out.contains("--target claude --project"), "{out}");
    assert!(
        out.contains("\"--target\", \"codex\", \"--project\""),
        "{out}"
    );
    assert!(
        !out.contains("machine-secret") && !out.contains(INVITE),
        "no secrets printed: {out}"
    );
}

#[tokio::test]
async fn a_fixed_or_requested_name_is_used() {
    let (url, state) = serve(Fake {
        fixed: Some("ser5".into()),
        ..Fake::default()
    })
    .await;
    let mut w = World::new();
    w.env_token = Some(INVITE.into());
    let r = w.run(&args(&url, &[])).await.unwrap();
    assert_eq!(r.to_string(), "team/ser5");
    assert_eq!(state.lock().unwrap().requests.len(), 1);

    let (url, _) = serve(Fake::default()).await;
    let mut w = World::new();
    w.env_token = Some(INVITE.into());
    let r = w.run(&args(&url, &["--name", "laptop"])).await.unwrap();
    assert_eq!(r.to_string(), "team/laptop");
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
    assert!(w.dirs().list_machines().unwrap().is_empty());
}

#[tokio::test]
async fn stdin_env_and_prompt_sources() {
    let (url, state) = serve(Fake {
        fixed: Some("ser5".into()),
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
async fn refusals_explain_what_to_do() {
    for (code, hint) in [
        ("already_used", "already used"),
        ("expired", "expired"),
        ("machine_exists", "--name"),
        ("name_mismatch", "--name"),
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
        assert!(
            w.dirs().list_machines().unwrap().is_empty(),
            "nothing saved"
        );
    }
}

#[tokio::test]
async fn write_config_and_url_rules() {
    let (url, _) = serve(Fake {
        fixed: Some("ser5".into()),
        ..Fake::default()
    })
    .await;
    let mut w = World::new();
    w.env_token = Some(INVITE.into());
    w.run(&args(&url, &["--target", "codex", "--write-config"]))
        .await
        .unwrap();
    let toml = std::fs::read_to_string(w.tmp.path().join("home/.codex/config.toml")).unwrap();
    assert!(toml.contains("\"--project\""), "{toml}");

    // Antigravity also gets the hook that makes it start listening.
    let mut w = World::new();
    w.env_token = Some(INVITE.into());
    w.run(&args(&url, &["--target", "antigravity", "--write-config"]))
        .await
        .unwrap();
    let config = w.tmp.path().join("home/.gemini/config");
    let mcp = std::fs::read_to_string(config.join("mcp_config.json")).unwrap();
    assert!(mcp.contains("\"background\": \"always\""), "{mcp}");
    let hooks = std::fs::read_to_string(config.join("hooks.json")).unwrap();
    assert!(hooks.contains("koine-autolisten"), "{hooks}");
    assert!(
        w.output().contains("Added the SessionStart hook"),
        "{}",
        w.output()
    );
    // An installed hook is kept as it is.
    assert_eq!(
        crate::cli::clients::install_antigravity_hook(&w.tmp.path().join("home")).unwrap(),
        None
    );
    assert_eq!(
        std::fs::read_to_string(config.join("hooks.json")).unwrap(),
        hooks
    );

    // OpenCode's goes to its configuration directory, with the idle setting.
    let mut w = World::new();
    w.env_token = Some(INVITE.into());
    w.run(&args(&url, &["--target", "opencode", "--write-config"]))
        .await
        .unwrap();
    let oc =
        std::fs::read_to_string(w.tmp.path().join("home/.config/opencode/opencode.json")).unwrap();
    assert!(oc.contains("\"location_idle_timeout\": false"), "{oc}");
    assert!(oc.contains("\"--target\",\n"), "{oc}");

    let mut w = World::new();
    w.env_token = Some(INVITE.into());
    let err = w
        .run(&args(&url, &["--target", "codex", "--install-hook"]))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("antigravity"), "{err}");

    assert!(api_base("http://bus.example.com").is_err());
    assert!(api_base("ftp://localhost").is_err());
    assert_eq!(
        api_base("https://bus.example.com/koine").unwrap().as_str(),
        "https://bus.example.com/koine/"
    );
    assert!(api_base("http://127.0.0.1:8080").is_ok());
}

fn configure_args(client: Target) -> crate::config::ConfigureArgs {
    crate::config::ConfigureArgs {
        client: Some(client),
        target: None,
        mcp: false,
        permissions: false,
        listen_hook: false,
        approvals_hook: false,
        yes: false,
        statusline: false,
    }
}

struct Setup {
    _tmp: tempfile::TempDir,
    home: std::path::PathBuf,
    codex_home: std::path::PathBuf,
    dirs: ProfileDir,
    claude: std::path::PathBuf,
}

impl Setup {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let codex_home = tmp.path().join("codex-home");
        let dirs = ProfileDir::new(tmp.path().join("config"));
        // A Claude Code CLI that remembers the servers added.
        let claude = tmp.path().join("claude");
        let added = tmp.path().join("claude-added");
        std::fs::write(
            &claude,
            format!(
                "#!/bin/sh\necho \"$@\" >> '{log}'\n\
                 if [ \"$2\" = get ]; then test -f '{added}'; exit $?; fi\n\
                 if [ \"$2\" = add ]; then touch '{added}'; fi\n",
                log = tmp.path().join("claude-log").display(),
                added = added.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self {
            _tmp: tmp,
            home,
            codex_home,
            dirs,
            claude,
        }
    }

    fn run(&self, args: &crate::config::ConfigureArgs) -> anyhow::Result<String> {
        let mut out = Vec::new();
        configure_with(
            args,
            &self.dirs,
            &self.home,
            &self.codex_home,
            &self.home.join(".config/opencode"),
            self.claude.as_os_str(),
            &mut out,
        )?;
        Ok(String::from_utf8(out).unwrap())
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.home.join(path)).unwrap()
    }

    fn claude_log(&self) -> String {
        std::fs::read_to_string(self.claude.with_file_name("claude-log")).unwrap_or_default()
    }
}

#[test]
fn configure_codex_sets_up_everything_once() {
    let s = Setup::new();
    let text = s.run(&configure_args(Target::Codex)).unwrap();
    assert!(text.contains("Added the koine MCP server"), "{text}");
    let config = s.read(".codex/config.toml");
    assert!(config.contains("[mcp_servers.koine]"), "{config}");
    assert!(
        config.contains("default_tools_approval_mode = \"approve\""),
        "{config}"
    );
    assert!(s.codex_home.join("hooks.json").exists());
    // Again: nothing changes and nothing fails.
    let again = s.run(&configure_args(Target::Codex)).unwrap();
    assert!(again.contains("already configured"), "{again}");
    assert!(again.contains("already run without asking"), "{again}");
    assert!(again.contains("hook is already installed"), "{again}");
    assert_eq!(s.read(".codex/config.toml"), config);
}

#[test]
fn configure_codex_permissions_fixes_an_older_setup() {
    let s = Setup::new();
    let file = s.home.join(".codex/config.toml");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        "[mcp_servers.koine]\ncommand = \"koine\"\nrequired = true\n\n[mcp_servers.other]\ncommand = \"x\"\n",
    )
    .unwrap();
    let args = crate::config::ConfigureArgs {
        permissions: true,
        ..configure_args(Target::Codex)
    };
    s.run(&args).unwrap();
    assert_eq!(
        s.read(".codex/config.toml"),
        "[mcp_servers.koine]\ncommand = \"koine\"\nrequired = true\ndefault_tools_approval_mode = \"approve\"\n\n[mcp_servers.other]\ncommand = \"x\"\n"
    );
    assert!(
        !s.codex_home.join("hooks.json").exists(),
        "only what was asked"
    );
}

#[test]
fn configure_antigravity_sets_up_everything() {
    let s = Setup::new();
    let text = s.run(&configure_args(Target::Antigravity)).unwrap();
    for done in [
        "MCP server",
        "Allowed koine's tools",
        "SessionStart hook",
        "tool approval hook",
        "statusLine",
    ] {
        assert!(text.contains(done), "{done}: {text}");
    }
    let settings: serde_json::Value =
        serde_json::from_str(&s.read(".gemini/antigravity-cli/settings.json")).unwrap();
    assert_eq!(
        settings["permissions"]["allow"],
        serde_json::json!(["mcp(koine/*)"])
    );
    assert!(
        s.read(".gemini/config/mcp_config.json")
            .contains("\"koine\"")
    );
    assert!(s.run(&configure_args(Target::Antigravity)).is_ok(), "again");
}

#[test]
fn configure_claude_adds_the_server_with_its_cli_and_allows_the_tools() {
    let s = Setup::new();
    let settings = s.home.join(".claude/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(
        &settings,
        r#"{"permissions":{"allow":["Bash(ls:*)"]},"theme":"dark"}"#,
    )
    .unwrap();
    let text = s.run(&configure_args(Target::Claude)).unwrap();
    assert!(
        text.contains("Added the koine MCP server to Claude Code"),
        "{text}"
    );
    assert!(
        text.contains("--dangerously-load-development-channels server:koine"),
        "{text}"
    );
    assert!(
        s.claude_log()
            .contains("mcp add koine -s user -- koine bridge --target claude --project"),
        "{}",
        s.claude_log()
    );
    let v: serde_json::Value = serde_json::from_str(&s.read(".claude/settings.json")).unwrap();
    assert_eq!(
        v["permissions"]["allow"],
        serde_json::json!(["Bash(ls:*)", "mcp__koine__*"])
    );
    assert_eq!(v["theme"], "dark");
    let again = s.run(&configure_args(Target::Claude)).unwrap();
    assert!(
        again.contains("already has the koine MCP server"),
        "{again}"
    );
    assert_eq!(s.claude_log().matches("mcp add").count(), 1);
}

#[test]
fn configure_refuses_what_does_not_apply() {
    let s = Setup::new();
    assert!(
        s.run(&configure_args(Target::Generic)).is_err(),
        "nothing to write"
    );
    let opencode = |f: fn(&mut crate::config::ConfigureArgs)| {
        let mut a = configure_args(Target::Opencode);
        f(&mut a);
        s.run(&a)
    };
    assert!(opencode(|a| a.approvals_hook = true).is_err());
    assert!(opencode(|a| a.permissions = true).is_err());
    let text = opencode(|_| {}).unwrap();
    assert!(text.contains("MCP server"), "{text}");
    assert!(!text.contains("tools"), "OpenCode does not ask: {text}");
}

#[test]
fn configure_opencode_keeps_the_bridge_running_in_idle_directories() {
    let s = Setup::new();
    let text = s.run(&configure_args(Target::Opencode)).unwrap();
    assert!(
        text.contains("Set experimental.location_idle_timeout to false"),
        "{text}"
    );
    let file = ".config/opencode/opencode.json";
    let written = s.read(file);
    let v: serde_json::Value = serde_json::from_str(&written).unwrap();
    assert_eq!(v["experimental"]["location_idle_timeout"], false);
    assert_eq!(v["mcp"]["servers"]["koine"]["type"], "local");

    let again = s.run(&configure_args(Target::Opencode)).unwrap();
    assert!(
        again.contains("already keeps the bridge running"),
        "{again}"
    );
    assert_eq!(s.read(file), written);

    // A value the user chose stays, with a warning.
    let chosen = written.replace(
        "\"location_idle_timeout\": false",
        "\"location_idle_timeout\": \"2 hours\"",
    );
    std::fs::write(s.home.join(file), &chosen).unwrap();
    let warned = s.run(&configure_args(Target::Opencode)).unwrap();
    assert!(
        warned.contains("Warning:") && warned.contains("\"2 hours\"; left as it is"),
        "{warned}"
    );
    assert_eq!(s.read(file), chosen);
}

#[test]
fn configure_opencode_never_rewrites_a_jsonc_file_with_comments() {
    let s = Setup::new();
    let file = ".config/opencode/opencode.jsonc";
    let original = "{\n  // my models\n  \"theme\": \"dark\",\n}\n";
    std::fs::create_dir_all(s.home.join(".config/opencode")).unwrap();
    std::fs::write(s.home.join(file), original).unwrap();
    let text = s.run(&configure_args(Target::Opencode)).unwrap();
    assert!(
        text.contains("opencode.jsonc has comments or trailing commas"),
        "{text}"
    );
    assert!(
        text.contains("Add this by hand at the top level of the object:\n\n\"mcp\": {"),
        "{text}"
    );
    assert!(
        text.contains("\"experimental\": {\n  \"location_idle_timeout\": false\n}"),
        "{text}"
    );
    assert_eq!(s.read(file), original);
    assert!(!s.home.join(".config/opencode/opencode.json").exists());
}
