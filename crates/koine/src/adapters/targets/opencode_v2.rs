//! OpenCode v2: pushes through its authenticated local background service.
//! The service file (`{url, password}`) is reloaded on every operation,
//! because a service restart can rotate both port and password.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use async_trait::async_trait;
use koine_protocol::AgentKind;
use reqwest::{Client, RequestBuilder, Url};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{http_failure, opencode_v1, render};
use crate::ports::{Delivered, Inbound, PushError, TargetAdapter, ToolSet};

/// Contents of the OpenCode v2 service state file.
#[derive(Deserialize)]
pub struct Service {
    url: String,
    password: String,
}

impl Service {
    /// Reads and validates the service file.
    pub async fn load(path: &Path) -> anyhow::Result<Self> {
        let bytes = tokio::fs::read(path)
            .await
            .context("cannot read OpenCode v2 service state")?;
        let service: Self =
            serde_json::from_slice(&bytes).context("invalid OpenCode v2 service state")?;
        service.validate()?;
        Ok(service)
    }

    /// Only `http://127.0.0.1[:port]` or `http://[::1][:port]`, without
    /// credentials, path, query or fragment, and with a password.
    fn validate(&self) -> anyhow::Result<()> {
        let url = Url::parse(&self.url).context("invalid OpenCode v2 service URL")?;
        if url.scheme() != "http"
            || !matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
            || self.password.is_empty()
        {
            bail!("OpenCode v2 service must use an authenticated loopback HTTP endpoint");
        }
        Ok(())
    }

    /// An authenticated request to `/{segments…}?{query}` on the service.
    /// Each segment is one opaque path segment, never URL syntax.
    pub(crate) fn authed(
        &self,
        http: &Client,
        method: reqwest::Method,
        segments: &[&str],
        query: &[(&str, &str)],
    ) -> anyhow::Result<RequestBuilder> {
        let mut url = Url::parse(&self.url)?;
        url.path_segments_mut()
            .map_err(|()| anyhow::anyhow!("invalid service URL"))?
            .clear()
            .extend(segments);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        Ok(http
            .request(method, url)
            .basic_auth("opencode", Some(&self.password)))
    }

    /// Whether `session` can be bound again in `cwd`: it still exists, is a
    /// root session, is not archived and works in `cwd`. `Ok(false)` when
    /// the service says no; errors when it cannot tell.
    async fn restorable(&self, http: &Client, session: &str, cwd: &str) -> anyhow::Result<bool> {
        let response = self
            .authed(
                http,
                reqwest::Method::GET,
                &["api", "session", session],
                &[],
            )?
            .send()
            .await?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(false);
        }
        let info: Value = response.error_for_status()?.json().await?;
        let info = &info["data"];
        Ok(info["id"].as_str() == Some(session)
            && info["parentID"].is_null()
            && info["time"]["archived"].is_null()
            && info["location"]["directory"].as_str() == Some(cwd))
    }

    pub(crate) async fn latest(&self, http: &Client, cwd: &str) -> anyhow::Result<String> {
        let mut url = Url::parse(&format!("{}/api/session", self.url.trim_end_matches('/')))?;
        url.query_pairs_mut().extend_pairs([
            ("directory", cwd),
            ("archived", "false"),
            ("parentID", "null"),
            ("limit", "100"),
        ]);
        let response: Value = http
            .get(url)
            .basic_auth("opencode", Some(&self.password))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        select_session(&response, cwd).map_err(anyhow::Error::msg)
    }

    fn prompt(&self, http: &Client, session: &str, text: String) -> anyhow::Result<RequestBuilder> {
        // Session ids are opaque path segments, never URL syntax.
        let mut url = Url::parse(&self.url)?;
        url.path_segments_mut()
            .map_err(|()| anyhow::anyhow!("invalid service URL"))?
            .clear()
            .extend(["api", "session", session, "prompt"]);
        Ok(http
            .post(url)
            .basic_auth("opencode", Some(&self.password))
            .json(&json!({ "text": text })))
    }
}

