//! Tool approvals for OpenCode v2 through its local service.
//!
//! OpenCode publishes `permission.asked` only after its own rules (deny >
//! ask > allow, saved approvals and plugins) resolved to "ask", and waits
//! until someone replies; it never approves by itself. The bridge follows
//! the service's event stream, sends each request of its own session to the
//! panel and answers with the operator's verified decision. One that nobody
//! answers in time is rejected, saying so. Anything else (an error, a request
//! of another session) leaves the native prompt in charge.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, bail};
use async_trait::async_trait;
use futures_util::StreamExt;
use koine_protocol::approval::{MAX_CWD, MAX_IDENTIFIER, MAX_SUMMARY};
use koine_protocol::confirmation::{Left, Unanswered, Why};
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::approval_client::{ApprovalClient, Decision, NOT_RUN, Review, Submission, Submitted};
use super::targets::opencode_v2::Service;
use crate::app::calls::{Call, Calls, Nature};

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
/// The name a shell call goes to the panel with when its whole line is known.
/// With the permission's own (`shell`), the panel says that part is missing.
const WHOLE_LINE: &str = "Bash";
/// How long the panel has before the request is given up.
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
    /// The message and the tool call it comes from.
    pub call: Option<(String, String)>,
}

/// A shell call as the model wrote it. The permission only has the commands
/// that OpenCode's parser finds in it: without `cd`, `export` or assignments,
/// and not the folder it runs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellCall {
    /// The whole line.
    pub command: String,
    /// The folder it asks for, if not the session's.
    pub workdir: Option<String>,
}

/// Whether `folder` is read as it is written: no `~`, no variable, no other
/// machine (`local:`, `wrk_…:`), nothing to trim.
fn plain_folder(folder: &str) -> bool {
    !folder.is_empty()
        && folder == folder.trim()
        && !folder.starts_with('~')
        && !folder
            .chars()
            .any(|c| c.is_control() || matches!(c, ':' | '$' | '%' | '\\' | '"' | '\''))
}

impl ShellCall {
    /// The call `id` of a `message` of the service.
    pub fn find(message: &Value, id: &str) -> Option<Self> {
        let content = message["content"].as_array()?;
        let input = &content
            .iter()
            .find(|part| part["type"] == "tool" && part["id"] == id)?["state"]["input"];
        // It is what the model wrote, before OpenCode mends it: it takes
        // `cwd` for `workdir` and reads `~`. Nothing is guessed.
        let known = |(name, value): (&String, &Value)| match name.as_str() {
            "command" | "description" => value.is_string(),
            "workdir" => value.as_str().is_some_and(plain_folder),
            "timeout" => value.is_u64(),
            "background" => value.is_boolean(),
            _ => false,
        };
        if !input.as_object()?.iter().all(known) {
            return None;
        }
        let text = |name: &str| input[name].as_str().map(str::to_owned);
        Some(Self {
            command: text("command").filter(|c| !c.trim().is_empty())?,
            workdir: text("workdir"),
        })
    }

    /// Whether it is the call that `asked` is about: every command asked for
    /// is written in it.
    fn has(&self, asked: &Asked) -> bool {
        !asked.resources.is_empty()
            && asked
                .resources
                .iter()
                .all(|r| self.command.contains(r.as_str()))
    }

    /// The folder it runs in, for a session in `directory`.
    fn cwd(&self, directory: &str) -> String {
        self.workdir.as_ref().map_or_else(
            || directory.to_owned(),
            |w| Path::new(directory).join(w).display().to_string(),
        )
    }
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
            call: id_with(&request["source"]["messageID"], "msg").zip(
                request["source"]["id"]
                    .as_str()
                    .filter(|id| !id.is_empty() && id.len() <= MAX_IDENTIFIER)
                    .map(str::to_owned),
            ),
        })
    }

    /// The text the operator reviews, and whether it had to be cut.
    pub fn summary(&self) -> (String, bool) {
        cut_summary(&self.resources.join("\n"))
    }
}

