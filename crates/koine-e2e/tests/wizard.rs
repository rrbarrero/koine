//! The Hito 5 smoke test, with the real `koine` binary against the dev
//! stack: invitation from the Admin API → `koine init` (token file `0600`,
//! then stdin; a `0644` file is refused) → `koine bridge --profile` → the
//! agents appear live in the panel feed → message with an attachment over
//! MCP → disabling the sender revokes its token → re-enrolling restores the
//! same identity with a new signing key.
//!
//! ```sh
//! make test-e2e
//! ```

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use koine::adapters::profiles::{ProfileDir, project_root};
use koine::adapters::tls::{client_config, http_client, install_crypto_provider};
use koine::config::Target;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};

const API: &str = "https://localhost:18443";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn ca() -> PathBuf {
    root().join("deploy/.dev-certs/ca.pem")
}

/// The `koine` binary (`make test-e2e` builds it first).
fn koine_bin() -> PathBuf {
    std::env::var_os("KOINE_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| root().join("target/debug/koine"))
}

fn tls() -> Arc<rustls::ClientConfig> {
    install_crypto_provider();
    client_config(Some(&ca())).unwrap()
}

fn unique(prefix: &str) -> String {
    format!(
        "{prefix}-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    )
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[cfg(unix)]
fn chmod(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

struct Admin {
    http: reqwest::Client,
    cookie: String,
    csrf: String,
}

impl Admin {
    async fn login() -> Self {
        let http = http_client(&tls(), Duration::from_secs(30)).unwrap();
        let r = http
            .post(format!("{API}/api/v1/auth/login"))
            .json(&json!({"username": "admin", "password": "dev-admin-password"}))
            .send()
            .await
            .expect("koined is up (make dev-up)");
        assert!(r.status().is_success(), "login: {}", r.status());
        let cookie = r.headers()["set-cookie"].to_str().unwrap();
        let cookie = cookie.split(';').next().unwrap().to_owned();
        let body: Value = r.json().await.unwrap();
        Self {
            http,
            cookie,
            csrf: body["csrf"].as_str().unwrap().to_owned(),
        }
    }

    async fn post(&self, path: &str, body: Value) -> Value {
        let r = self
            .http
            .post(format!("{API}{path}"))
            .header("cookie", &self.cookie)
            .header("x-koine-csrf", &self.csrf)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "{path}: {}", r.status());
        r.json().await.unwrap_or(Value::Null)
    }

    async fn invite(&self, ns: &str, id: Option<&str>) -> String {
        let r = self
            .post(
                "/api/v1/admin/invites",
                json!({"namespace": ns, "agent_id": id, "target_hint": "generic"}),
            )
            .await;
        r["token"].as_str().unwrap().to_owned()
    }
}

/// The panel's live feed: server-sent events read chunk by chunk.
struct Feed {
    resp: reqwest::Response,
    buf: String,
}

impl Feed {
    async fn open(admin: &Admin) -> Self {
        let resp = admin
            .http
            .get(format!("{API}/api/v1/admin/events"))
            .header("cookie", &admin.cookie)
            .timeout(Duration::from_secs(300))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        Self {
            resp,
            buf: String::new(),
        }
    }

    /// Waits for an event (`snapshot`, `card` or `removed`) whose data
    /// satisfies `matches`.
    async fn wait(&mut self, what: &str, matches: impl Fn(&str, &Value) -> bool) {
        let found = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                while let Some(end) = self.buf.find("\n\n") {
                    let event: String = self.buf.drain(..end + 2).collect();
                    let field = |k: &str| {
                        event
                            .lines()
                            .find_map(|l| l.strip_prefix(k))
                            .unwrap_or_default()
                            .to_owned()
                    };
                    let data = serde_json::from_str(&field("data: ")).unwrap_or(Value::Null);
                    if matches(&field("event: "), &data) {
                        return;
                    }
                }
                let chunk = self.resp.chunk().await.unwrap().expect("feed open");
                self.buf.push_str(&String::from_utf8_lossy(&chunk));
            }
        })
        .await;
        assert!(found.is_ok(), "{what} never appeared in the panel feed");
    }

    /// Waits until `ns:id` shows up online.
    async fn wait_online(&mut self, ns: &str, id: &str) {
        self.wait(&format!("{ns}:{id} online"), |_, data| {
            let cards = match data {
                Value::Array(list) => list.clone(),
                card => vec![card.clone()],
            };
            cards
                .iter()
                .any(|c| c["namespace"] == ns && c["id"] == id && c["online"] == true)
        })
        .await;
    }

    /// Waits until the card of `ns:id` is removed.
    async fn wait_removed(&mut self, ns: &str, id: &str) {
        let identity = format!("{ns}:{id}");
        self.wait(&format!("{identity} removed"), |event, data| {
            event == "removed" && data["id"] == identity.as_str()
        })
        .await;
    }
}

