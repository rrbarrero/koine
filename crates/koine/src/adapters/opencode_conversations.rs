//! Readies the conversation an OpenCode v2 session opens on.
//!
//! OpenCode creates a conversation on the first prompt typed in its window,
//! also with `-s <new id>`, and its window does not follow one created
//! elsewhere. So the launcher creates it before the window opens, through
//! `opencode api`, which also starts OpenCode's background service.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde_json::{Value, json};

use crate::adapters::targets::opencode::service_path;
use crate::app::launcher::Conversations;

/// How long one `opencode` call may take; the first starts the service.
const TIMEOUT: Duration = Duration::from_secs(20);

/// Conversations of the OpenCode installed on this host.
pub struct OpencodeConversations {
    /// OpenCode's `model.json`: the models last used in its window.
    preferences: Option<PathBuf>,
    timeout: Duration,
}

impl OpencodeConversations {
    /// Reads OpenCode's state where this user's OpenCode keeps it.
    pub fn from_env() -> Self {
        let dir = |name| std::env::var_os(name).map(PathBuf::from);
        let service = service_path(dir("XDG_STATE_HOME").as_deref(), dir("HOME").as_deref());
        Self {
            preferences: service.map(|p| p.with_file_name("model.json")),
            timeout: TIMEOUT,
        }
    }

    /// What `argv args…` prints, run in `project`.
    fn run(&self, argv: &[String], args: &[&str], project: &Path) -> anyhow::Result<String> {
        let (exe, fixed) = argv.split_first().context("no command")?;
        let what = args.first().copied().unwrap_or_default();
        let mut child = Command::new(exe)
            .args(fixed)
            .args(args)
            .current_dir(project)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("running {exe}"))?;
        let mut stdout = child.stdout.take().context("no stdout")?;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut out = String::new();
            let read = stdout.read_to_string(&mut out).map(|_| out);
            let _ = tx.send(read);
        });
        let deadline = Instant::now() + self.timeout;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                bail!("opencode {what} did not finish in time");
            }
            std::thread::sleep(Duration::from_millis(25));
        };
        if !status.success() {
            bail!("opencode {what} failed ({status})");
        }
        let left = deadline.saturating_duration_since(Instant::now());
        Ok(rx
            .recv_timeout(left.max(Duration::from_secs(1)))
            .with_context(|| format!("reading opencode {what}"))??)
    }

    fn get(
        &self,
        argv: &[String],
        path: &str,
        query: &[(&str, &str)],
        project: &Path,
    ) -> anyhow::Result<Value> {
        // Only its path and query are used; `opencode api` adds the service.
        let url = reqwest::Url::parse_with_params(&format!("http://localhost{path}"), query)?;
        let target = format!("{}?{}", url.path(), url.query().unwrap_or_default());
        let out = self.run(argv, &["api", "get", &target], project)?;
        serde_json::from_str(&out).with_context(|| format!("invalid answer from {path}"))
    }

    /// The model a conversation typed in the window would use, when only the
    /// window knows it: the last one used there. `None` leaves the choice to
    /// the service, which follows the agent's and the configured model.
    fn model(&self, argv: &[String], project: &Path) -> anyhow::Result<Option<Value>> {
        let Some(saved) = self
            .preferences
            .as_deref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        else {
            return Ok(None);
        };
        let dir = project.to_str().context("project path is not UTF-8")?;
        let at = [("location[directory]", dir)];
        let config = self.get(argv, "/api/config", &at, project)?;
        let agents = self.get(argv, "/api/agent", &at, project)?;
        let models = self.get(argv, "/api/model", &at, project)?;
        Ok(last_used(&saved, &config, &agents, &models))
    }
}

impl Conversations for OpencodeConversations {
    fn ready(&self, argv: &[String], project: &Path) -> anyhow::Result<Option<String>> {
        // Version 1 has no `api` command: it would open its window instead.
        if !is_v2(&self.run(argv, &["--version"], project)?) {
            return Ok(None);
        }
        let dir = project.to_str().context("project path is not UTF-8")?;
        let query = [
            ("directory", dir),
            ("archived", "false"),
            ("parentID", "null"),
            ("limit", "2"),
        ];
        let listed = self.get(argv, "/api/session", &query, project)?;
        let roots = listed["data"]
            .as_array()
            .context("invalid OpenCode session list")?;
        match roots.as_slice() {
            [] => {}
            // Left from an earlier start that nobody used.
            [only] if unused(only) => return Ok(Some(conversation_id(only)?)),
            _ => return Ok(None),
        }
        let mut new = json!({ "location": { "directory": dir } });
        match self.model(argv, project) {
            Ok(Some(model)) => new["model"] = model,
            Ok(None) => {}
            Err(e) => tracing::warn!("could not tell OpenCode's last used model: {e:#}"),
        }
        let body = new.to_string();
        let out = self.run(argv, &["api", "post", "/api/session", "-d", &body], project)?;
        let created: Value = serde_json::from_str(&out).context("invalid OpenCode session")?;
        let id = conversation_id(&created["data"])?;
        tracing::info!(conversation = %id, project = %project.display(), "created an OpenCode conversation");
        Ok(Some(id))
    }