/// The session of `cwd` messages go to when none is bound: its only live
/// root session, or else its only running one. With several and no single
/// running one there is no safe guess: the message waits until the agent's
/// next koine tool call binds its own session.
fn select_session(response: &Value, cwd: &str) -> Result<String, String> {
    let roots: Vec<&Value> = response["data"]
        .as_array()
        .map(|all| {
            all.iter()
                .filter(|s| {
                    s["location"]["directory"].as_str() == Some(cwd)
                        && s["parentID"].is_null()
                        && s["time"]["archived"].is_null()
                        && s["id"].is_string()
                })
                .collect()
        })
        .unwrap_or_default();
    // Running: its last execution started after the previous one ended.
    let running: Vec<&Value> = roots
        .iter()
        .copied()
        .filter(|s| {
            let time = &s["time"];
            time["busy"].as_u64().unwrap_or(0) > time["idle"].as_u64().unwrap_or(0)
        })
        .collect();
    let id = |s: &Value| s["id"].as_str().unwrap_or_default().to_owned();
    match (roots.as_slice(), running.as_slice()) {
        ([only], _) | (_, [only]) => Ok(id(only)),
        ([], _) => Err(format!("no OpenCode v2 root session in {cwd}")),
        (all, _) => Err(format!(
            "{} OpenCode sessions in {cwd} and not exactly one running: messages wait until \
             the agent's next koine tool call binds its session (or bind_session with its id)",
            all.len()
        )),
    }
}

/// The last session an agent bound in a directory, kept in koine's state
/// directory so a restarted bridge can deliver again before the agent's
/// next koine call.
#[derive(Debug, Clone)]
pub struct SessionMemory {
    path: PathBuf,
}

#[derive(serde::Serialize, Deserialize)]
struct Remembered {
    session: String,
    cwd: String,
}

impl SessionMemory {
    /// Memory of agent `agent` working in `cwd`, under `state_dir`.
    pub fn new(state_dir: &Path, agent: &str, cwd: &str) -> Self {
        use sha2::Digest;
        let hash = sha2::Sha256::digest(format!("{agent}\n{cwd}"));
        Self {
            path: state_dir
                .join("opencode")
                .join("sessions")
                .join(format!("{}.json", &hex::encode(hash)[..16])),
        }
    }

    /// The remembered session, if it was bound in `cwd`.
    fn load(&self, cwd: &str) -> Option<String> {
        let bytes = std::fs::read(&self.path).ok()?;
        let saved: Remembered = serde_json::from_slice(&bytes).ok()?;
        (saved.cwd == cwd
            && saved.session.starts_with("ses")
            && saved.session.len() <= 128
            && !saved.session.contains(['/', '?', '#']))
        .then_some(saved.session)
    }

