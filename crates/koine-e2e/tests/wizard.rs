//! The smoke test, with the real `koine` binary against the dev stack:
//! machine invitation from the Admin API → `koine init` (token file `0600`,
//! then stdin; a `0644` file is refused) → `koine bridge --project` creates
//! each project's agent → the agents appear live in the panel feed →
//! message with an attachment over MCP → a lost profile is re-created with
//! a new signing key → disabling the sender revokes its token.
//!
//! ```sh
//! make test-e2e
//! ```

mod common;

use common::koine_bin;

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

// API, from where the stack is (build.rs).
include!(concat!(env!("OUT_DIR"), "/stack.rs"));

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn ca() -> PathBuf {
    root().join("deploy/.dev-certs/ca.pem")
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
        let (cookie, csrf) = common::admin_session(&http, API).await;
        Self { http, cookie, csrf }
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

    async fn get(&self, path: &str) -> Value {
        let r = self
            .http
            .get(format!("{API}{path}"))
            .header("cookie", &self.cookie)
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "{path}: {}", r.status());
        r.json().await.unwrap()
    }

    /// `POST` that may fail: its status and body.
    async fn try_post(&self, path: &str, body: Value) -> (reqwest::StatusCode, Value) {
        let r = self
            .http
            .post(format!("{API}{path}"))
            .header("cookie", &self.cookie)
            .header("x-koine-csrf", &self.csrf)
            .json(&body)
            .send()
            .await
            .unwrap();
        (r.status(), r.json().await.unwrap_or(Value::Null))
    }

    async fn delete(&self, path: &str) {
        let r = self
            .http
            .delete(format!("{API}{path}"))
            .header("cookie", &self.cookie)
            .header("x-koine-csrf", &self.csrf)
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "{path}: {}", r.status());
    }

    /// A machine invitation into `ns` for the machine `name`.
    async fn invite(&self, ns: &str, name: &str) -> String {
        let r = self
            .post(
                "/api/v1/admin/invites",
                json!({"namespace": ns, "name": name}),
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

    /// Waits until `ns:id` shows up offline.
    async fn wait_offline(&mut self, ns: &str, id: &str) {
        self.wait(&format!("{ns}:{id} offline"), |_, data| {
            let cards = match data {
                Value::Array(list) => list.clone(),
                card => vec![card.clone()],
            };
            cards
                .iter()
                .any(|c| c["namespace"] == ns && c["id"] == id && c["online"] == false)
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

    /// The whole answer of a tool, with what koine adds to it.
    async fn tool_all(&mut self, name: &str, args: Value) -> String {
        let r = self
            .rpc("tools/call", json!({"name": name, "arguments": args}))
            .await;
        let blocks = r["content"].as_array().unwrap().iter();
        let texts: Vec<&str> = blocks.filter_map(|b| b["text"].as_str()).collect();
        texts.join("\n")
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
        // Not the state of whoever runs the tests.
        .env("KOINE_STATE_DIR", config.with_extension("state"))
        .env_remove("KOINE_INVITE_TOKEN")
        .env("KOINE_LOG", "info")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    c
}

/// A `generic` bridge for the project at `project`, serving MCP on `port`.
async fn bridge(config: &Path, project: &Path, port: u16, log: &Path) -> Child {
    let log = std::fs::File::create(log).unwrap();
    let mut c = koine(config);
    c.current_dir(project)
        .args(["bridge", "--target", "generic", "--project"])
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
    panic!("bridge in {} never listened", project.display());
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn an_enrolled_machine_brings_each_project_online_without_invitations() {
    let admin = Admin::login().await;
    let ns = unique("machine");
    admin
        .post("/api/v1/admin/namespaces", json!({"name": ns}))
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let config = tmp.path().join("config");
    let home = tmp.path().join("home");

    // One invitation for the whole machine.
    let invite = admin
        .post("/api/v1/admin/invites", json!({"namespace": ns}))
        .await;
    let init = koine(&config)
        .env("HOME", &home)
        .env("KOINE_INVITE_TOKEN", invite["token"].as_str().unwrap())
        .args(["init", "--name", "e2e", "--url", API, "--ca-cert"])
        .arg(ca())
        .output()
        .await
        .unwrap();
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );

    // Two projects with the same directory name, no invitation each.
    let bridge = |parent: &str, run: u32| {
        let root = tmp.path().join(parent).join("app");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        let log = std::fs::File::create(tmp.path().join(format!("{parent}-{run}.log"))).unwrap();
        koine(&config)
            .env("HOME", &home)
            .current_dir(&root)
            .args(["bridge", "--target", "codex", "--project"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap()
    };
    let mut bridges = Vec::new();
    let mut ids = Vec::new();
    for parent in ["first", "second"] {
        let root = tmp.path().join(parent).join("app");
        bridges.push(bridge(parent, 1));
        let id = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                if let Some(r) = ProfileDir::new(config.clone())
                    .project_binding(Target::Codex, &project_root(&root).unwrap())
                    .unwrap()
                {
                    return r.agent_id.to_string();
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{parent}: the bridge never created its agent"));
        assert!(id.starts_with("e2e-codex-app"), "{id}");
        Feed::open(&admin).await.wait_online(&ns, &id).await;
        ids.push(id);
    }
    assert_ne!(ids[0], ids[1]);

    let agents = admin
        .http
        .get(format!("{API}/api/v1/admin/agents"))
        .header("cookie", &admin.cookie)
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    for id in &ids {
        let agent = agents
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == format!("{ns}:{id}"))
            .unwrap_or_else(|| panic!("{id} enrolled: {agents}"));
        assert_eq!(agent["machine"], "e2e");
    }

    // An administrator disables and deletes one project's agent; the next
    // bridge there creates it again, with a new token and key.
    let mut feed = Feed::open(&admin).await;
    admin
        .post(
            &format!("/api/v1/admin/agents/{ns}:{}/disable", ids[0]),
            Value::Null,
        )
        .await;
    feed.wait_removed(&ns, &ids[0]).await;
    bridges[0].kill().await.unwrap();
    admin
        .delete(&format!("/api/v1/admin/agents/{ns}:{}", ids[0]))
        .await;
    bridges[0] = bridge("first", 2);
    Feed::open(&admin).await.wait_online(&ns, &ids[0]).await;

    // Disabling the machine takes its agents off the bus, once the
    // administrator names the connected ones.
    let mut feed = Feed::open(&admin).await;
    let connected: Vec<String> = ids.iter().map(|id| format!("{ns}:{id}")).collect();
    admin
        .post(
            &format!("/api/v1/admin/machines/{ns}:e2e/disable"),
            json!({ "disconnect": connected }),
        )
        .await;
    for id in &ids {
        feed.wait_removed(&ns, id).await;
    }
}

/// The agent a `--project` bridge created in `root`.
async fn agent_of(config: &Path, root: &Path) -> String {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(r) = ProfileDir::new(config.to_path_buf())
                .project_binding(Target::Codex, &project_root(root).unwrap())
                .unwrap()
            {
                return r.agent_id.to_string();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the bridge never created its agent")
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn removing_the_old_host_of_a_renamed_machine_keeps_its_connected_agents() {
    let admin = Admin::login().await;
    let ns = unique("machine");
    admin
        .post("/api/v1/admin/namespaces", json!({"name": ns}))
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let config = tmp.path().join("config");
    let home = tmp.path().join("home");
    let invite = admin
        .post("/api/v1/admin/invites", json!({"namespace": ns}))
        .await;
    let init = koine(&config)
        .env("HOME", &home)
        .env("KOINE_INVITE_TOKEN", invite["token"].as_str().unwrap())
        .args(["init", "--name", "e2e", "--url", API, "--ca-cert"])
        .arg(ca())
        .output()
        .await
        .unwrap();
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );

    // The same machine before and after its hostname changed: the bridge
    // reports what `hostname -s` says.
    let bridge = |parent: &str, host: &str| {
        let bin = tmp.path().join(format!("bin-{host}"));
        std::fs::create_dir_all(&bin).unwrap();
        let fake = bin.join("hostname");
        std::fs::write(&fake, format!("#!/bin/sh\necho {host}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let root = tmp.path().join(parent).join("app");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        let log = std::fs::File::create(tmp.path().join(format!("{parent}.log"))).unwrap();
        let child = koine(&config)
            .env("HOME", &home)
            .env("PATH", path)
            .current_dir(&root)
            .args(["bridge", "--target", "codex", "--project"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap();
        (child, root)
    };

    let mut feed = Feed::open(&admin).await;
    let (mut old, old_root) = bridge("old", "e2e-old-host");
    let old_id = agent_of(&config, &old_root).await;
    feed.wait_online(&ns, &old_id).await;
    old.kill().await.unwrap();
    feed.wait_offline(&ns, &old_id).await;
    let (_new, new_root) = bridge("new", "e2e-new-host");
    let new_id = agent_of(&config, &new_root).await;
    feed.wait_online(&ns, &new_id).await;

    // Disabling the machine from the old host would cut the connected
    // agent on the new one: the bus refuses and says which.
    let (status, body) = admin
        .try_post(
            &format!("/api/v1/admin/machines/{ns}:e2e/disable"),
            Value::Null,
        )
        .await;
    assert_eq!(status, reqwest::StatusCode::CONFLICT, "{body}");
    assert_eq!(body["online"].as_array().unwrap().len(), 1, "{body}");
    assert_eq!(body["online"][0]["id"], format!("{ns}:{new_id}"));
    assert_eq!(body["online"][0]["host"], "e2e-new-host");

    // What Remove host does on the old host now: only the agents there go,
    // the machine and the connected agent stay.
    admin
        .post(
            &format!("/api/v1/admin/agents/{ns}:{old_id}/disable"),
            Value::Null,
        )
        .await;
    admin
        .delete(&format!("/api/v1/admin/agents/{ns}:{old_id}"))
        .await;
    let agents = admin.get("/api/v1/admin/agents").await;
    let ids: Vec<&str> = agents
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["namespace"] == ns.as_str())
        .filter_map(|a| a["id"].as_str())
        .collect();
    assert_eq!(ids, [format!("{ns}:{new_id}").as_str()], "{agents}");
    let machines = admin.get("/api/v1/admin/machines").await;
    assert!(
        machines
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == format!("{ns}:e2e") && m["enabled"] == true),
        "{machines}"
    );
    Feed::open(&admin).await.wait_online(&ns, &new_id).await;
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
    let ca = ca();
    let init_args = |extra: &[&str]| -> Vec<String> {
        let mut v: Vec<String> = ["init", "--url", API, "--ca-cert"]
            .map(str::to_owned)
            .to_vec();
        v.push(ca.display().to_string());
        v.extend(extra.iter().map(|s| (*s).to_owned()));
        v
    };
    // Two machines, each with its own configuration and one project.
    let (alice_config, bob_config) = (dir.path().join("alice"), dir.path().join("bob"));
    let project = |name: &str| {
        let root = dir.path().join(name).join("proj");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        root
    };
    let (alice_proj, bob_proj) = (project("alice-work"), project("bob-work"));
    let (alice_id, bob_id) = ("alice-generic-proj", "bob-generic-proj");

    // Alice: a readable token file is refused, then accepted at 0600.
    let alice_invite = admin.invite(&ns, "alice").await;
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
        let out = koine(&alice_config).args(&args).output().await.unwrap();
        assert!(!out.status.success());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("chmod 600"), "{err}");
        chmod(&token_file, 0o600);
    }
    let out = koine(&alice_config).args(&args).output().await.unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "init alice: {stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("--project"), "{stdout}");
    assert!(
        !stdout.contains(&alice_invite) && !stdout.contains("koi_"),
        "no secrets printed"
    );

    // Bob: token through stdin.
    let bob_invite = admin.invite(&ns, "bob").await;
    let mut child = koine(&bob_config)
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
    for (config, name) in [(&alice_config, "alice"), (&bob_config, "bob")] {
        let machine = config.join(format!("machines/{ns}/{name}.json"));
        assert_eq!(mode(&machine), 0o600, "{name}");
        assert_eq!(mode(machine.parent().unwrap()), 0o700);
    }

    // The first bridge in each project creates its agent and shows up live.
    let mut feed = Feed::open(&admin).await;
    let (pa, pb) = (free_port(), free_port());
    let mut alice = bridge(
        &alice_config,
        &alice_proj,
        pa,
        &dir.path().join("alice.log"),
    )
    .await;
    let mut bob = bridge(&bob_config, &bob_proj, pb, &dir.path().join("bob.log")).await;
    feed.wait_online(&ns, alice_id).await;
    feed.wait_online(&ns, bob_id).await;
    #[cfg(unix)]
    for (config, id) in [(&alice_config, alice_id), (&bob_config, bob_id)] {
        let profile = config.join(format!("profiles/{ns}/{id}.json"));
        let key = config.join(format!("keys/{ns}/{id}.key"));
        assert_eq!((mode(&profile), mode(&key)), (0o600, 0o600), "{id}");
    }
    let alice_profile = format!("{ns}/{alice_id}");
    let alice_token = ProfileDir::new(alice_config.clone())
        .load(&alice_profile.parse().unwrap())
        .unwrap()
        .token;

    let status = koine(&alice_config)
        .args(["status", "--profile", &alice_profile])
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
    a.wait_for_agent(bob_id, None).await;
    let sent = a
        .tool(
            "send",
            json!({"to": bob_id, "text": "here is the report", "files": [file.display().to_string()]}),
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

    // The administrator writes to alice from the panel, with a file: alice
    // sees it as from the user, and her reply comes back to the panel.
    let boundary = "koine-e2e-boundary";
    let mut form = format!(
        "--{boundary}\r\ncontent-disposition: form-data; name=\"text\"\r\n\r\nrun the tests\r\n\
         --{boundary}\r\ncontent-disposition: form-data; name=\"file\"; filename=\"plan.txt\"\r\n\r\n"
    )
    .into_bytes();
    form.extend_from_slice(b"step one\r\n");
    form.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let conversation = format!("{API}/api/v1/admin/conversations/{ns}:{alice_id}");
    let r = admin
        .http
        .post(&conversation)
        .header("cookie", &admin.cookie)
        .header("x-koine-csrf", &admin.csrf)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(form)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201, "{}", r.text().await.unwrap());
    let from_panel = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let inbox: Value = serde_json::from_str(&a.tool("inbox", json!({})).await).unwrap();
            if let Some(m) = inbox
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["text"] == "run the tests")
            {
                return m.clone();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("alice receives the panel's message");
    assert_eq!(
        (
            &from_panel["from"],
            &from_panel["from_user"],
            &from_panel["verified"]
        ),
        (&json!("operator"), &json!(true), &json!("verified")),
        "{from_panel}"
    );
    let plan_dir = dir.path().join("plan");
    std::fs::create_dir(&plan_dir).unwrap();
    a.tool(
        "fetch_attachment",
        json!({"message_id": from_panel["id"], "name": "plan.txt", "dest": plan_dir.display().to_string()}),
    )
    .await;
    assert_eq!(
        std::fs::read(plan_dir.join("plan.txt")).unwrap(),
        b"step one"
    );
    let result = dir.path().join("result.txt");
    std::fs::write(&result, "all green").unwrap();
    a.tool(
        "reply",
        json!({"message_id": from_panel["id"], "text": "done", "files": [result.display().to_string()]}),
    )
    .await;
    let reply = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let c: Value = admin
                .http
                .get(&conversation)
                .header("cookie", &admin.cookie)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if let Some(m) = c["messages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["direction"] == "received")
            {
                return m.clone();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the reply reaches the panel");
    assert_eq!(
        (&reply["text"], &reply["verified"]),
        (&json!("done"), &json!(true))
    );
    let file_key = reply["attachments"][0]["key"].as_str().unwrap();
    let r = admin
        .http
        .get(format!("{API}/api/v1/admin/operator/files/{file_key}"))
        .header("cookie", &admin.cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.bytes().await.unwrap().as_ref(), b"all green");

    // A working group: the panel creates it with alice and bob, the
    // bridges see it, alice writes to the group, and the panel writes to
    // every member.
    admin
        .post(
            "/api/v1/admin/groups",
            json!({"namespace": ns, "name": "payments", "description": "Move payments to Stripe"}),
        )
        .await;
    for member in [alice_id, bob_id] {
        let r = admin
            .http
            .put(format!(
                "{API}/api/v1/admin/groups/{ns}:payments/members/{member}"
            ))
            .header("cookie", &admin.cookie)
            .header("x-koine-csrf", &admin.csrf)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 204, "{member}");
    }
    let groups = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let g: Value = serde_json::from_str(&a.tool("list_groups", json!({})).await).unwrap();
            if g[0]["members"].as_array().is_some_and(|m| m.len() == 2) {
                return g;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the bridge sees the group");
    assert_eq!(
        (
            &groups[0]["name"],
            &groups[0]["description"],
            &groups[0]["member"]
        ),
        (
            &json!("payments"),
            &json!("Move payments to Stripe"),
            &json!(true)
        ),
        "{groups}"
    );
    let status: Value = serde_json::from_str(&a.tool("session_status", json!({})).await).unwrap();
    assert_eq!(status["groups"][0]["name"], "payments", "{status}");
    let sent = a
        .tool(
            "broadcast",
            json!({"text": "contract changed", "group": "payments"}),
        )
        .await;
    assert!(
        sent.ends_with(&format!("to group payments: {bob_id}")),
        "{sent}"
    );
    let to_group = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let inbox: Value = serde_json::from_str(&b.tool("inbox", json!({})).await).unwrap();
            if let Some(m) = inbox
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["text"] == "contract changed")
            {
                return m.clone();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("bob receives the group message");
    assert_eq!(
        (&to_group["from"], &to_group["group"], &to_group["verified"]),
        (&json!(alice_id), &json!("payments"), &json!("verified")),
        "{to_group}"
    );
    let boundary = "koine-e2e-group";
    let form = format!(
        "--{boundary}\r\ncontent-disposition: form-data; name=\"text\"\r\n\r\nall: rebase on main\r\n--{boundary}--\r\n"
    );
    let r = admin
        .http
        .post(format!("{API}/api/v1/admin/groups/{ns}:payments/messages"))
        .header("cookie", &admin.cookie)
        .header("x-koine-csrf", &admin.csrf)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(form)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    let sent: Value = r.json().await.unwrap();
    assert_eq!(sent["sent"].as_array().unwrap().len(), 2, "{sent}");
    for (client, who) in [(&mut a, alice_id), (&mut b, bob_id)] {
        let got = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let inbox: Value =
                    serde_json::from_str(&client.tool("inbox", json!({})).await).unwrap();
                if let Some(m) = inbox
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|m| m["text"] == "all: rebase on main")
                {
                    return m.clone();
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{who} receives the panel's group message"));
        assert_eq!(
            (&got["from_user"], &got["group"], &got["verified"]),
            (&json!(true), &json!("payments"), &json!("verified")),
            "{who}: {got}"
        );
    }

    // Bob's machine loses its agent profile: the next bridge gets the same
    // agent back with a new signing key, and alice verifies it.
    let _ = bob.kill().await;
    let bob_dirs = ProfileDir::new(bob_config.clone());
    let bob_ref = format!("{ns}/{bob_id}").parse().unwrap();
    let old_key = bob_dirs
        .load(&bob_ref)
        .unwrap()
        .signing_key()
        .unwrap()
        .public_key();
    std::fs::remove_dir_all(bob_config.join("profiles")).unwrap();
    std::fs::remove_dir_all(bob_config.join("keys")).unwrap();
    std::fs::remove_dir_all(bob_config.join("projects")).unwrap();
    let pb = free_port();
    let _bob = bridge(
        &bob_config,
        &bob_proj,
        pb,
        &dir.path().join("bob-again.log"),
    )
    .await;
    let new_key = bob_dirs
        .load(&bob_ref)
        .unwrap()
        .signing_key()
        .unwrap()
        .public_key();
    assert_ne!(old_key, new_key);
    a.wait_for_agent(bob_id, Some(&new_key.to_string())).await;
    let mut b = Mcp::connect(pb).await;
    b.wait_for_agent(alice_id, None).await;
    b.tool("send", json!({"to": alice_id, "text": "bob is back"}))
        .await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let inbox: Value = serde_json::from_str(&a.tool("inbox", json!({})).await).unwrap();
            if let Some(msg) = inbox
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["text"] == "bob is back")
            {
                assert_eq!(msg["verified"], "verified");
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("alice receives a verified message from the re-created agent");

    // Disabling alice kicks its open session at once (its card leaves the
    // panel) and its token stops working for attachments.
    admin
        .post(
            &format!("/api/v1/admin/agents/{ns}:{alice_id}/disable"),
            Value::Null,
        )
        .await;
    feed.wait_removed(&ns, alice_id).await;
    let http = http_client(&tls(), Duration::from_secs(10)).unwrap();
    let r = http
        .get(format!("{API}/api/v1/attachments/{key}"))
        .bearer_auth(&alice_token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    let status = koine(&alice_config)
        .args(["status", "--profile", &alice_profile])
        .output()
        .await
        .unwrap();
    assert!(
        !status.status.success(),
        "a disabled agent fails its status"
    );
    let _ = alice.kill().await;
}

/// A real bridge proposes a role and a description; nothing changes until
/// the operator approves, the agent is told, and a bridge started again
/// gives the role in its instructions.
#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn a_bridge_proposes_the_operator_approves_and_the_role_outlives_a_restart() {
    let admin = Admin::login().await;
    let ns = unique("roles");
    admin
        .post("/api/v1/admin/namespaces", json!({"name": ns}))
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let config = tmp.path().join("config");
    let project = tmp.path().join("app");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    let invite = admin
        .post("/api/v1/admin/invites", json!({"namespace": ns}))
        .await;
    let init = koine(&config)
        .env("KOINE_INVITE_TOKEN", invite["token"].as_str().unwrap())
        .args(["init", "--name", "e2e", "--url", API, "--ca-cert"])
        .arg(ca())
        .output()
        .await
        .unwrap();
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    let start = async |log: &str| {
        let port = free_port();
        let child = bridge(&config, &project, port, &tmp.path().join(log)).await;
        let mut mcp = Mcp::connect(port).await;
        // The instructions a client gets when it starts.
        let hello = mcp
            .rpc(
                "initialize",
                json!({
                    "protocolVersion": "2025-06-18", "capabilities": {},
                    "clientInfo": {"name": "koine-e2e", "version": "0"},
                }),
            )
            .await;
        let text = hello["instructions"].as_str().unwrap().to_owned();
        (child, Mcp::connect(port).await, text)
    };
    let (mut child, mut mcp, text) = start("first.log").await;
    assert!(!text.contains("Your role"), "{text}");
    assert!(text.contains("propose_changes"), "{text}");
    let status: Value = serde_json::from_str(&mcp.tool("session_status", json!({})).await).unwrap();
    let me = status["agent_id"].as_str().unwrap().to_owned();
    mcp.wait_for_agent(&me, None).await;
    admin
        .post(
            "/api/v1/admin/groups",
            json!({"namespace": ns, "name": "ops", "description": "Old"}),
        )
        .await;

    let proposed = mcp
        .tool(
            "propose_changes",
            json!({
                "reason": "The user said: \"you deploy, and never code\"",
                "changes": [
                    {"kind": "set_role", "agent": me, "role": "Deploys.\nNever codes."},
                    {"kind": "describe_group", "group": "ops", "description": "Production"},
                ],
            }),
        )
        .await;
    let id = serde_json::from_str::<Value>(&proposed).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let all = admin.get("/api/v1/admin/proposals").await;
    let mine = all["open"].as_array().unwrap().iter();
    let mine = mine.clone().find(|p| p["id"] == id.as_str()).unwrap();
    assert_eq!(mine["agent"], format!("{ns}:{me}"));
    let group = format!("{ns}:ops");
    let description = |groups: Value| {
        let list = groups.as_array().unwrap().iter();
        let g = list.clone().find(|g| g["id"] == group.as_str()).unwrap();
        g["description"].clone()
    };
    assert_eq!(description(admin.get("/api/v1/admin/groups").await), "Old");

    admin
        .post(
            &format!("/api/v1/admin/proposals/{id}/approve"),
            json!({"version": mine["version"]}),
        )
        .await;
    let groups = admin.get("/api/v1/admin/groups").await;
    assert_eq!(description(groups), "Production");
    let told = mcp.tool("wait_message", json!({"timeout_secs": 20})).await;
    assert!(told.contains(&id) && told.contains("approved"), "{told}");
    let status = mcp.tool("session_status", json!({})).await;
    assert!(status.contains("Never codes."), "{status}");

    child.kill().await.unwrap();
    let (mut child, mut mcp, text) = start("second.log").await;
    assert!(text.contains("Deploys.\nNever codes."), "{text}");
    let mine = mcp.tool("my_proposals", json!({})).await;
    assert!(mine.contains("approved"), "{mine}");

    // A norm reaches the open session with its next answer, without a
    // message; an undone one is told again without it; and a session that
    // starts has it in its instructions.
    let put = format!("{API}/api/v1/admin/groups/{ns}:ops/members/{me}");
    let member = admin
        .http
        .put(put)
        .header("cookie", &admin.cookie)
        .header("x-koine-csrf", &admin.csrf)
        .send();
    assert!(member.await.unwrap().status().is_success());
    let save = async |text: &str, replaces: Value| {
        let body = json!({"group": format!("{ns}:ops"), "text": text, "replaces": replaces});
        let saved = admin.post("/api/v1/admin/norms", body).await;
        saved["id"].as_str().unwrap().to_owned()
    };
    let first = save("Never deploy on Fridays", Value::Null).await;
    // The groups arrive over MQTT a moment later.
    let mut heard = async |what: &str| {
        for _ in 0..50 {
            let answer = mcp.tool_all("my_proposals", json!({})).await;
            if answer.contains(what) {
                return answer;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        panic!("the session never heard {what:?}");
    };
    let news = heard("- Never deploy on Fridays").await;
    assert!(news.contains("[koine]"), "{news}");
    save("Deploy when you like", json!(first)).await;
    let news = heard("- Deploy when you like").await;
    assert!(
        news.contains("replace the ones before") && !news.contains("Fridays"),
        "{news}"
    );
    child.kill().await.unwrap();
    let (_child, mut mcp, text) = start("third.log").await;
    assert!(text.contains("- Deploy when you like"), "{text}");

    // What a message to the user is for arrives signed: a question waits
    // for them, a note does not, and writing there answers it.
    let peer = format!("{ns}:{me}");
    let chat = format!("/api/v1/admin/conversations/{peer}");
    for (text, kind) in [("Shall I deploy?", "question"), ("Tests running", "note")] {
        let message = json!({"to": "operator", "text": text, "for_user": kind});
        let said = mcp.tool_all("send", message).await;
        assert!(!said.contains("phone rang"), "{said}");
    }
    let arrived = async |text: &str| {
        for _ in 0..50 {
            let all = admin.get(&chat).await["messages"].clone();
            let one = all.as_array().unwrap().iter().find(|m| m["text"] == text);
            if let Some(m) = one {
                return m.clone();
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        panic!("{text:?} never arrived");
    };
    let question = arrived("Shall I deploy?").await;
    assert_eq!(
        (&question["verified"], &question["question"]),
        (&json!(true), &json!(true))
    );
    let note = arrived("Tests running").await;
    assert_eq!(
        (&note["for_user"], &note["question"]),
        (&json!("note"), &json!(false))
    );
    let form = "--x\r\ncontent-disposition: form-data; name=\"text\"\r\n\r\nYes\r\n--x--\r\n";
    let sent = admin
        .http
        .post(format!("{API}{chat}"))
        .header("cookie", &admin.cookie)
        .header("x-koine-csrf", &admin.csrf)
        .header("content-type", "multipart/form-data; boundary=x")
        .body(form)
        .send();
    assert!(sent.await.unwrap().status().is_success());
    assert_eq!(arrived("Shall I deploy?").await["question"], false);
}
