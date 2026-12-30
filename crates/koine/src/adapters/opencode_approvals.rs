//! Tool approvals for OpenCode v2 through its local service.
//!
//! OpenCode publishes `permission.asked` only after its own rules (deny >
//! ask > allow, saved approvals and plugins) resolved to "ask", and waits
//! until someone replies; it never approves by itself. The bridge follows
//! the service's event stream, sends each request of its own session to the
//! panel and answers with the operator's verified decision. Anything else
//! (no decision in time, an error, a request of another session) leaves the
//! native prompt in charge.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, bail};
use async_trait::async_trait;
use futures_util::StreamExt;
use koine_protocol::approval::{MAX_CWD, MAX_IDENTIFIER, MAX_SUMMARY};
use koine_protocol::confirmation::{Left, Why};
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::approval_client::{ApprovalClient, Decision, Review};
use super::targets::opencode_v2::Service;

/// Permission actions sent to the panel in the pilot: shell commands
/// (`shell` since OpenCode 2.4, `bash` before).
pub const DEFAULT_ACTIONS: &[&str] = &["shell", "bash"];
/// Operations of the service's API the watcher relies on. They are marked
/// experimental: without any of them the bridge leaves approvals alone.
pub const REQUIRED_OPERATIONS: &[&str] = &[
    "event.subscribe",
    "permission.request.list",
    "session.get",
    "session.list",
    "session.permission.reply",
];
/// How long the panel has before the native prompt is the only one left.
pub const DEFAULT_WAIT: Duration = Duration::from_secs(300);
/// A request settled this fast (auto-accept, a quick answer in the TUI)
/// never reaches the panel.
pub const DEFAULT_GRACE: Duration = Duration::from_millis(1500);
/// Longest parent chain followed to a root session.
const MAX_DEPTH: usize = 16;
const RETRY: Duration = Duration::from_secs(5);
const ROOTS_CAP: usize = 1024;

// ---------- server-sent events ----------

/// One server-sent event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    /// The `event:` field, when present.
    pub event: Option<String>,
    /// The `data:` lines, joined with newlines.
    pub data: String,
}

/// Incremental `text/event-stream` decoder: chunks may split lines and
/// UTF-8 sequences anywhere.
#[derive(Default)]
pub struct SseDecoder {
    pending: Vec<u8>,
    event: Option<String>,
    data: Vec<String>,
}

impl SseDecoder {
    /// Feeds one chunk; returns the events it completed.
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.pending.extend_from_slice(chunk);
        let mut done = Vec::new();
        while let Some(end) = self.pending.iter().position(|b| *b == b'\n') {
            let mut line: Vec<u8> = self.pending.drain(..=end).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let line = String::from_utf8_lossy(&line);
            if line.is_empty() {
                if !self.data.is_empty() {
                    done.push(SseEvent {
                        event: self.event.take(),
                        data: std::mem::take(&mut self.data).join("\n"),
                    });
                }
                self.event = None;
                continue;
            }
            if line.starts_with(':') {
                continue;
            }
            let (field, value) = line.split_once(':').unwrap_or((&line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "event" => self.event = Some(value.to_owned()),
                "data" => self.data.push(value.to_owned()),
                _ => {}
            }
        }
        done
    }
}

// ---------- OpenCode permission events ----------

/// A pending OpenCode permission request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// Request id (`per_…`).
    pub id: String,
    /// Session that asked (`ses_…`), possibly a child session.
    pub session: String,
    /// Permission action, such as `bash` or `edit`.
    pub action: String,
    /// What the action applies to (commands, paths, URLs).
    pub resources: Vec<String>,
    /// Directory of the request's location.
    pub directory: Option<String>,
}

/// Permission events the bridge acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Permission {
    /// OpenCode is waiting for an answer.
    Asked(Asked),
    /// Someone answered (the TUI, the bridge, a cascade of `reject`).
    Replied {
        /// Request id.
        request: String,
    },
}

fn id_with(value: &Value, prefix: &str) -> Option<String> {
    value
        .as_str()
        .filter(|s| s.starts_with(prefix) && s.len() <= MAX_IDENTIFIER)
        .map(str::to_owned)
}

impl Asked {
    /// A request as listed by the service, in `directory`.
    pub fn from_request(request: &Value, directory: Option<&str>) -> Option<Self> {
        Some(Self {
            id: id_with(&request["id"], "per")?,
            session: id_with(&request["sessionID"], "ses")?,
            action: request["action"]
                .as_str()
                .filter(|a| !a.is_empty() && a.len() <= MAX_IDENTIFIER)?
                .to_owned(),
            resources: request["resources"]
                .as_array()?
                .iter()
                .map(|r| r.as_str().map(str::to_owned))
                .collect::<Option<_>>()?,
            directory: directory.map(str::to_owned),
        })
    }