    /// Remembers `session` for `cwd` (private file, replaced atomically).
    fn save(&self, cwd: &str, session: &str) -> anyhow::Result<()> {
        use std::io::Write;
        #[cfg(unix)]
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

        let dir = self.path.parent().context("session memory path")?;
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        builder.mode(0o700);
        builder.create(dir)?;
        let tmp = self.path.with_extension("json.tmp");
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(&tmp)?;
        file.write_all(&serde_json::to_vec(&Remembered {
            session: session.to_owned(),
            cwd: cwd.to_owned(),
        })?)?;
        file.sync_all()?;
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    fn forget(&self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// OpenCode v2 target.
#[derive(Debug, Clone)]
pub struct OpencodeV2Target {
    http: Client,
    service_file: PathBuf,
    cwd: String,
    memory: Option<SessionMemory>,
}

impl OpencodeV2Target {
    /// Target reading the service state from `service_file`.
    pub fn new(http: Client, service_file: PathBuf, cwd: String) -> Self {
        Self {
            http,
            service_file,
            cwd,
            memory: None,
        }
    }

    /// Remembers bound sessions in `memory` and tries them first after a
    /// restart.
    #[must_use]
    pub fn with_memory(mut self, memory: Option<SessionMemory>) -> Self {
        self.memory = memory;
        self
    }

    /// The session to deliver into when none is bound: the remembered one
    /// while OpenCode confirms it can still be used, else the only root (or
    /// only running) session of the directory.
    async fn discover(&self, service: &Service) -> anyhow::Result<String> {
        if let Some(memory) = &self.memory
            && let Some(session) = memory.load(&self.cwd)
        {
            if service.restorable(&self.http, &session, &self.cwd).await? {
                return Ok(session);
            }
            tracing::info!(%session, "remembered OpenCode session is gone, forgetting it");
            memory.forget();
        }
        service.latest(&self.http, &self.cwd).await
    }
}

#[async_trait]
impl TargetAdapter for OpencodeV2Target {
    fn kind(&self) -> AgentKind {
        AgentKind::Opencode
    }

    fn supports_direct_push(&self) -> bool {
        true
    }

    fn exposes_tools(&self) -> ToolSet {
        ToolSet {
            bind_session: true,
            ..ToolSet::default()
        }
    }

    fn caller_session(&self, meta: &Map<String, Value>, hint: Option<&str>) -> Option<String> {
        opencode_v1::caller_session(meta, hint)
    }

    async fn infer_session(&self) -> anyhow::Result<String> {
        self.discover(&Service::load(&self.service_file).await?)
            .await
    }

    fn session_bound(&self, session: &str) {
        if let Some(memory) = &self.memory
            && let Err(e) = memory.save(&self.cwd, session)
        {
            tracing::warn!("could not remember the OpenCode session: {e:#}");
        }
    }

    async fn push(&self, msg: &Inbound, session: Option<&str>) -> Result<Delivered, PushError> {
        let transient = |e: anyhow::Error| PushError::Transient(format!("{e:#}"));
        let service = Service::load(&self.service_file).await.map_err(transient)?;
        let (session, discovered) = match session {
            Some(s) => (s.to_owned(), false),
            None => (self.discover(&service).await.map_err(transient)?, true),
        };
        let resp = service
            .prompt(&self.http, &session, render(msg))
            .map_err(transient)?
            .send()
            .await
            .map_err(|e| PushError::Transient(format!("OpenCode v2 service unreachable: {e}")))?;
        let status = resp.status();
        if !status.is_success() {
            let detail = resp.text().await.unwrap_or_default();
            return Err(http_failure("OpenCode", status.as_u16(), &detail));
        }
        // A session found here is bound, so session_status shows it.
        Ok(Delivered {
            session: Some(session),
            discovered,
        })
    }

    fn instructions(&self) -> &'static str {
        "Incoming messages appear as user messages starting with [koine]. Your session is bound \
         automatically from your koine tool calls; until then messages go to the only session (or \
         the only running one) in this directory, and wait if there are several. If a message \
         seems missing, call session_status to see the bound session, pending messages and any \
         push error, and bind_session (no argument) to bind your own session."
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{inbound, mock_http};

    async fn service_file(dir: &Path, url: &str, password: &str) -> PathBuf {
        let path = dir.join("service.json");
        tokio::fs::write(
            &path,
            json!({ "url": url, "password": password }).to_string(),
        )
        .await
        .unwrap();
        path
    }

    #[tokio::test]
    async fn reloads_service_port_and_password_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = service_file(dir.path(), "http://127.0.0.1:40001", "old").await;
        let first = Service::load(&path).await.unwrap();
        service_file(dir.path(), "http://127.0.0.1:40002", "new").await;
        let second = Service::load(&path).await.unwrap();
        assert_ne!(first.url, second.url);
        assert_ne!(first.password, second.password);
    }

    #[test]
    fn rejects_non_loopback_and_url_credentials() {
        for url in [
            "http://example.org",
            "https://127.0.0.1",
            "http://user@127.0.0.1",
            "http://127.0.0.1/?token=x",
            "http://127.0.0.1/path",
            "http://10.0.0.1:4096",
        ] {
            let s = Service {
                url: url.into(),
                password: "private".into(),
            };
            assert!(s.validate().is_err(), "{url}");
        }
        let empty = Service {
            url: "http://127.0.0.1:1".into(),
            password: String::new(),
        };
        assert!(empty.validate().is_err());
        let ok = Service {
            url: "http://127.0.0.1:49374".into(),
            password: "private".into(),
        };
        assert!(ok.validate().is_ok());
    }

    #[test]
    fn picks_the_only_root_or_the_only_running_one_and_never_guesses() {
        let others = json!([
            {"id":"other", "location":{"directory":"/other"}, "time":{"updated":999}},
            {"id":"child", "parentID":"parent", "location":{"directory":"/w"}, "time":{"updated":999}},
            {"id":"archived", "location":{"directory":"/w"}, "time":{"updated":999,"archived":1}}
        ]);
        let with = |sessions: Value| {
            let mut all = others.as_array().unwrap().clone();
            all.extend(sessions.as_array().unwrap().iter().cloned());
            json!({ "data": all })
        };
        let idle = json!({"id":"idle", "location":{"directory":"/w"}, "time":{"updated":100,"busy":1,"idle":2}});
        let busy = json!({"id":"busy", "location":{"directory":"/w"}, "time":{"updated":50,"busy":3,"idle":2}});
        let fresh = json!({"id":"fresh", "location":{"directory":"/w"}, "time":{"updated":300}});
        // The only root session, even idle.
        assert_eq!(
            select_session(&with(json!([idle])), "/w").as_deref(),
            Ok("idle")
        );
        // Several: the only running one.
        assert_eq!(
            select_session(&with(json!([idle, busy])), "/w").as_deref(),
            Ok("busy")
        );
        // Several and none running: no guess, even for the most recent.
        let err = select_session(&with(json!([idle, fresh])), "/w").unwrap_err();
        assert!(
            err.contains("2 OpenCode sessions") && err.contains("bind"),
            "{err}"
        );
        assert!(select_session(&with(json!([])), "/w").is_err());
    }

    /// A fake OpenCode v2 service: `sessions` answer `GET /api/session/{id}`
    /// and the directory listing; prompts are recorded.
    async fn fake_service(sessions: Vec<Value>) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
        use axum::extract::Path as AxPath;
        use axum::http::StatusCode;
        use axum::response::IntoResponse;
        use axum::routing::{get, post};

        let sessions = Arc::new(sessions);
        let prompts: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        let listed = sessions.clone();
        let one = sessions.clone();
        let seen = prompts.clone();
        let router = axum::Router::new()
            .route(
                "/api/session",
                get(move || {
                    let listed = listed.clone();
                    async move { axum::Json(json!({ "data": *listed })) }
                }),
            )
            .route(
                "/api/session/{id}",
                get(move |AxPath(id): AxPath<String>| {
                    let one = one.clone();
                    async move {
                        match one.iter().find(|s| s["id"] == id.as_str()) {
                            Some(s) => axum::Json(json!({ "data": s })).into_response(),
                            None => StatusCode::NOT_FOUND.into_response(),
                        }
                    }
                }),
            )
            .route(
                "/api/session/{id}/prompt",
                post(move |AxPath(id): AxPath<String>| {
                    let seen = seen.clone();
                    async move {
                        seen.lock().unwrap().push(id);
                        StatusCode::OK
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (url, prompts)
    }

    fn root(id: &str, dir: &str) -> Value {
        json!({"id": id, "location": {"directory": dir}, "time": {"busy": 1, "idle": 2}})
    }

    use std::sync::Arc;

    async fn target_with_memory(dir: &Path, url: &str) -> (OpencodeV2Target, SessionMemory) {
        let path = service_file(dir, url, "pw").await;
        let memory = SessionMemory::new(&dir.join("state"), "ns:agent", "/w");
        let target = OpencodeV2Target::new(crate::testing::http(), path, "/w".into())
            .with_memory(Some(memory.clone()));
        (target, memory)
    }

    #[test]
    fn the_memory_is_private_per_agent_and_directory() {
        let dir = tempfile::tempdir().unwrap();
        let memory = SessionMemory::new(dir.path(), "ns:agent", "/w");
        assert_eq!(memory.load("/w"), None);
        memory.save("/w", "ses_a").unwrap();
        assert_eq!(memory.load("/w").as_deref(), Some("ses_a"));
        assert_eq!(memory.load("/other"), None, "bound in another directory");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&memory.path), 0o600);
            assert_eq!(mode(memory.path.parent().unwrap()), 0o700);
        }
        let other_agent = SessionMemory::new(dir.path(), "ns:other", "/w");
        let other_dir = SessionMemory::new(dir.path(), "ns:agent", "/x");
        assert_ne!(memory.path, other_agent.path);
        assert_ne!(memory.path, other_dir.path);
        // A tampered file is ignored.
        std::fs::write(&memory.path, r#"{"session":"../x","cwd":"/w"}"#).unwrap();
        assert_eq!(memory.load("/w"), None);
    }

    #[tokio::test]
    async fn after_a_restart_the_remembered_session_gets_the_message() {
        // Three root sessions and none running: no guess without memory.
        let (url, prompts) = fake_service(vec![
            root("ses_a", "/w"),
            root("ses_b", "/w"),
            root("ses_c", "/w"),
        ])
        .await;
        let dir = tempfile::tempdir().unwrap();
        let (target, _) = target_with_memory(dir.path(), &url).await;
        let err = target
            .push(&inbound("m1", "alice", None), None)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("3 OpenCode sessions"), "{err}");

        // The agent's koine call bound ses_b before the restart.
        target.session_bound("ses_b");
        let (restarted, _) = target_with_memory(dir.path(), &url).await;
        let delivered = restarted
            .push(&inbound("m2", "alice", None), None)
            .await
            .unwrap();
        assert_eq!(
            (delivered.session.as_deref(), delivered.discovered),
            (Some("ses_b"), true)
        );
        assert_eq!(*prompts.lock().unwrap(), ["ses_b"]);
        assert_eq!(restarted.infer_session().await.unwrap(), "ses_b");
    }

    #[tokio::test]
    async fn a_remembered_session_that_moved_on_is_forgotten_not_guessed() {
        let mut archived = root("ses_archived", "/w");
        archived["time"]["archived"] = json!(5);
        let mut child = root("ses_child", "/w");
        child["parentID"] = json!("ses_a");
        let sessions = vec![
            root("ses_a", "/w"),
            root("ses_b", "/w"),
            archived,
            child,
            root("ses_elsewhere", "/other"),
        ];
        let (url, prompts) = fake_service(sessions).await;
        for gone in ["ses_archived", "ses_child", "ses_elsewhere", "ses_deleted"] {
            let dir = tempfile::tempdir().unwrap();
            let (target, memory) = target_with_memory(dir.path(), &url).await;
            memory.save("/w", gone).unwrap();
            let err = target
                .push(&inbound("m", "alice", None), None)
                .await
                .unwrap_err();
            assert!(
                err.to_string().contains("2 OpenCode sessions"),
                "{gone}: {err}"
            );
            assert_eq!(memory.load("/w"), None, "{gone} forgotten");
        }
        assert!(prompts.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn without_memory_the_old_rule_still_applies() {
        let (url, prompts) = fake_service(vec![root("ses_only", "/w")]).await;
        let dir = tempfile::tempdir().unwrap();
        let path = service_file(dir.path(), &url, "pw").await;
        let target = OpencodeV2Target::new(crate::testing::http(), path, "/w".into());
        target.session_bound("ses_ignored");
        let delivered = target
            .push(&inbound("m", "alice", None), None)
            .await
            .unwrap();
        assert_eq!(delivered.session.as_deref(), Some("ses_only"));
        assert_eq!(*prompts.lock().unwrap(), ["ses_only"]);
    }

    #[tokio::test]
    async fn push_authenticates_and_posts_text() {
        let (url, requests) = mock_http(vec![200]).await;
        let dir = tempfile::tempdir().unwrap();
        let path = service_file(dir.path(), &url, "test-password").await;
        let t = OpencodeV2Target::new(crate::testing::http(), path, "/w".into());
        let delivered = t
            .push(&inbound("m1", "alice", None), Some("ses_test"))
            .await
            .unwrap();
        assert_eq!(delivered.session.as_deref(), Some("ses_test"));
        let req = requests.lock().unwrap()[0].clone();
        assert!(
            req.starts_with("POST /api/session/ses_test/prompt HTTP/1.1"),
            "{req}"
        );
        assert!(req.to_lowercase().contains("authorization: basic "));
        let body: Value = serde_json::from_str(req.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert!(
            body["text"]
                .as_str()
                .unwrap()
                .starts_with("[koine] Message from alice")
        );
    }
}