/// Minimal MCP client over Streamable HTTP (JSON-RPC, SSE responses).
struct Mcp {
    http: reqwest::Client,
    url: String,
    session: Option<String>,
    next_id: u64,
}

impl Mcp {
    async fn connect(port: u16) -> Self {
        let mut mcp = Self {
            http: reqwest::Client::new(),
            url: format!("http://127.0.0.1:{port}/"),
            session: None,
            next_id: 0,
        };
        mcp.rpc(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "koine-e2e", "version": "0"},
            }),
        )
        .await;
        mcp.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
        mcp
    }

    async fn send(&self, body: Value) -> reqwest::Response {
        let mut req = self
            .http
            .post(&self.url)
            .header("accept", "application/json, text/event-stream")
            .json(&body);
        if let Some(s) = &self.session {
            req = req.header("mcp-session-id", s);
        }
        req.send().await.expect("bridge MCP endpoint up")
    }

    async fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let resp = self
            .send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        if let Some(s) = resp.headers().get("mcp-session-id") {
            self.session = Some(s.to_str().unwrap().to_owned());
        }
        let text = resp.text().await.unwrap();
        let messages: Vec<Value> = if text.trim_start().starts_with('{') {
            vec![serde_json::from_str(&text).unwrap()]
        } else {
            text.lines()
                .filter_map(|l| l.strip_prefix("data:"))
                .filter_map(|d| serde_json::from_str(d.trim()).ok())
                .collect()
        };
        let reply = messages
            .into_iter()
            .find(|m| m["id"] == id)
            .unwrap_or_else(|| panic!("no answer to {method}: {text}"));
        assert!(reply["error"].is_null(), "{method}: {reply}");
        reply["result"].clone()
    }

    /// Calls a tool and returns its text output.
    async fn tool(&mut self, name: &str, args: Value) -> String {
        let r = self
            .rpc("tools/call", json!({"name": name, "arguments": args}))
            .await;
        let text = r["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        assert_ne!(r["isError"], true, "{name}: {text}");
        text
    }

    async fn wait_for_agent(&mut self, id: &str, public_key: Option<&str>) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let agents: Vec<Value> = serde_json::from_str(
                    &self.tool("list_agents", json!({"online_only": true})).await,
                )
                .unwrap();
                if agents
                    .iter()
                    .any(|a| a["id"] == id && public_key.is_none_or(|key| a["public_key"] == key))
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("agent {id} never reached the bridge's card cache"));
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn koine(config: &Path) -> Command {
    let mut c = Command::new(koine_bin());
    c.env("KOINE_CONFIG_DIR", config)
        .env_remove("KOINE_INVITE_TOKEN")
        .env("KOINE_LOG", "info")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    c
}