    /// The text the operator reviews, and whether it had to be cut.
    pub fn summary(&self) -> (String, bool) {
        let text = self.resources.join("\n");
        let cut = text.floor_char_boundary(MAX_SUMMARY);
        (text[..cut].to_owned(), cut < text.len())
    }
}

/// Parses one event of the service's stream; other events are `None`.
pub fn parse_event(data: &str) -> Option<Permission> {
    let event: Value = serde_json::from_str(data).ok()?;
    match event["type"].as_str()? {
        "permission.asked" => {
            Asked::from_request(&event["data"], event["location"]["directory"].as_str())
                .map(Permission::Asked)
        }
        "permission.replied" => Some(Permission::Replied {
            request: id_with(&event["data"]["requestID"], "per")?,
        }),
        _ => None,
    }
}

// ---------- attribution ----------

/// The OpenCode sessions known to the service.
#[async_trait]
pub trait Sessions: Send + Sync {
    /// The parent of `session`, or `None` for a root session.
    async fn parent(&self, session: &str) -> anyhow::Result<Option<String>>;
    /// The session messages go to when none is bound: the only root session
    /// of the directory, or the only running one.
    async fn sole_root(&self) -> anyhow::Result<Option<String>>;
}

/// The session the bridge delivers to, bound by the agent's koine calls.
#[async_trait]
pub trait BoundSession: Send + Sync {
    /// The bound session, if any.
    async fn bound(&self) -> Option<String>;
}

#[async_trait]
impl BoundSession for crate::app::inbox::Inbox {
    async fn bound(&self) -> Option<String> {
        self.status().await.session
    }
}

/// Root sessions already resolved (sessions never change parent).
#[derive(Default)]
pub struct Roots(Mutex<HashMap<String, String>>);

impl Roots {
    /// The root of `session`, following parents up to a bounded depth.
    pub async fn of(&self, sessions: &dyn Sessions, session: &str) -> anyhow::Result<String> {
        if let Some(root) = self.0.lock().expect("roots").get(session) {
            return Ok(root.clone());
        }
        let mut seen = HashSet::new();
        let mut current = session.to_owned();
        for _ in 0..MAX_DEPTH {
            if !seen.insert(current.clone()) {
                bail!("session parents loop at {current}");
            }
            match sessions.parent(&current).await? {
                Some(parent) => current = parent,
                None => {
                    let mut roots = self.0.lock().expect("roots");
                    if roots.len() >= ROOTS_CAP {
                        roots.clear();
                    }
                    roots.insert(session.to_owned(), current.clone());
                    return Ok(current);
                }
            }
        }
        bail!("session {session} is nested too deeply")
    }
}

/// Whether a request belongs to this bridge: asked in its directory, by its
/// bound session (or a child of it); with none bound, by the only session
/// the bridge would deliver to. Anything unclear stays with OpenCode.
pub fn owns(
    directory: Option<&str>,
    cwd: &str,
    root: &str,
    bound: Option<&str>,
    sole_root: Option<&str>,
) -> bool {
    if directory != Some(cwd) {
        return false;
    }
    match bound {
        Some(bound) => bound == root,
        None => sole_root == Some(root),
    }
}

/// The reply OpenCode gets for the operator's decision. Never `always`: it
/// would save a project rule broader than what was reviewed.
pub fn reply_body(decision: &Decision) -> Value {
    if decision.approved {
        json!({ "decision": "once" })
    } else {
        json!({
            "decision": "reject",
            "message": decision
                .reason
                .clone()
                .unwrap_or_else(|| "Denied by the Koine operator".into()),
        })
    }
}

// ---------- the watcher ----------

/// Whether an OpenAPI document offers every operation the watcher uses.
pub fn supports(openapi: &Value) -> bool {
    let offered: HashSet<&str> = openapi["paths"]
        .as_object()
        .into_iter()
        .flat_map(|paths| paths.values())
        .filter_map(Value::as_object)
        .flat_map(|methods| methods.values())
        .filter_map(|operation| operation["operationId"].as_str())
        .collect();
    REQUIRED_OPERATIONS.iter().all(|op| offered.contains(op))
}