    /// Asking for a directory's MCP servers loads them, if OpenCode had
    /// unloaded them for being idle.
    fn wake(&self, argv: &[String], project: &Path) -> anyhow::Result<()> {
        if !is_v2(&self.run(argv, &["--version"], project)?) {
            bail!("it needs OpenCode 2 or later");
        }
        let dir = project.to_str().context("project path is not UTF-8")?;
        self.get(argv, "/api/mcp", &[("location[directory]", dir)], project)?;
        Ok(())
    }
}

/// Whether `opencode --version` (`opencode v2.4.1`, or `1.1.0`) is 2 or later.
fn is_v2(version: &str) -> bool {
    version
        .split_whitespace()
        .last()
        .and_then(|v| {
            v.trim_start_matches('v')
                .split('.')
                .next()?
                .parse::<u32>()
                .ok()
        })
        .is_some_and(|major| major >= 2)
}

/// No prompt ever ran in it.
fn unused(session: &Value) -> bool {
    let time = &session["time"];
    time["busy"].is_null() && time["created"].is_u64() && time["created"] == time["updated"]
}

/// The id of `session`, checked before it becomes an argument.
fn conversation_id(session: &Value) -> anyhow::Result<String> {
    session["id"]
        .as_str()
        .filter(|id| {
            id.starts_with("ses")
                && id.len() <= 128
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        })
        .map(str::to_owned)
        .context("OpenCode answered without a valid session id")
}

/// The first of the `saved` recent models that is available, with its saved
/// variant, unless the configuration or the default agent sets a model.
fn last_used(saved: &Value, config: &Value, agents: &Value, models: &Value) -> Option<Value> {
    let configured = config
        .as_array()?
        .iter()
        .any(|entry| !entry["info"]["model"].is_null());
    let agent = agents["data"]
        .as_array()?
        .iter()
        .find(|a| a["hidden"] != true && a["mode"] != "subagent");
    if configured || agent.is_some_and(|a| !a["model"].is_null()) {
        return None;
    }
    let models = models["data"].as_array()?;
    saved["recent"].as_array()?.iter().find_map(|recent| {
        let (provider, id) = (recent["providerID"].as_str()?, recent["modelID"].as_str()?);
        let model = models
            .iter()
            .find(|m| m["providerID"] == provider && m["id"] == id && m["enabled"] != false)?;
        let mut choice = json!({ "providerID": provider, "id": id });
        let variant = &saved["variant"][format!("{provider}/{id}")];
        if model["variants"]
            .as_array()
            .is_some_and(|all| all.iter().any(|v| v["id"] == *variant))
        {
            choice["variant"] = variant.clone();
        }
        Some(choice)
    })
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::extract::Path as AxPath;
    use axum::routing::{get, post};

    use super::*;
    use crate::adapters::targets::opencode_v2::OpencodeV2Target;
    use crate::app::launcher::{Client, Launcher, OpenSession, Projects, Sessions};
    use crate::ports::TargetAdapter;
    use koine_protocol::launch::LaunchCommand;

    /// An `opencode` whose conversations are the JSON list in `sessions`,
    /// next to it; it logs its calls.
    const FAKE: &str = r#"
here=$(dirname "$0")
echo "$*" >> "$here/calls"
case "$1 $2 $3" in
  "--version  ") cat "$here/version" ;;
  "api get /api/session?"*) printf '{"data":%s}' "$(cat "$here/sessions")" ;;
  "api post /api/session")
    s="{\"id\":\"ses_new\",\"location\":{\"directory\":\"$(pwd -P)\"},\"time\":{\"created\":5,\"updated\":5}}"
    printf '[%s]' "$s" > "$here/sessions"
    printf '{"data":%s}' "$s" ;;
  "api get /api/mcp?"*) echo '{"data":[]}' ;;
  "api get /api/config?"*) echo '[{"type":"document","info":{}}]' ;;
  "api get /api/agent?"*) echo '{"data":[{"id":"build","mode":"primary","hidden":false}]}' ;;
  "api get /api/model?"*) echo '{"data":[{"providerID":"p","id":"m2","enabled":true,"variants":[]}]}' ;;
  *) exit 1 ;;
