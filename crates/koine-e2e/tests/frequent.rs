//! Sessions opened again in one tap, whole: a real launcher with tmux and a
//! pretend Antigravity, against the dev stack's koined. The operator works
//! through the API, as the panel and the app do: the list names the session
//! by its agent, says it is open, the opening a tap made is closed by what
//! was not there before, and a row taken off comes back when opened again.
//!
//! Needs the dev stack, tmux and python3 (part of `make test-e2e`).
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

/// Opens a session as the panel does, waiting out koined's limit on how
/// many an administrator opens in a short time.
async fn open_session(admin: &Admin, path: &str, what: &Value) {
    for _ in 0..40 {
        let r = admin
            .http
            .post(format!("{API}/api/v1/{path}"))
            .header("cookie", &admin.cookie)
            .header("x-koine-csrf", &admin.csrf)
            .json(what)
            .send()
            .await
            .unwrap();
        if r.status() != reqwest::StatusCode::TOO_MANY_REQUESTS {
            assert!(r.status().is_success(), "{path}: {}", r.status());
            return;
        }
        let wait = r
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok()?.parse().ok())
            .unwrap_or(2);
        tokio::time::sleep(Duration::from_secs(wait)).await;
    }
    panic!("koined kept refusing to open a session");
}

fn step(name: &str) {
    eprintln!("  {name}");
}

fn spot<'a>(list: &'a Value, launcher: &str, project: &str) -> Option<&'a Value> {
    list["spots"]
        .as_array()?
        .iter()
        .find(|s| s["launcher"] == launcher && s["project"] == project)
}

#[tokio::test]
#[ignore = "needs the dev stack, tmux and python3 (make test-e2e)"]
async fn a_session_opened_often_opens_again_in_one_tap_and_a_wrong_one_closes() {
    assert!(
        tool_exists("tmux", "-V") && tool_exists("python3", "-V"),
        "this test needs tmux and python3"
    );
    let admin = Admin::login().await;
    let mut host = host(&admin, &["shop"]).await;
    host.launch();
    let project = host.path("projects").join("shop").display().to_string();
    let launcher = until("the launcher offers the project", 40, async || {
        let all = admin.get("admin/launchers").await;
        all.as_array()?
            .iter()
            .find(|l| {
                l["projects"]
                    .as_array()
                    .is_some_and(|p| p.iter().any(|p| p == project.as_str()))
            })
            .map(|l| l["id"].as_str().unwrap().to_owned())
    })
    .await;
    let sessions_of = async |admin: &Admin| -> Vec<Value> {
        let all = admin.get("admin/launchers").await;
        let l = all
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["id"] == launcher.as_str())
            .cloned();
        l.and_then(|l| l["sessions"].as_array().cloned())
            .unwrap_or_default()
    };
    let path = format!("admin/launchers/{launcher}/sessions");
    let what = json!({"client": "antigravity", "project": project});

    step("opened once, it is listed, open, and named by its agent once it connects");
    open_session(&admin, &path, &what).await;
    let row = until(
        "the row names its agent and says it is open",
        40,
        async || {
            let list = admin.get("admin/launchers/frequent").await;
            let row = spot(&list, &launcher, &project)?.clone();
            (row["session"].is_object() && row["agent"].is_string()).then_some(row)
        },
    )
    .await;
    assert_eq!(row["online"], true);
    assert_eq!(row["client"], "antigravity");
    let agent = row["agent"].as_str().unwrap().to_owned();
    assert!(agent.contains("-antigravity-shop"), "{row}");
    // Its alias, the word koine gives each agent, not the folder.
    let name = row["name"].as_str().unwrap().to_owned();
    assert!(!name.is_empty() && name != "shop", "{row}");
    let first = row["session"]["name"].as_str().unwrap().to_owned();

    step("closed, it stays listed, not open");
    admin
        .call(reqwest::Method::DELETE, &format!("{path}/{first}"), None)
        .await;
    until("no session open", 30, async || {
        let list = admin.get("admin/launchers/frequent").await;
        spot(&list, &launcher, &project)?["session"]
            .is_null()
            .then_some(())
    })
    .await;

    step("a tap opens it again, and Close it closes the one that tap opened");
    // The launcher opens one session per client and folder, so a wrong tap
    // is on a row that is not open; Close it goes by what was there before.
    let before: Vec<String> = sessions_of(&admin)
        .await
        .iter()
        .map(|s| s["name"].as_str().unwrap().to_owned())
        .collect();
    open_session(&admin, &path, &what).await;
    let new = until("the launcher lists the new one", 30, async || {
        sessions_of(&admin)
            .await
            .iter()
            .map(|s| s["name"].as_str().unwrap().to_owned())
            .find(|n| !before.contains(n))
    })
    .await;
    admin
        .call(reqwest::Method::DELETE, &format!("{path}/{new}"), None)
        .await;
    until("nothing open again", 30, async || {
        sessions_of(&admin).await.is_empty().then_some(())
    })
    .await;
    let list = admin.get("admin/launchers/frequent").await;
    assert_eq!(spot(&list, &launcher, &project).unwrap()["opened"], 2);

    step("taken off, it comes back when opened");
    let change =
        json!({"launcher": launcher, "client": "antigravity", "project": project, "hidden": true});
    admin
        .call(
            reqwest::Method::PUT,
            "admin/launchers/frequent",
            Some(change),
        )
        .await;
    let list = admin.get("admin/launchers/frequent").await;
    assert!(spot(&list, &launcher, &project).is_none(), "taken off");
    open_session(&admin, &path, &what).await;
    until("back once opened again", 30, async || {
        let list = admin.get("admin/launchers/frequent").await;
        spot(&list, &launcher, &project).map(|_| ())
    })
    .await;

    step("its launcher stops: the row stays, named, not connected");
    host.stop_launcher();
    until("not connected", 60, async || {
        let list = admin.get("admin/launchers/frequent").await;
        let row = spot(&list, &launcher, &project)?;
        (row["online"] == false && row["name"] == name.as_str()).then_some(())
    })
    .await;
}