async fn bridge(config: &Path, profile: &str, port: u16, log: &Path) -> Child {
    let log = std::fs::File::create(log).unwrap();
    let mut c = koine(config);
    c.args(["bridge", "--target", "generic", "--profile", profile])
        .arg("--http-listen")
        .arg(format!("127.0.0.1:{port}"))
        .stdout(Stdio::null())
        .stderr(log);
    let child = c.spawn().unwrap();
    // The endpoint is up once it accepts connections.
    for _ in 0..100 {
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            return child;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("bridge {profile} never listened");
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn one_global_codex_config_brings_two_project_identities_online() {
    let admin = Admin::login().await;
    let ns = unique("project");
    admin
        .post("/api/v1/admin/namespaces", json!({"name": ns}))
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let config = tmp.path().join("config");
    let home = tmp.path().join("home");
    let dirs = ProfileDir::new(config.clone());
    let project_args = ["bridge", "--target", "codex", "--project"];
    let mut bridges = Vec::new();
    let mut ids = Vec::new();

    for (idx, parent) in ["first", "second"].into_iter().enumerate() {
        // Same basename, distinct worktrees. Start the bridge below the root.
        let root = tmp.path().join(parent).join("app");
        let subdir = root.join("src");
        std::fs::create_dir_all(&subdir).unwrap();
        std::fs::create_dir(root.join(".git")).unwrap();

        let mut init = koine(&config);
        init.current_dir(&root)
            .env("HOME", &home)
            .args([
                "init",
                "--project",
                "--target",
                "codex",
                "--url",
                API,
                "--ca-cert",
            ])
            .arg(ca());
        init.env("KOINE_INVITE_TOKEN", admin.invite(&ns, None).await);
        if idx == 0 {
            init.arg("--write-config");
        }
        let result = init.output().await.unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );

        let profile = dirs
            .project_profile(Target::Codex, &project_root(&subdir).unwrap())
            .unwrap();
        assert_eq!(profile.namespace.as_str(), ns);
        ids.push(profile.agent_id.to_string());
        let mut feed = Feed::open(&admin).await;
        let child = koine(&config)
            .env("HOME", &home)
            .current_dir(&subdir)
            .args(project_args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        bridges.push(child);
        feed.wait_online(&ns, &ids[idx]).await;
    }
    assert_ne!(ids[0], ids[1]);
    let config = std::fs::read_to_string(home.join(".codex/config.toml")).unwrap();
    assert!(config.contains(r#"args = ["bridge", "--target", "codex", "--project"]"#));
    Feed::open(&admin)
        .await
        .wait("both project agents online", |event, cards| {
            event == "snapshot"
                && cards.as_array().is_some_and(|cards| {
                    ids.iter().all(|id| {
                        cards.iter().any(|card| {
                            card["namespace"] == ns
                                && card["id"] == id.as_str()
                                && card["online"] == true
                        })
                    })
                })
        })
        .await;
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn wizard_flow_from_invitation_to_revocation_and_recovery() {
    let admin = Admin::login().await;
    let ns = unique("wiz");
    admin
        .post("/api/v1/admin/namespaces", json!({"name": ns}))
        .await;
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    let ca = ca();
    let init_args = |extra: &[&str]| -> Vec<String> {
        let mut v: Vec<String> = ["init", "--url", API, "--target", "generic", "--ca-cert"]
            .map(str::to_owned)
            .to_vec();
        v.push(ca.display().to_string());
        v.extend(extra.iter().map(|s| (*s).to_owned()));
        v
    };

    // Alice: a readable token file is refused, then accepted at 0600.
    let alice_invite = admin.invite(&ns, Some("alice")).await;
    let token_file = dir.path().join("alice.tok");
    std::fs::write(&token_file, format!("{alice_invite}\n")).unwrap();
    let file_arg = token_file.display().to_string();
    let args = init_args(&["--invite-token-file", &file_arg]);
    assert!(
        args.iter().all(|a| !a.contains(&alice_invite)),
        "the invitation is never an argument"
    );
    #[cfg(unix)]
    {
        chmod(&token_file, 0o644);
        let out = koine(&config).args(&args).output().await.unwrap();
        assert!(!out.status.success());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("chmod 600"), "{err}");
        chmod(&token_file, 0o600);
    }
    let out = koine(&config).args(&args).output().await.unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "init alice: {stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains(&format!("--profile {ns}/alice")),
        "{stdout}"
    );
    assert!(
        !stdout.contains(&alice_invite) && !stdout.contains("koi_"),
        "no secrets printed"
    );

    // Bob: token through stdin.
    let bob_invite = admin.invite(&ns, Some("bob")).await;
    let mut child = koine(&config)
        .args(init_args(&["--invite-token-stdin"]))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin
        .write_all(format!("{bob_invite}\n").as_bytes())
        .await
        .unwrap();
    drop(stdin);
    let out = child.wait_with_output().await.unwrap();
    assert!(
        out.status.success(),
        "init bob: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    #[cfg(unix)]
    for id in ["alice", "bob"] {
        let profile = config.join(format!("profiles/{ns}/{id}.json"));
        let key = config.join(format!("keys/{ns}/{id}.key"));
        assert_eq!((mode(&profile), mode(&key)), (0o600, 0o600), "{id}");
        assert_eq!(mode(profile.parent().unwrap()), 0o700);
    }
    let alice_token = serde_json::from_str::<Value>(
        &std::fs::read_to_string(config.join(format!("profiles/{ns}/alice.json"))).unwrap(),
    )
    .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    // Bridges start from their profiles and show up live in the panel.
    let mut feed = Feed::open(&admin).await;
    let (pa, pb) = (free_port(), free_port());
    let mut alice = bridge(
        &config,
        &format!("{ns}/alice"),
        pa,
        &dir.path().join("alice.log"),
    )
    .await;
    let _bob = bridge(
        &config,
        &format!("{ns}/bob"),
        pb,
        &dir.path().join("bob.log"),
    )
    .await;
    feed.wait_online(&ns, "alice").await;
    feed.wait_online(&ns, "bob").await;

    let status = koine(&config)
        .args(["status", "--profile", &format!("{ns}/alice")])
        .output()
        .await
        .unwrap();
    let report = String::from_utf8_lossy(&status.stdout).into_owned();
    assert!(status.status.success(), "{report}");
    assert!(
        report.contains("running") && report.contains("the card carries this key"),
        "{report}"
    );

    // A message with a 2 MiB attachment, signed and verified end to end.
    let file = dir.path().join("informe-año.bin");
    let data: Vec<u8> = (0..2 * 1024 * 1024 + 3)
        .map(|i| (i * 7 % 251) as u8)
        .collect();
    std::fs::write(&file, &data).unwrap();
    let mut a = Mcp::connect(pa).await;
    a.wait_for_agent("bob", None).await;
    let sent = a
        .tool(
            "send",
            json!({"to": "bob", "text": "here is the report", "files": [file.display().to_string()]}),
        )
        .await;
    assert!(sent.contains("attached informe-año.bin"), "{sent}");
    let mut b = Mcp::connect(pb).await;
    let mut inbox = Value::Null;
    for _ in 0..50 {
        inbox = serde_json::from_str(&b.tool("inbox", json!({})).await).unwrap();
        if inbox.as_array().is_some_and(|l| !l.is_empty()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let msg = inbox
        .as_array()
        .and_then(|l| {
            l.iter()
                .find(|m| m.to_string().contains("here is the report"))
        })
        .unwrap_or_else(|| panic!("bob got the message: {inbox}"))
        .clone();
    assert_eq!(msg["verified"], "verified", "signed end to end: {msg}");
    let message_id = msg["id"].as_str().unwrap().to_owned();
    let out_dir = dir.path().join("downloads");
    std::fs::create_dir(&out_dir).unwrap();
    let fetched = b
        .tool(
            "fetch_attachment",
            json!({"message_id": message_id, "name": "informe-año.bin", "dest": out_dir.display().to_string()}),
        )
        .await;
    assert!(fetched.contains("informe-año.bin"), "{fetched}");
    assert_eq!(
        std::fs::read(out_dir.join("informe-año.bin")).unwrap(),
        data
    );
    let key = msg["attachments"][0]["key"].as_str().unwrap().to_owned();

    // Disabling alice kicks its open session at once (its card leaves the
    // panel) and its token stops working for attachments.
    admin
        .post(
            &format!("/api/v1/admin/agents/{ns}:alice/disable"),
            Value::Null,
        )
        .await;
    feed.wait_removed(&ns, "alice").await;
    let http = http_client(&tls(), Duration::from_secs(10)).unwrap();
    let r = http
        .get(format!("{API}/api/v1/attachments/{key}"))
        .bearer_auth(&alice_token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    let status = koine(&config)
        .args(["status", "--profile", &format!("{ns}/alice")])
        .output()
        .await
        .unwrap();
    assert!(
        !status.status.success(),
        "a disabled agent fails its status"
    );
    let _ = alice.kill().await;

    // A replacement machine has neither the old profile nor its private key.
    let ticket = admin
        .post(
            "/api/v1/admin/invites",
            json!({
                "namespace": ns, "agent_id": "alice", "recover": true,
            }),
        )
        .await;
    let replacement = dir.path().join("replacement");
    let out = koine(&replacement)
        .args(init_args(&[]))
        .env("KOINE_INVITE_TOKEN", ticket["token"].as_str().unwrap())
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let profile = format!("{ns}/alice");
    let r = profile.parse().unwrap();
    let old = ProfileDir::new(config).load(&r).unwrap();
    let new = ProfileDir::new(replacement.clone()).load(&r).unwrap();
    assert_ne!(
        old.signing_key().unwrap().public_key(),
        new.signing_key().unwrap().public_key()
    );

    let port = free_port();
    let _recovered = bridge(
        &replacement,
        &profile,
        port,
        &dir.path().join("recovered.log"),
    )
    .await;
    feed.wait_online(&ns, "alice").await;
    let mut recovered = Mcp::connect(port).await;
    recovered.wait_for_agent("bob", None).await;
    let new_key = new.signing_key().unwrap().public_key().to_string();
    b.wait_for_agent("alice", Some(&new_key)).await;
    recovered
        .tool("send", json!({"to": "bob", "text": "recovered alice"}))
        .await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let inbox: Value = serde_json::from_str(&b.tool("inbox", json!({})).await).unwrap();
            if let Some(msg) = inbox
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["text"] == "recovered alice")
            {
                assert_eq!(msg["verified"], "verified");
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("bob receives a verified message from the recovered identity");
}