/// The service's own API: what the watcher needs from OpenCode.
#[async_trait]
pub trait OpencodeApi: Send + Sync {
    /// Whether this service offers the permission API the watcher uses.
    async fn supported(&self) -> anyhow::Result<bool>;
    /// The permission event stream, opened.
    async fn events(&self) -> anyhow::Result<reqwest::Response>;
    /// Requests already pending in `directory`.
    async fn pending(&self, directory: &str) -> anyhow::Result<Vec<Asked>>;
    /// Answers a request. `Ok(false)` if it was already settled.
    async fn reply(&self, asked: &Asked, body: &Value) -> anyhow::Result<bool>;
    /// The service's sessions.
    fn sessions(&self) -> &dyn Sessions;
}

/// OpenCode v2's local service, reloading its state file on every call
/// (a restart may rotate its port and password).
pub struct ServiceApi {
    http: reqwest::Client,
    stream: reqwest::Client,
    service_file: PathBuf,
    cwd: String,
}

impl ServiceApi {
    /// API of the service described by `service_file`, for the bridge in `cwd`.
    pub fn new(
        http: reqwest::Client,
        stream: reqwest::Client,
        service_file: PathBuf,
        cwd: String,
    ) -> Self {
        Self {
            http,
            stream,
            service_file,
            cwd,
        }
    }

    async fn service(&self) -> anyhow::Result<Service> {
        Service::load(&self.service_file).await
    }
}

#[async_trait]
impl OpencodeApi for ServiceApi {
    async fn supported(&self) -> anyhow::Result<bool> {
        let openapi: Value = self
            .service()
            .await?
            .authed(&self.http, reqwest::Method::GET, &["openapi.json"], &[])?
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(supports(&openapi))
    }

    async fn events(&self) -> anyhow::Result<reqwest::Response> {
        let request = self
            .service()
            .await?
            .authed(
                &self.stream,
                reqwest::Method::GET,
                &["api", "event"],
                &[
                    ("types", "permission.asked"),
                    ("types", "permission.replied"),
                ],
            )?
            .header(reqwest::header::ACCEPT, "text/event-stream");
        Ok(request.send().await?.error_for_status()?)
    }

    async fn pending(&self, directory: &str) -> anyhow::Result<Vec<Asked>> {
        let listed: Value = self
            .service()
            .await?
            .authed(
                &self.http,
                reqwest::Method::GET,
                &["api", "permission", "request"],
                &[("location[directory]", directory)],
            )?
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let directory = listed["location"]["directory"]
            .as_str()
            .unwrap_or(directory);
        Ok(listed["data"]
            .as_array()
            .context("unexpected pending permission list")?
            .iter()
            .filter_map(|r| Asked::from_request(r, Some(directory)))
            .collect())
    }

    async fn reply(&self, asked: &Asked, body: &Value) -> anyhow::Result<bool> {
        let response = self
            .service()
            .await?
            .authed(
                &self.http,
                reqwest::Method::POST,
                &[
                    "api",
                    "session",
                    &asked.session,
                    "permission",
                    &asked.id,
                    "reply",
                ],
                &[],
            )?
            .json(body)
            .send()
            .await?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(false);
        }
        response.error_for_status()?;
        Ok(true)
    }

    fn sessions(&self) -> &dyn Sessions {
        self
    }
}

#[async_trait]
impl Sessions for ServiceApi {
    async fn parent(&self, session: &str) -> anyhow::Result<Option<String>> {
        let info: Value = self
            .service()
            .await?
            .authed(
                &self.http,
                reqwest::Method::GET,
                &["api", "session", session],
                &[],
            )?
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let info = &info["data"];
        if info["id"].as_str() != Some(session) {
            bail!("unexpected session {session}");
        }
        Ok(info["parentID"].as_str().map(str::to_owned))
    }

    async fn sole_root(&self) -> anyhow::Result<Option<String>> {
        // No single session is not an error here: the request stays local.
        Ok(self
            .service()
            .await?
            .latest(&self.http, &self.cwd)
            .await
            .ok())
    }
}

/// Settings of the OpenCode approval watcher.
pub struct Settings {
    /// The bridge's working directory.
    pub cwd: String,
    /// Permission actions sent to the panel.
    pub actions: Vec<String>,
    /// How long the panel may decide.
    pub wait: Duration,
    /// Settling time before a request reaches the panel.
    pub grace: Duration,
}

impl Settings {
    /// The pilot's defaults for `cwd`.
    pub fn new(cwd: String) -> Self {
        Self {
            cwd,
            actions: DEFAULT_ACTIONS.iter().map(|a| (*a).to_owned()).collect(),
            wait: DEFAULT_WAIT,
            grace: DEFAULT_GRACE,
        }
    }
}

