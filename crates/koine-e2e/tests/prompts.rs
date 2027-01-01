//! What an agent can be left waiting for, whole: a pretend Antigravity in a
//! real tmux, opened by a real launcher, with a real bridge, its hooks and
//! koined. The operator answers through the API, as the panel and the app do.
//! It is the README's "How an agent can be left waiting, and what koine
//! does", for a session opened from koine.
//!
//! Needs the dev stack, tmux and python3 (`make test-prompts`, part of
//! `make test-e2e`). It uses a tmux server and a home of its own, and stops
//! and starts the dev stack's koined.
#![cfg(unix)]

#[allow(dead_code)]
mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use koine::adapters::tls::{client_config, http_client, install_crypto_provider};
use serde_json::{Value, json};

// API and KOINED_CONTAINER, from where the stack is (build.rs).
include!(concat!(env!("OUT_DIR"), "/stack.rs"));
/// Seconds the operator has for a prompt in this test.
const PROMPT_TIMEOUT: u64 = 20;

fn ca() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/.dev-certs/ca.pem")
}

struct Admin {
    http: reqwest::Client,
    cookie: String,
    csrf: String,
}

impl Admin {
    async fn login() -> Self {
        install_crypto_provider();
        let tls: Arc<rustls::ClientConfig> = client_config(Some(&ca())).unwrap();
        let http = http_client(&tls, Duration::from_secs(30)).unwrap();
        let (cookie, csrf) = common::admin_session(&http, API).await;
        Self { http, cookie, csrf }
    }