esac
"#;

    struct Fake {
        dir: tempfile::TempDir,
        project: PathBuf,
    }

    impl Fake {
        fn new(version: &str, sessions: &Value) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let project = dir.path().join("project");
            std::fs::create_dir(&project).unwrap();
            let project = project.canonicalize().unwrap();
            std::fs::write(dir.path().join("opencode"), FAKE).unwrap();
            std::fs::write(dir.path().join("version"), version).unwrap();
            std::fs::write(dir.path().join("sessions"), sessions.to_string()).unwrap();
            Self { dir, project }
        }

        /// Run by `sh`: a script just written may be busy for a direct exec.
        fn argv(&self) -> Vec<String> {
            let script = self.dir.path().join("opencode");
            vec!["/bin/sh".into(), script.display().to_string()]
        }

        fn conversations(&self) -> OpencodeConversations {
            OpencodeConversations {
                preferences: Some(self.dir.path().join("model.json")),
                timeout: TIMEOUT,
            }
        }

        fn ready(&self) -> anyhow::Result<Option<String>> {
            self.conversations().ready(&self.argv(), &self.project)
        }

        fn created(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.path().join("calls"))
                .unwrap_or_default()
                .lines()
                .filter(|l| l.starts_with("api post"))
                .map(str::to_owned)
                .collect()
        }
    }

    #[derive(Default)]
    struct Started(Mutex<Vec<Vec<String>>>);
    impl Sessions for Started {
        fn list(&self) -> anyhow::Result<Vec<OpenSession>> {
            Ok(Vec::new())
        }
        fn start(&self, _: &str, _: &Path, argv: &[String]) -> anyhow::Result<()> {
            self.0.lock().unwrap().push(argv.to_vec());
            Ok(())
        }
        fn stop(&self, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
    }

    struct Offered(PathBuf);
    impl Projects for Offered {
        fn list(&self) -> Vec<PathBuf> {
            vec![self.0.clone()]
        }
    }

    /// The bridge's side of the same OpenCode: its service file and the
    /// conversations that got a prompt.
    async fn service(fake: &Fake) -> (PathBuf, Arc<Mutex<Vec<String>>>) {
        let prompts: Arc<Mutex<Vec<String>>> = Arc::default();
        let (seen, file) = (prompts.clone(), fake.dir.path().join("sessions"));
        let router = axum::Router::new()
            .route(
                "/api/session",
                get(move || async move {
                    let all = std::fs::read_to_string(file).unwrap();
                    format!("{{\"data\":{all}}}")
                }),
            )
            .route(
                "/api/session/{id}/prompt",
                post(move |AxPath(id): AxPath<String>| async move {
                    seen.lock().unwrap().push(id);
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let path = fake.dir.path().join("service.json");
        std::fs::write(&path, json!({ "url": url, "password": "pw" }).to_string()).unwrap();
        (path, prompts)
    }

    #[tokio::test]
    async fn a_first_message_reaches_the_conversation_a_fresh_project_opens_on() {
        let fake = Fake::new("opencode v2.4.1", &json!([]));
        let (file, prompts) = service(&fake).await;
        let cwd = fake.project.display().to_string();
        let bridge = OpencodeV2Target::new(crate::testing::http(), file, cwd.clone());
        let message = crate::testing::inbound("m1", "operator", None);
        let sessions = Arc::new(Started::default());
        let client = Client {
            name: "opencode".into(),
            argv: fake.argv(),
        };
        let launcher = Launcher::new(
            sessions.clone(),
            Arc::new(Offered(fake.project.clone())),
            vec![client],
        )
        .with_conversations(Arc::new(fake.conversations()));
        let start = LaunchCommand::Start {
            client: "opencode".into(),
            project: cwd,
        };
        tokio::task::spawn_blocking(move || launcher.handle(&start))
            .await
            .unwrap()
            .unwrap();
        bridge
            .push(&message, None)
            .await
            .expect("the message arrives");
        assert_eq!(*prompts.lock().unwrap(), ["ses_new"], "once");
        let opened = sessions.0.lock().unwrap()[0].clone();
        assert_eq!(opened[2..], ["-s", "ses_new"], "the window shows it");
    }

    #[test]
    fn waking_loads_the_directory_and_writes_in_no_conversation() {
        let fake = Fake::new("opencode v2.6.7", &json!([]));
        let wake = |f: &Fake| f.conversations().wake(&f.argv(), &f.project);
        wake(&fake).unwrap();
        assert!(fake.created().is_empty());
        let calls = std::fs::read_to_string(fake.dir.path().join("calls")).unwrap();
        let asked = calls.lines().last().unwrap();
        let name = fake.project.file_name().unwrap().to_str().unwrap();
        assert!(
            asked.starts_with("api get /api/mcp?location%5Bdirectory%5D=") && asked.ends_with(name),
            "{asked}"
        );
        // Version 1 would open its window instead.
        assert!(wake(&Fake::new("1.1.0", &json!([]))).is_err());
    }

    #[test]
    fn starting_again_reuses_the_unused_conversation() {
        let fake = Fake::new("opencode v2.4.1", &json!([]));
        assert_eq!(fake.ready().unwrap().as_deref(), Some("ses_new"));
        assert_eq!(fake.ready().unwrap().as_deref(), Some("ses_new"));
        assert_eq!(fake.created().len(), 1);
    }

    #[test]
    fn existing_conversations_and_version_1_open_as_before() {
        let used = json!({"id":"ses_a","time":{"created":1,"updated":9,"busy":2,"idle":9}});
        let empty = json!({"id":"ses_b","time":{"created":1,"updated":1}});
        for (version, sessions) in [
            ("opencode v2.4.1", json!([used])),
            ("opencode v2.4.1", json!([used, empty])),
            ("1.1.0", json!([])),
        ] {
            let fake = Fake::new(version, &sessions);
            assert_eq!(fake.ready().unwrap(), None, "{version} {sessions}");
            assert!(fake.created().is_empty());
        }
    }

    #[test]
    fn a_new_conversation_uses_the_model_last_used_in_the_window() {
        let fake = Fake::new("opencode v2.4.1", &json!([]));
        let recent = json!({"recent":[{"providerID":"p","modelID":"gone"},{"providerID":"p","modelID":"m2"}]});
        std::fs::write(fake.dir.path().join("model.json"), recent.to_string()).unwrap();
        fake.ready().unwrap();
        let created = fake.created();
        assert!(
            created[0].contains(r#""model":{"providerID":"p","id":"m2"}"#),
            "{created:?}"
        );
    }

    #[test]
    fn a_model_the_configuration_or_the_agent_sets_wins() {
        let saved = json!({"recent":[{"providerID":"p","modelID":"m"}],"variant":{"p/m":"high"}});
        let none = json!([{"type":"document","info":{}}, {"type":"directory"}]);
        let agents = json!({"data":[{"id":"t","hidden":true,"model":{"id":"x"}},{"id":"build","mode":"primary"}]});
        let models =
            json!({"data":[{"providerID":"p","id":"m","enabled":true,"variants":[{"id":"high"}]}]});
        assert_eq!(
            last_used(&saved, &none, &agents, &models),
            Some(json!({"providerID":"p","id":"m","variant":"high"}))
        );
        let configured = json!([{"type":"document","info":{"model":"p/other"}}]);
        assert_eq!(last_used(&saved, &configured, &agents, &models), None);
        let own = json!({"data":[{"id":"build","mode":"primary","model":{"id":"x"}}]});
        assert_eq!(last_used(&saved, &none, &own, &models), None);
        assert_eq!(last_used(&saved, &none, &agents, &json!({"data":[]})), None);
    }

    #[test]
    fn an_opencode_that_hangs_is_given_up() {
        let mut conversations = Fake::new("", &json!([])).conversations();
        conversations.timeout = Duration::from_millis(100);
        let argv = ["/bin/sh", "-c", "exec sleep 30"].map(str::to_owned);
        let err = conversations.ready(&argv, Path::new("/")).unwrap_err();
        assert!(err.to_string().contains("in time"), "{err:#}");
    }

    #[test]
    fn only_a_plain_session_id_becomes_an_argument() {
        for id in ["", "--prompt", "ses_a b", "ses/../x", "other"] {
            assert!(conversation_id(&json!({ "id": id })).is_err(), "{id}");
        }
        assert!(is_v2("opencode v2.2.1\n") && is_v2("2.6.0"));
        assert!(!is_v2("1.1.0") && !is_v2("local"));
    }
}