/// Follows OpenCode's permission requests and relays the bridge's own to
/// the operator.
pub struct OpencodeApprovals {
    api: Arc<dyn OpencodeApi>,
    client: Arc<ApprovalClient>,
    bound: Arc<dyn BoundSession>,
    settings: Settings,
    roots: Roots,
    /// Requests being handled, cancelled when OpenCode reports them settled.
    open: Mutex<HashMap<String, CancellationToken>>,
}

impl OpencodeApprovals {
    /// A watcher; [`OpencodeApprovals::spawn`] starts it.
    pub fn new(
        api: Arc<dyn OpencodeApi>,
        client: Arc<ApprovalClient>,
        bound: Arc<dyn BoundSession>,
        settings: Settings,
    ) -> Self {
        Self {
            api,
            client,
            bound,
            settings,
            roots: Roots::default(),
            open: Mutex::default(),
        }
    }

    /// Runs until the bridge stops, reconnecting after every failure.
    pub fn spawn(self) -> JoinHandle<()> {
        let watcher = Arc::new(self);
        tokio::spawn(async move {
            loop {
                if let Err(e) = watcher.clone().follow().await {
                    tracing::debug!("OpenCode permission events unavailable: {e:#}");
                }
                tokio::time::sleep(RETRY).await;
            }
        })
    }

    /// One connection: catches up with pending requests, then follows events.
    async fn follow(self: Arc<Self>) -> anyhow::Result<()> {
        if !self.api.supported().await? {
            bail!("this OpenCode service lacks the permission API");
        }
        let response = self.api.events().await?;
        // Opened first, so nothing asked meanwhile is missed.
        for asked in self.api.pending(&self.settings.cwd).await? {
            self.clone().asked(asked);
        }
        let mut decoder = SseDecoder::default();
        let mut body = response.bytes_stream();
        while let Some(chunk) = body.next().await {
            for event in decoder.feed(&chunk?) {
                match parse_event(&event.data) {
                    Some(Permission::Asked(asked)) => self.clone().asked(asked),
                    Some(Permission::Replied { request }) => self.settled(&request),
                    None => {}
                }
            }
        }
        bail!("OpenCode event stream ended")
    }

    fn asked(self: Arc<Self>, asked: Asked) {
        let token = CancellationToken::new();
        {
            let mut open = self.open.lock().expect("open requests");
            if open.contains_key(&asked.id) {
                return;
            }
            open.insert(asked.id.clone(), token.clone());
        }
        tokio::spawn(async move {
            let id = asked.id.clone();
            if let Err(e) = self.handle(asked, &token).await {
                tracing::debug!("remote tool approval unavailable: {e:#}");
            }
            self.open.lock().expect("open requests").remove(&id);
        });
    }

    fn settled(&self, request: &str) {
        if let Some(token) = self.open.lock().expect("open requests").remove(request) {
            token.cancel();
        }
    }

    async fn handle(&self, asked: Asked, settled: &CancellationToken) -> anyhow::Result<()> {
        tokio::select! {
            () = settled.cancelled() => return Ok(()),
            () = tokio::time::sleep(self.settings.grace) => {}
        }
        let root = self.roots.of(self.api.sessions(), &asked.session).await?;
        let bound = self.bound.bound().await;
        let sole = match bound {
            Some(_) => None,
            None => self.api.sessions().sole_root().await?,
        };
        let directory = asked.directory.as_deref();
        if !owns(
            directory,
            &self.settings.cwd,
            &root,
            bound.as_deref(),
            sole.as_deref(),
        ) {
            return Ok(());
        }
        let cwd = directory.unwrap_or(&self.settings.cwd);
        let (summary, cut) = asked.summary();
        let review = Review {
            conversation: root,
            tool: asked.action.clone(),
            summary,
            truncated: cut || cwd.len() > MAX_CWD,
            cwd: cwd[..cwd.floor_char_boundary(MAX_CWD)].to_owned(),
            expires_at: chrono::Utc::now()
                + chrono::Duration::from_std(self.settings.wait).expect("bounded wait"),
            // OpenCode publishes only what its own rules ended in asking.
            why: Why::ClientSettings,
        };
        if !self.settings.actions.contains(&asked.action) {
            self.client.left(&review, Left::NotReviewed);
            return Ok(());
        }
        let Some(submitted) = self.client.submit(review).await? else {
            return Ok(());
        };
        tokio::select! {
            () = settled.cancelled() => {
                self.client.cancel(&submitted).await?;
            }
            decision = tokio::time::timeout(self.settings.wait, self.client.decision(&submitted)) => {
                // No decision in time or none verified: OpenCode keeps asking.
                let decision = decision.context("no decision in time")??;
                if !self.api.reply(&asked, &reply_body(&decision)).await? {
                    tracing::debug!(request = %asked.id, "OpenCode request already settled");
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