    async fn call(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Value {
        let mut request = self
            .http
            .request(method, format!("{API}/api/v1/{path}"))
            .header("cookie", &self.cookie)
            .header("x-koine-csrf", &self.csrf);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let r = request.send().await.unwrap();
        assert!(r.status().is_success(), "{path}: {}", r.status());
        r.json().await.unwrap_or(Value::Null)
    }

    async fn get(&self, path: &str) -> Value {
        self.call(reqwest::Method::GET, path, None).await
    }

    async fn post(&self, path: &str, body: Value) -> Value {
        self.call(reqwest::Method::POST, path, Some(body)).await
    }
}

/// Looks again until `look` finds something.
async fn until<T>(what: &str, seconds: u64, mut look: impl AsyncFnMut() -> Option<T>) -> T {
    let end = tokio::time::Instant::now() + Duration::from_secs(seconds);
    loop {
        if let Some(found) = look().await {
            return found;
        }
        assert!(
            tokio::time::Instant::now() < end,
            "not in {seconds} s: {what}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// A machine of its own: home, tmux server and launcher.
struct Host {
    dir: tempfile::TempDir,
    launcher: Option<std::process::Child>,
}

impl Host {
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(name)
    }

    fn command(&self, program: &Path) -> Command {
        let koine = common::koine_bin();
        let path = format!(
            "{}:{}:{}",
            self.path("bin").display(),
            koine.canonicalize().unwrap().parent().unwrap().display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let mut c = Command::new(program);
        c.env("HOME", self.path("home"))
            .env("PATH", path)
            .env("KOINE_CONFIG_DIR", self.path("config"))
            .env("KOINE_STATE_DIR", self.path("state"))
            .env("KOINE_PROMPT_TIMEOUT", PROMPT_TIMEOUT.to_string())
            .env("KOINE_NO_QUOTA", "true")
            // As a service has it.
            .env("LC_ALL", "C")
            // A default server of its own.
            .env("TMUX_TMPDIR", self.path("tmux"))
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .stdin(Stdio::null());
        c
    }

    fn koine(&self) -> Command {
        self.command(&common::koine_bin())
    }

    fn launch(&mut self) {
        let log = std::fs::File::options()
            .create(true)
            .append(true)
            .open(self.path("launcher.log"))
            .unwrap();
        let root = self.path("projects");
        let mut c = self.koine();
        c.args(["launcher", "--terminal", "control", "--refresh-secs", "5"])
            .arg("--root")
            .arg(root)
            .stdout(Stdio::null())
            .stderr(log);
        self.launcher = Some(c.spawn().unwrap());
    }

    fn stop_launcher(&mut self) {
        if let Some(mut child) = self.launcher.take() {
            let pid = child.id().to_string();
            let _ = Command::new("kill").arg(&pid).status();
            let _ = child.wait();
        }
    }
}

impl Host {
    /// What is left of a test that failed: its folder stays, and here go
    /// the end of each log and what each terminal shows.
    fn tell(&mut self) {
        self.dir.disable_cleanup(true);
        eprintln!("\nfailed; its folder is {}", self.path("").display());
        let mut logs = vec![self.path("launcher.log")];
        let hooks = self.path("state/logs/hooks/antigravity.log");
        for project in std::fs::read_dir(self.path("projects"))
            .into_iter()
            .flatten()
        {
            let project = project.unwrap().path();
            logs.push(project.join(".do/bridge.log"));
            let left = std::fs::read_dir(project.join(".do"));
            let left: Vec<_> = left
                .into_iter()
                .flatten()
                .map(|f| f.unwrap().file_name())
                .collect();
            eprintln!("{}: {left:?}", project.display());
        }
        logs.push(hooks);
        for log in logs {
            let text = std::fs::read_to_string(&log).unwrap_or_else(|e| e.to_string());
            let lines: Vec<&str> = text.lines().collect();
            eprintln!("--- {}", log.display());
            for line in &lines[lines.len().saturating_sub(40)..] {
                eprintln!("{line}");
            }
        }
        let tmux = |args: &[&str]| {
            let out = self.command(Path::new("tmux")).args(args).output();
            out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .unwrap_or_default()
        };
        let format = "#{pane_id} #{session_name} #{@koine-answers} #{session_attached}";
        for pane in tmux(&["list-panes", "-a", "-F", format]).lines() {
            eprintln!("--- pane {pane} (id, session, mark, attached)");
            let id = pane.split(' ').next().unwrap_or_default();
            eprintln!("{}", tmux(&["capture-pane", "-p", "-t", id]).trim_end());
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.tell();
        }
        self.stop_launcher();
        let _ = self
            .command(Path::new("tmux"))
            .arg("kill-server")
            .stderr(Stdio::null())
            .status();
    }
}

/// An agent in its session.
struct Session<'a> {
    admin: &'a Admin,
    project: PathBuf,
    agent: String,
    next: u32,
}

impl Session<'_> {
    /// Has the client make a call; [`Self::ended`] says what became of it.
    fn call(&mut self, tool: &str, command: &str, how: &[&str]) -> u32 {
        self.next += 1;
        let mut job = json!({"id": format!("t{}", self.next), "tool": tool, "command": command});
        for flag in how {
            job[*flag] = json!(true);
        }
        let path = self.project.join(format!(".do/{}", self.next));
        std::fs::write(path.with_extension("new"), job.to_string()).unwrap();
        std::fs::rename(path.with_extension("new"), path.with_extension("job")).unwrap();
        self.next
    }

    fn result(&self, call: u32) -> Option<Value> {
        let path = self.project.join(format!(".do/{call}.out"));
        let text = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&text).ok()
    }

    async fn ended(&self, call: u32, seconds: u64) -> Value {
        until("the call ends", seconds, async || self.result(call)).await
    }

    fn made(&self, file: &str) -> bool {
        self.project.join(file).exists()
    }

    async fn mine(&self, path: &str, list: &str) -> Vec<Value> {
        let body = self.admin.get(path).await;
        let all = if list.is_empty() { &body } else { &body[list] };
        let all = all.as_array().unwrap().iter();
        all.filter(|v| v["agent"] == self.agent.as_str())
            .cloned()
            .collect()
    }

    /// The request for `command`, once it reaches the operator.
    async fn request(&self, command: &str, seconds: u64) -> String {
        until(&format!("a request for {command}"), seconds, async || {
            let all = self.mine("admin/approvals", "").await;
            let one = all.iter().find(|r| r["summary"] == command)?;
            Some(one["id"].as_str().unwrap().to_owned())
        })
        .await
    }

    async fn answer(&self, id: &str, approved: bool, reason: Option<&str>) {
        let body = json!({"approved": approved, "reason": reason});
        self.admin
            .post(&format!("admin/approvals/{id}"), body)
            .await;
    }

    /// What the agent wrote to the operator and the operator to it.
    async fn said(&self) -> String {
        let path = format!("admin/conversations/{}", self.agent);
        self.admin.get(&path).await["messages"].to_string()
    }

    async fn waiting(&self, kind: &str) -> Option<Value> {
        let all = self.mine("admin/waiting?hidden=true", "waiting").await;
        all.into_iter().find(|w| w["kind"] == kind)
    }
}

fn tool_exists(name: &str, arg: &str) -> bool {
    let probe = Command::new(name).arg(arg).output();
    probe.is_ok_and(|o| o.status.success())
}

/// A host enrolled in a namespace of its own, with a pretend Antigravity.
async fn host(admin: &Admin, projects: &[&str]) -> Host {
    let host = Host {
        dir: tempfile::tempdir().unwrap(),
        launcher: None,
    };
    for dir in ["home/.gemini/antigravity-cli", "bin", "tmux", "state"] {
        std::fs::create_dir_all(host.path(dir)).unwrap();
    }
    let private = std::fs::Permissions::from_mode(0o700);
    std::fs::set_permissions(host.path("tmux"), private).unwrap();
    for project in projects {
        let root = host.path("projects").join(project);
        std::fs::create_dir_all(root.join(".do")).unwrap();
        let git = Command::new("git").args(["init", "-q"]).arg(&root).status();
        assert!(git.unwrap().success());
    }
    // Named `agy` also for `ps`: python directly, not through env.
    let python = Command::new("python3")
        .args(["-c", "import sys; print(sys.executable)"])
        .output()
        .unwrap();
    let python = String::from_utf8(python.stdout).unwrap();
    let agy = host.path("bin/agy");
    let text = include_str!("common/pretend_agy.py");
    std::fs::write(&agy, format!("#!{}\n{text}", python.trim())).unwrap();
    std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Its rules let these through, so its own prompt is the first to ask.
    let rules = json!({"permissions": {"allow": ["command(touch)", "command(mkdir)"]}});
    let settings = host.path("home/.gemini/antigravity-cli/settings.json");
    std::fs::write(settings, rules.to_string()).unwrap();

    let ns = format!("e2e-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    admin.post("admin/namespaces", json!({"name": ns})).await;
    let invite = admin.post("admin/invites", json!({"namespace": ns})).await;
    let token = invite["token"].as_str().unwrap();
    for (name, mut command) in [
        ("init", {
            let mut c = host.koine();
            c.env("KOINE_INVITE_TOKEN", token)
                .args(["init", "--name", "host", "--url", API, "--ca-cert"])
                .arg(ca());
            c
        }),
        ("configure", {
            let mut c = host.koine();
            c.args(["configure", "--target", "antigravity", "--approvals-hook"]);
            c
        }),
    ] {
        let out = command.output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{name}: {said}");
    }
    host
}

/// Opens `project` from the panel and has the operator manage its agent.
async fn open<'a>(admin: &'a Admin, host: &Host, project: &str) -> Session<'a> {
    let root = host.path("projects").join(project);
    let path = root.display().to_string();
    let launcher = until("the launcher offers the project", 40, async || {
        let all = admin.get("admin/launchers").await;
        let all = all.as_array().unwrap().clone();
        let mine = |l: &&Value| {
            let offered = l["projects"].as_array();
            offered.is_some_and(|p| p.iter().any(|p| p == path.as_str()))
        };
        let one = all.iter().find(mine)?;
        Some(one["id"].as_str().unwrap().to_owned())
    })
    .await;
    let sessions = format!("admin/launchers/{launcher}/sessions");
    let what = json!({"client": "antigravity", "project": path});
    admin.post(&sessions, what).await;
    let ns = launcher.split(':').next().unwrap().to_owned();
    let part = format!("-antigravity-{project}");
    let agent = until("its agent is connected", 40, async || {
        let agents = admin.get("admin/agents").await;
        let agents = agents.as_array().unwrap().clone();
        let id = agents.iter().find_map(|a| {
            let id = a["id"].as_str()?;
            (id.starts_with(&format!("{ns}:")) && id.contains(&part)).then(|| id.to_owned())
        })?;
        // The request for its management needs the agent's card too.
        root.join(".do/bridge.pid").exists().then_some(id)
    })
    .await;
    let managed = json!({"managed": true, "conversation": null});
    let path = format!("admin/approval-management/{agent}");
    admin.call(reqwest::Method::PUT, &path, Some(managed)).await;
    // The operator's key reaches the bridge with its card.
    tokio::time::sleep(Duration::from_secs(6)).await;
    Session {
        admin,
        project: root,
        agent,
        next: 0,
    }
}