/// What fits of `text` in a request, and whether it had to be cut.
fn cut_summary(text: &str) -> (String, bool) {
    let cut = text.floor_char_boundary(MAX_SUMMARY);
    (text[..cut].to_owned(), cut < text.len())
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
    /// The shell call that `asked` comes from, if the service says it.
    async fn shell_call(&self, asked: &Asked) -> anyhow::Result<Option<ShellCall>>;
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

    async fn shell_call(&self, asked: &Asked) -> anyhow::Result<Option<ShellCall>> {
        let Some((message, call)) = &asked.call else {
            return Ok(None);
        };
        let found: Value = self
            .service()
            .await?
            .authed(
                &self.http,
                reqwest::Method::GET,
                &["api", "session", &asked.session, "message", message],
                &[],
            )?
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(ShellCall::find(&found["data"], call))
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
    /// Told of what only OpenCode's terminal asks.
    calls: Option<Calls>,
    /// Those nobody answered in time and OpenCode still asks about, by id.
    late: Mutex<HashMap<String, Late>>,
}

/// A request nobody answered in time.
struct Late {
    asked: Asked,
    submitted: Box<Submitted>,
}

/// How handling a request ended.
enum Ended {
    /// Answered, or left to OpenCode's own prompt.
    Done,
    /// Nobody answered in time.
    Late(Box<Submitted>),
}

/// The rejection of a session's late requests: OpenCode rejects with one
/// every other request of the session.
fn late_body(others: usize) -> Value {
    let also = match others {
        0 => String::new(),
        1 => " Another request of this session, also unanswered, was rejected with it.".into(),
        n => {
            format!(" {n} other requests of this session, also unanswered, were rejected with it.")
        }
    };
    json!({ "decision": "reject", "message": format!("{NOT_RUN}{also}") })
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
            late: Mutex::default(),
            calls: None,
        }
    }

    /// Tells `calls` of the requests that only the terminal asks.
    #[must_use]
    pub fn with_calls(mut self, calls: Calls) -> Self {
        self.calls = Some(calls);
        self
    }

    fn asks_in_terminal(&self, asked: &Asked) {
        if let Some(calls) = &self.calls {
            calls.open(Call {
                id: asked.id.clone(),
                conversation: asked.session.clone(),
                tool: asked.action.clone(),
                command: Some(asked.summary().0),
                nature: Nature::Asks,
                approved: false,
                // OpenCode answers through its service, not its screen.
                exact: None,
                cwd: String::new(),
            });
        }
    }

    fn no_longer_asks(&self, request: &str) {
        if let Some(calls) = &self.calls {
            calls.close(request);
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
                    Some(Permission::Replied { request }) => self.clone().settled(&request),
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
            if open.contains_key(&asked.id)
                || self
                    .late
                    .lock()
                    .expect("late requests")
                    .contains_key(&asked.id)
            {
                return;
            }
            open.insert(asked.id.clone(), token.clone());
        }
        tokio::spawn(async move {
            let (id, session) = (asked.id.clone(), asked.session.clone());
            let ended = self.handle(&asked, &token).await.unwrap_or_else(|e| {
                tracing::debug!("remote tool approval unavailable: {e:#}");
                Ended::Done
            });
            {
                let mut open = self.open.lock().expect("open requests");
                if let Ended::Late(submitted) = ended
                    && !token.is_cancelled()
                {
                    self.asks_in_terminal(&asked);
                    let late = Late { asked, submitted };
                    self.late
                        .lock()
                        .expect("late requests")
                        .insert(id.clone(), late);
                }
                open.remove(&id);
            }
            self.give_up(&session).await;
        });
    }

    fn settled(self: Arc<Self>, request: &str) {
        self.no_longer_asks(request);
        let token = self.open.lock().expect("open requests").remove(request);
        if let Some(token) = token {
            token.cancel();
        }
        let late = self.late.lock().expect("late requests").remove(request);
        if let Some(late) = &late {
            // Somebody answered in OpenCode after all.
            self.client
                .unanswered(&late.submitted, Unanswered::LeftToClient);
        }
        // What another request of the session was waiting for.
        let session = self
            .late
            .lock()
            .expect("late requests")
            .values()
            .map(|l| l.asked.session.clone())
            .collect::<HashSet<_>>();
        for session in session {
            let watcher = self.clone();
            tokio::spawn(async move { watcher.give_up(&session).await });
        }
    }

    /// Rejects the late requests of `session`, once OpenCode asks about no
    /// other: a rejection takes them all, and one of them may still be
    /// answered here or in the terminal.
    async fn give_up(&self, session: &str) {
        let of_session = |late: &HashMap<String, Late>| -> Vec<Asked> {
            late.values()
                .filter(|l| l.asked.session == session)
                .map(|l| l.asked.clone())
                .collect()
        };
        let late = of_session(&self.late.lock().expect("late requests"));
        let Some(first) = late.first() else {
            return;
        };
        let directory = first.directory.as_deref().unwrap_or(&self.settings.cwd);
        let pending = match self.api.pending(directory).await {
            Ok(pending) => pending,
            Err(e) => {
                tracing::debug!("late OpenCode requests stay in its terminal: {e:#}");
                return;
            }
        };
        let others = pending
            .iter()
            .filter(|p| p.session == session)
            .any(|p| !late.iter().any(|l| l.id == p.id));
        if others {
            return;
        }
        // Taken out first: their events are ours from here on.
        let taken: Vec<Late> = {
            let mut all = self.late.lock().expect("late requests");
            late.iter().filter_map(|l| all.remove(&l.id)).collect()
        };
        let Some(first) = taken.first() else {
            return;
        };
        let did = match self
            .api
            .reply(&first.asked, &late_body(taken.len() - 1))
            .await
        {
            Ok(true) => Unanswered::NotRun,
            Ok(false) => Unanswered::LeftToClient,
            Err(e) => {
                tracing::debug!("could not reject a late OpenCode request: {e:#}");
                Unanswered::LeftToClient
            }
        };
        for late in &taken {
            self.no_longer_asks(&late.asked.id);
            self.client.unanswered(&late.submitted, did);
        }
    }

    /// The line that `asked` comes from, to show it as it will run. `None`:
    /// this OpenCode does not say it, or it is not that one.
    async fn whole_line(&self, asked: &Asked) -> Option<ShellCall> {
        if !DEFAULT_ACTIONS.contains(&asked.action.as_str()) {
            return None;
        }
        match self.api.shell_call(asked).await {
            Ok(call) => call.filter(|call| call.has(asked)),
            Err(e) => {
                tracing::debug!(request = %asked.id, "could not read the whole line: {e:#}");
                None
            }
        }
    }

    async fn handle(&self, asked: &Asked, settled: &CancellationToken) -> anyhow::Result<Ended> {
        tokio::select! {
            () = settled.cancelled() => return Ok(Ended::Done),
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
            return Ok(Ended::Done);
        }
        let directory = directory.unwrap_or(&self.settings.cwd);
        let whole = self.whole_line(asked).await;
        let (tool, (summary, cut), cwd) = match &whole {
            Some(call) => (WHOLE_LINE, cut_summary(&call.command), call.cwd(directory)),
            None => (asked.action.as_str(), asked.summary(), directory.to_owned()),
        };
        let expires_at = chrono::Utc::now()
            + chrono::Duration::from_std(self.settings.wait).expect("bounded wait");
        let review = Review {
            conversation: root,
            tool: tool.to_owned(),
            summary,
            truncated: cut || cwd.len() > MAX_CWD,
            cwd: cwd[..cwd.floor_char_boundary(MAX_CWD)].to_owned(),
            expires_at,
            // OpenCode publishes only what its own rules ended in asking.
            why: Why::ClientSettings,
            call: None,
            prompt: false,
            more: Default::default(),
        };
        if !self.settings.actions.contains(&asked.action) {
            self.client.left(&review, Left::NotReviewed);
            self.asks_in_terminal(asked);
            return Ok(Ended::Done);
        }
        let submitted = match self.client.submit(review).await {
            Ok(Submission::Sent(submitted)) => submitted,
            // Its own prompt is already in the terminal.
            Ok(_) => {
                self.asks_in_terminal(asked);
                return Ok(Ended::Done);
            }
            Err(e) => {
                self.asks_in_terminal(asked);
                return Err(e);
            }
        };
        tokio::select! {
            () = settled.cancelled() => {
                self.client.cancel(&submitted).await?;
            }
            decision = tokio::time::timeout(self.settings.wait, self.client.decision(&submitted)) => {
                let decision = match decision {
                    Ok(Ok(decision)) => decision,
                    // koined forgets a request at about the same moment.
                    Ok(Err(_)) if chrono::Utc::now() + chrono::Duration::seconds(2) >= expires_at => {
                        return Ok(Ended::Late(submitted));
                    }
                    Ok(Err(e)) => {
                        self.asks_in_terminal(asked);
                        return Err(e);
                    }
                    Err(_) => return Ok(Ended::Late(submitted)),
                };
                if !self.api.reply(asked, &reply_body(&decision)).await? {
                    tracing::debug!(request = %asked.id, "OpenCode request already settled");
                }
            }
        }
        Ok(Ended::Done)
    }
}

#[cfg(test)]
mod tests;