fn koined(action: &str) {
    let done = Command::new("docker")
        .args([action, KOINED_CONTAINER])
        .stdout(Stdio::null())
        .status();
    assert!(
        done.unwrap().success(),
        "docker {action} {KOINED_CONTAINER}"
    );
}

fn step(name: &str) {
    eprintln!("  {name}");
}

#[tokio::test]
#[ignore = "needs the dev stack, tmux and python3 (make test-prompts)"]
async fn no_prompt_is_left_where_the_operator_cannot_answer_it() {
    assert!(
        tool_exists("tmux", "-V") && tool_exists("python3", "-V"),
        "this test needs tmux and python3"
    );
    let admin = Admin::login().await;
    let mut host = host(&admin, &["shop", "other"]).await;
    host.launch();
    let mut other = open(&admin, &host, "other").await;
    let mut s = open(&admin, &host, "shop").await;

    step("the bridge is killed with a prompt open: nothing hangs, and it is told");
    let cut = other.call("run_command", "touch cut", &["asks"]);
    other.request("touch cut", 20).await;
    let pid = std::fs::read_to_string(other.project.join(".do/bridge.pid")).unwrap();
    assert!(
        Command::new("kill")
            .args(["-9", &pid])
            .status()
            .unwrap()
            .success()
    );
    let killed = tokio::time::Instant::now();

    step("a prompt is answered Yes");
    let yes = s.call("run_command", "touch yes", &["asks"]);
    let id = s.request("touch yes", 20).await;
    assert!(s.result(yes).is_none() && !s.made("yes"), "it waits");
    s.answer(&id, true, None).await;
    assert_eq!(s.ended(yes, 15).await["chosen"], "ran");
    assert!(s.made("yes"));

    step("another is answered No, and the reason reaches the agent");
    let no = s.call("run_command", "touch no", &["asks"]);
    let id = s.request("touch no", 20).await;
    s.answer(&id, false, Some("use the mirror")).await;
    assert_eq!(s.ended(no, 15).await["chosen"], "No, cancel");
    assert!(!s.made("no"));
    // It waits for the bridge to have told that it is a prompt.
    until("the reason is written", 10, async || {
        let said = s.said().await;
        said.contains("Reason: use the mirror").then_some(())
    })
    .await;

    step("nobody answers: it is not run, and it is listed");
    let late = s.call("run_command", "touch late", &["asks"]);
    let id = s.request("touch late", 20).await;
    let out = s.ended(late, PROMPT_TIMEOUT + 20).await;
    assert_eq!(out["chosen"], "No, cancel");
    assert!(!s.made("late"));
    until("it is listed as not run", 10, async || {
        let list = s.mine("admin/confirmations/unanswered", "unanswered").await;
        list.iter()
            .any(|c| c["id"] == id.as_str() && c["not_run"] == true)
            .then_some(())
    })
    .await;

    step("approved in the panel, it asks again: answered without a second request");
    let twice = "touch twice; echo";
    let call = s.call("run_command", twice, &["asks"]);
    let id = s.request(twice, 20).await;
    s.answer(&id, true, None).await;
    let out = s.ended(call, 20).await;
    assert_eq!(out["hook"]["decision"], "auto_approve");
    assert_eq!(out["chosen"], "ran");
    assert!(s.made("twice"));
    assert!(s.mine("admin/approvals", "").await.is_empty());

    step("a question becomes a message");
    let question = s.call("ask_question", "Red or blue?", &[]);
    let out = s.ended(question, 20).await;
    assert_eq!(out["hook"]["decision"], "deny", "{out}");
    until("the question is in the chat", 10, async || {
        s.said().await.contains("Red or blue?").then_some(())
    })
    .await;

    step("a menu it does not know is told, and is answered in the terminal");
    let menu = s.call("run_command", "touch menu", &["menu"]);
    let wait = until("the operator hears of it", 45, async || {
        s.waiting("terminal").await.filter(|w| w["quiet"] == false)
    })
    .await;
    assert_eq!(wait["command"], "touch menu");
    let launchers = admin.get("admin/launchers").await;
    let (launcher, session) = launchers
        .as_array()
        .unwrap()
        .iter()
        .find_map(|l| {
            let open = l["sessions"].as_array()?;
            let path = s.project.display().to_string();
            let of = open.iter().find(|o| o["project"] == path.as_str())?;
            Some((
                l["id"].as_str()?.to_owned(),
                of["name"].as_str()?.to_owned(),
            ))
        })
        .expect("its session");
    let keys = format!("admin/launchers/{launcher}/sessions/{session}/keys");
    admin
        .post(&keys, json!({"input": [{"key": "enter"}]}))
        .await;
    s.ended(menu, 15).await;
    assert!(s.made("menu"));
    until("the notice goes", 15, async || {
        s.waiting("terminal").await.is_none().then_some(())
    })
    .await;

    step("the launcher restarts with a prompt open");
    let restart = s.call("run_command", "touch restart", &["asks"]);
    let id = s.request("touch restart", 20).await;
    host.stop_launcher();
    s.answer(&id, true, None).await;
    assert_eq!(s.ended(restart, 15).await["chosen"], "ran");
    host.launch();

    step("koined stops with a prompt open, and comes back");
    koined("stop");
    let away = s.call("run_command", "touch away", &["asks"]);
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert!(s.result(away).is_none(), "it waits");
    koined("start");
    until("koined is back", 60, async || {
        let ready = Command::new("docker")
            .args([
                "inspect",
                "-f",
                "{{.State.Health.Status}}",
                KOINED_CONTAINER,
            ])
            .output()
            .unwrap();
        String::from_utf8_lossy(&ready.stdout)
            .contains("healthy")
            .then_some(())
    })
    .await;
    let admin = Admin::login().await;
    s.admin = &admin;
    other.admin = &admin;
    let id = s.request("touch away", 100).await;
    s.answer(&id, true, None).await;
    assert_eq!(s.ended(away, 15).await["chosen"], "ran");

    step("koine stopped in the other session: the operator is told");
    // Two minutes from when it was noticed, whatever koined did meanwhile:
    // it restarted, and forgets the cards of agents gone for 4 s here.
    until("the operator hears of it", 200, async || {
        other.waiting("stopped").await
    })
    .await;
    assert!(other.result(cut).is_none() && !other.made("cut"));
    eprintln!(
        "  done {} s after it was killed",
        killed.elapsed().as_secs()
    );
    // Somebody opens its terminal and says No; from there on nothing asks.
    let launchers = admin.get("admin/launchers").await;
    let path = other.project.display().to_string();
    let (launcher, session) = launchers
        .as_array()
        .unwrap()
        .iter()
        .find_map(|l| {
            let of = (l["sessions"].as_array()?.iter()).find(|o| o["project"] == path.as_str())?;
            Some((
                l["id"].as_str()?.to_owned(),
                of["name"].as_str()?.to_owned(),
            ))
        })
        .expect("its session");
    let keys = format!("admin/launchers/{launcher}/sessions/{session}/keys");
    let no = json!({"input": [{"key": "down"}, {"key": "down"}, {"key": "enter"}]});
    admin.post(&keys, no).await;
    assert_eq!(other.ended(cut, 15).await["chosen"], "No, cancel");
    let gone = other.call("run_command", "rm -r nothing", &[]);
    let out = other.ended(gone, 20).await;
    assert_eq!(out["hook"]["decision"], "deny", "{out}");
    assert!(out["hook"]["reason"].as_str().unwrap().contains("NOT run"));

    step("its notice is put away, and its session closed from there");
    let wait = other.waiting("stopped").await.expect("still stopped");
    let id = wait["id"].as_str().unwrap();
    admin
        .post(&format!("admin/waiting/{id}/hide"), json!({}))
        .await;
    let wait = other.waiting("stopped").await.expect("hidden, not gone");
    assert_eq!(wait["hidden"], true);
    let open = &wait["session"];
    assert_eq!(
        (&open["launcher"], &open["name"]),
        (&json!(launcher), &json!(session))
    );
    let close = format!("admin/launchers/{launcher}/sessions/{session}");
    admin.call(reqwest::Method::DELETE, &close, None).await;
    until("the notice goes with the session", 40, async || {
        other.waiting("stopped").await.is_none().then_some(())
    })
    .await;
}
