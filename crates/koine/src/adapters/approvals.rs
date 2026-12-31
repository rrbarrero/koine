//! Private client hook sockets and the bridge's signed approval client.

mod claude;
mod codex;

pub use claude::hook as claude_hook;
pub use codex::hook as codex_hook;

use std::fs::{File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use chrono::{DateTime, Utc};
use koine_protocol::SigningKey;
use koine_protocol::approval::{
    MAX_CWD, MAX_IDENTIFIER, MAX_PROMPT_SECONDS, MAX_SUMMARY, MAX_WAIT_SECONDS,
};
use koine_protocol::confirmation::{Left, Unanswered, Why};
use serde::{Deserialize, Serialize};
use sha2::Digest;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Semaphore;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::timeout;

use super::approval_client::{ApprovalClient, NOT_RUN, Review, Submission};
use super::own_pane::FindPane;
use super::quota_reserve::active_mark;
use super::secrets::Secret;
use crate::app::calls::{Call, Calls, Nature};
use crate::app::prompt::{self, Prompt};
use crate::app::reserve::tool_refusal;
use crate::config::Target;
use crate::ports::BusPort;

mod antigravity_policy;

const SOCKET: &str = "approvals.sock";
const MAX_HOOK_BYTES: u64 = 1024 * 1024;
const MAX_SOCKET_BYTES: u64 = 256 * 1024;
const LOCAL_IO_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_WAITING: usize = 32;
/// The bridge answers when the operator's time is over; the hook waits
/// this much more for that answer.
const HOOK_EXTRA: Duration = Duration::from_secs(5);
/// A bridge that closes without an answer after this long was waiting for
/// the panel: it stopped, or is from before it said so.
/// How often a prompt is looked for in the client's pane.
const PROMPT_EVERY: Duration = Duration::from_secs(2);
/// A command open for this long may be asking.
const PROMPT_AFTER: Duration = Duration::from_secs(2);
/// After a prompt that could not be asked or answered.
const PROMPT_RETRY: Duration = Duration::from_secs(60);
const WAS_WAITING: Duration = Duration::from_secs(10);

/// Commands, edits and input to running commands: in the Antigravity IDE
/// and App (`write_to_file`, `replace_file_content`…) and in the CLI
/// (`write_file`, `edit_file`).
const DEFAULT_TOOLS: &[&str] = &[
    "run_command",
    "write_file",
    "edit_file",
    "write_to_file",
    "replace_file_content",
    "multi_replace_file_content",
    "sed_file",
    "notebook_edit",
    "notebook_execution",
    "send_command_input",
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HookInput {
    hook_event_name: String,
    conversation_id: String,
    cwd: String,
    #[serde(default)]
    workspace_paths: Vec<String>,
    tool_call: ToolCall,
}

#[derive(Deserialize)]
struct ToolCall {
    #[serde(default)]
    id: String,
    name: String,
    args: serde_json::Value,
}

/// A `PostToolUse` or `Stop` payload, as far as it matters here.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HookEvent {
    hook_event_name: String,
    conversation_id: String,
    cwd: String,
    #[serde(default)]
    tool_call: Option<EndedCall>,
}

#[derive(Deserialize)]
struct EndedCall {
    #[serde(default)]
    id: String,
}

/// What a hook tells the bridge of the client's calls, with no answer.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "calls", rename_all = "snake_case")]
enum CallEvent {
    /// A call is about to run or to be asked in the client.
    Opened { call: Call },
    /// The model goes on in a conversation with a call not worth following.
    Turn { conversation: String },
    /// A call ended.
    Closed { id: String },
    /// The model stopped.
    Stopped { conversation: String },
}

/// The question tool: it always waits for somebody.
const QUESTION_TOOL: &str = "ask_question";

/// What the bridge hears of `input` if the client goes on with it. Nothing
/// of koine's own tools: they wait on purpose.
fn call_event(input: &HookInput) -> Option<CallEvent> {
    let tool = &input.tool_call.name;
    if tool.starts_with(OWN_TOOLS_PREFIX) {
        return None;
    }
    let conversation = input.conversation_id.clone();
    if input.tool_call.id.is_empty() {
        return Some(CallEvent::Turn { conversation });
    }
    let nature = match tool.as_str() {
        QUESTION_TOOL => Nature::Asks,
        "run_command" | "send_command_input" | "notebook_execution" => Nature::Command,
        _ if DEFAULT_TOOLS.contains(&tool.as_str()) => Nature::Short,
        _ => Nature::Other,
    };
    let args = &input.tool_call.args;
    let text = |name: &str| args.get(name).and_then(|v| v.as_str());
    let command = text("CommandLine").filter(|_| tool == "run_command");
    Some(CallEvent::Opened {
        call: Call {
            id: input.tool_call.id.clone(),
            conversation,
            tool: tool.clone(),
            command: text("CommandLine").map(koine_protocol::confirmation::cover),
            nature,
            approved: false,
            exact: command
                .filter(|c| c.len() <= MAX_SUMMARY)
                .map(str::to_owned),
            cwd: text("Cwd").unwrap_or(&input.cwd).to_owned(),
        },
    })
}

/// `event`, now that the hook answers `decision`; `None` if the call does
/// not go on.
fn after(event: CallEvent, decision: Option<&HookDecision>) -> Option<CallEvent> {
    let CallEvent::Opened { mut call } = event else {
        return Some(event);
    };
    match decision {
        Some(HookDecision::Deny { .. }) => return None,
        Some(HookDecision::Ask) => call.nature = Nature::Asks,
        Some(HookDecision::AutoApprove | HookDecision::Answered { .. }) => call.approved = true,
        None => {}
    }
    Some(CallEvent::Opened { call })
}

/// What the agent reads when it asks a question in a terminal where nobody
/// is.
const ASK_BY_MESSAGE: &str = "Nobody is at this terminal, so nobody would see this question. \
Send it to the user as a message instead: use koine's send tool, to `operator`, with the question, \
the options and `for_user` as `question`. The answer will arrive as a message. Do not ask again here: go on with something \
that does not depend on it, or end your turn.";

/// What the agent reads when a call has nobody to approve it.
const BRIDGE_GONE: &str = "koine's bridge in this session stopped, so nobody can be asked about \
this and it was NOT run. The user has been told. Do not try again: go on with something that does \
not need permission, or end your turn. It works again once this session is restarted.";

/// The answer to a question that only an empty terminal would show.
fn question_refusal(input: &HookInput, unattended: impl Fn() -> bool) -> Option<HookDecision> {
    let question = input.hook_event_name == "PreToolUse" && input.tool_call.name == QUESTION_TOOL;
    (question && unattended()).then(|| HookDecision::Deny {
        reason: ASK_BY_MESSAGE.into(),
    })
}

/// `decision`, when a prompt it leads to would be seen by nobody: with the
/// bridge gone there is no way to answer it from the panel either.
fn unseen_prompt(
    decision: Option<HookDecision>,
    bridge_gone: bool,
    unattended: impl Fn() -> bool,
) -> Option<HookDecision> {
    match decision {
        Some(HookDecision::Ask) if bridge_gone && unattended() => Some(HookDecision::Deny {
            reason: BRIDGE_GONE.into(),
        }),
        other => other,
    }
}

/// Whether a bridge serves `dir`: one that died leaves its socket behind.
async fn served(dir: &Path) -> bool {
    UnixStream::connect(dir.join(SOCKET)).await.is_ok()
}

/// The socket's directory for the project of `cwd`.
fn bridge_dir(state_dir: Option<&Path>, cwd: &str) -> Option<PathBuf> {
    if let Some(dir) = state_dir {
        return Some(dir.to_owned());
    }
    let state = crate::adapters::quota::default_state_dir()?;
    let root = crate::adapters::profiles::project_root(Path::new(cwd)).ok()?;
    Some(project_dir(&state, &root))
}

/// Tells the bridge of `dir`, if there is one, holding the client up for a
/// moment at most.
async fn tell_calls(dir: &Path, event: &CallEvent) {
    if is_absent(&dir.join(SOCKET)) {
        return;
    }
    let send = async {
        check_directory(dir)?;
        let mut stream = UnixStream::connect(dir.join(SOCKET)).await?;
        stream.write_all(&serde_json::to_vec(event)?).await?;
        stream.shutdown().await?;
        anyhow::Ok(())
    };
    let _ = timeout(Duration::from_millis(300), send).await;
}

/// Handles a `PostToolUse` or a `Stop`. `false` for any other payload.
async fn told_event(bytes: &[u8], state_dir: Option<&Path>) -> bool {
    let Ok(input) = serde_json::from_slice::<HookEvent>(bytes) else {
        return false;
    };
    let event = match input.hook_event_name.as_str() {
        "PostToolUse" => CallEvent::Closed {
            id: input.tool_call.map(|c| c.id).unwrap_or_default(),
        },
        "Stop" => CallEvent::Stopped {
            conversation: input.conversation_id,
        },
        _ => return false,
    };
    if let Some(dir) = bridge_dir(state_dir, &input.cwd) {
        tell_calls(&dir, &event).await;
    }
    true
}

#[derive(Debug, Serialize, Deserialize)]
struct LocalRequest {
    tool: String,
    conversation: String,
    summary: String,
    truncated: bool,
    cwd: String,
    wait_seconds: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    codex: Option<codex::RequestContext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    claude: Option<claude::Extra>,
    /// Why the client asks.
    #[serde(default = "unknown_why")]
    why: Why,
    /// Set when it stays in the client whatever the panel manages: only
    /// for the record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    left: Option<Left>,
    /// The call's id in the client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    call: Option<String>,
}

fn unknown_why() -> Why {
    Why::Unknown
}

/// Koine's own MCP tools: reviewing them would block the session on
/// itself (the decision travels through the same bridge).
const OWN_TOOLS_PREFIX: &str = "mcp_koine_";

/// Whether `tool` goes to the panel: the default tools, the `tools` given,
/// or every tool with `*`; never Koine's own tools or an `exclude`d one.
fn reviews(tools: &[String], exclude: &[String], tool: &str) -> bool {
    if tool.starts_with(OWN_TOOLS_PREFIX) || exclude.iter().any(|t| t == tool) {
        return false;
    }
    if tools.is_empty() {
        DEFAULT_TOOLS.contains(&tool)
    } else {
        tools.iter().any(|t| t == "*" || t == tool)
    }
}

/// The approval directory of the project at `root`: one per project, with a
/// short name so the socket path stays within the Unix limit.
pub fn project_dir(state_dir: &Path, root: &Path) -> PathBuf {
    state_dir
        .join("approvals/antigravity")
        .join(project_hash(root))
}

fn project_hash(root: &Path) -> String {
    let hash = sha2::Sha256::digest(root.as_os_str().as_encoded_bytes());
    hex::encode(&hash[..8])
}

/// Creates `dir` (and missing parents) with mode 0700.
pub fn create_dir(dir: &Path) -> anyhow::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("creating {}", dir.display()))?;
    std::fs::set_permissions(dir, Permissions::from_mode(0o700))?;
    Ok(())
}

impl LocalRequest {
    fn from_hook(
        input: HookInput,
        tools: &[String],
        exclude: &[String],
        wait_seconds: u64,
    ) -> Option<Self> {
        let tool = input.tool_call.name;
        if input.hook_event_name != "PreToolUse" || !reviews(tools, exclude, &tool) {
            return None;
        }
        let args = &input.tool_call.args;
        let cwd = args
            .get("Cwd")
            .and_then(|v| v.as_str())
            .unwrap_or(&input.cwd);
        // Keep the command or paths for review without sending the contents
        // of a file edit by default.
        let details = if tool == "run_command" {
            args.get("CommandLine")
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        } else {
            let paths = [
                "TargetFile",
                "FilePath",
                "NotebookPath",
                "Path",
                "TargetFiles",
                "file_path",
                "path",
            ];
            let paths = paths
                .iter()
                .filter_map(|k| args.get(k).map(|v| (*k, v)))
                .collect::<std::collections::BTreeMap<_, _>>();
            (!paths.is_empty()).then(|| serde_json::to_string(&paths).expect("JSON paths"))
        }
        .unwrap_or_else(|| args.to_string());
        let truncated = details.len() > MAX_SUMMARY || cwd.len() > MAX_CWD;
        let req = Self {
            tool,
            conversation: input.conversation_id,
            summary: details[..details.floor_char_boundary(MAX_SUMMARY)].to_owned(),
            truncated,
            cwd: cwd[..cwd.floor_char_boundary(MAX_CWD)].to_owned(),
            wait_seconds,
            codex: None,
            claude: None,
            why: Why::Unknown,
            left: None,
            call: Some(input.tool_call.id).filter(|id| !id.is_empty()),
        };
        req.valid().then_some(req)
    }

    fn review(&self, expires_at: DateTime<Utc>) -> Review {
        Review {
            conversation: self.conversation.clone(),
            tool: self.tool.clone(),
            summary: self.summary.clone(),
            truncated: self.truncated,
            cwd: self.cwd.clone(),
            expires_at,
            why: self.why,
            call: self.call.clone(),
            prompt: false,
            more: Default::default(),
        }
    }

    fn valid(&self) -> bool {
        let longest = if self.claude.is_some() {
            MAX_PROMPT_SECONDS
        } else {
            MAX_WAIT_SECONDS
        };
        !self.tool.is_empty()
            && self.tool.len() <= MAX_IDENTIFIER
            && !self.conversation.is_empty()
            && self.conversation.len() <= MAX_IDENTIFIER
            && self.summary.len() <= MAX_SUMMARY
            && self.cwd.len() <= MAX_CWD
            && (1..=longest).contains(&self.wait_seconds)
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
enum HookDecision {
    AutoApprove,
    /// Approved, with the answer to each question.
    Answered {
        answers: std::collections::BTreeMap<String, String>,
    },
    Deny {
        reason: String,
    },
    /// It was for the panel and nobody could be asked there: a person
    /// answers in the client, whatever its own mode would do.
    #[serde(rename = "force_ask")]
    Ask,
}

/// Reads one PreToolUse payload. `allow` delegates to Antigravity's policy.
/// Without `state_dir`, the socket is the one of the project the payload's
/// `cwd` belongs to, so one global hook serves every project.
pub async fn hook(
    state_dir: Option<&Path>,
    tools: &[String],
    exclude: &[String],
    wait_seconds: u64,
) {
    let mut bytes = Vec::new();
    let _ = io::stdin()
        .lock()
        .take(MAX_HOOK_BYTES)
        .read_to_end(&mut bytes);
    if told_event(&bytes, state_dir).await {
        // Nothing to change: the output stays and the stop goes on.
        let _ = io::stdout().lock().write_all(b"{}\n");
        return;
    }
    let log_dir = state_dir
        .map(Path::to_owned)
        .or_else(crate::adapters::quota::default_state_dir);
    let input: HookInput = match serde_json::from_slice::<HookInput>(&bytes) {
        Ok(input) => input,
        Err(e) => {
            hook_log(
                log_dir.as_deref(),
                &format!(
                    "unreadable payload ({e}); fields: {}",
                    payload_fields(&bytes)
                ),
            );
            answer(None);
            return;
        }
    };
    let head = format!(
        "{} {} conversation {}",
        input.hook_event_name, input.tool_call.name, input.conversation_id
    );
    let dir = bridge_dir(state_dir, &input.cwd);
    // The message needs the bridge.
    let can_write = match &dir {
        Some(dir) if input.tool_call.name == QUESTION_TOOL => served(dir).await,
        _ => false,
    };
    let unattended = || super::own_pane::OwnPane::default().unattended();
    if can_write && let Some(refusal) = question_refusal(&input, unattended) {
        hook_log(
            log_dir.as_deref(),
            &format!("{head}: nobody at the terminal: told to ask by message"),
        );
        answer(Some(&refusal));
        return;
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let global_settings = home
        .as_deref()
        .map(antigravity_policy::global_settings_path);
    let (decision, why) = traced_hook(
        input,
        state_dir,
        tools,
        exclude,
        wait_seconds,
        global_settings.as_deref(),
        home.as_deref(),
    )
    .await;
    let gone = match &dir {
        Some(dir) if decision == Some(HookDecision::Ask) => !served(dir).await,
        _ => false,
    };
    let decision = unseen_prompt(decision, gone, unattended);
    hook_log(log_dir.as_deref(), &format!("{head}: {why}"));
    answer(decision.as_ref());
}

/// Writes the hook's answer. Antigravity requires a `decision`: without
/// one of ours, `allow` hands the call to its next hook or its own policy.
fn answer(decision: Option<&HookDecision>) {
    let _ = io::stdout()
        .lock()
        .write_all(answer_line(decision).as_bytes());
}

fn answer_line(decision: Option<&HookDecision>) -> String {
    let value = match decision {
        Some(d) => serde_json::to_value(d).expect("JSON decision"),
        None => serde_json::json!({ "decision": "allow" }),
    };
    format!("{value}\n")
}

/// The Antigravity hook's own log, `<state>/logs/hooks/antigravity.log`.
fn hook_log(state_dir: Option<&Path>, line: &str) {
    client_hook_log(state_dir, "antigravity", line);
}

/// A client hook's own log, `<state>/logs/hooks/<client>.log`: one line per
/// call saying how it ended, since the client shows none of it. Never the
/// command or file contents.
fn client_hook_log(state_dir: Option<&Path>, client: &str, line: &str) {
    use crate::adapters::logs::{LOG_FILES, MAX_LOG_BYTES, RotatingFile};
    let Some(state) = state_dir else { return };
    let path = state.join(format!("logs/hooks/{client}.log"));
    if let Ok(mut file) = RotatingFile::open(&path, MAX_LOG_BYTES, LOG_FILES) {
        let now = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let _ = writeln!(file, "{now} {line}");
    }
}

/// The top-level field names of a payload that did not parse, to show a
/// change in the client's format without its values.
fn payload_fields(bytes: &[u8]) -> String {
    match serde_json::from_slice::<serde_json::Value>(bytes) {
        Ok(serde_json::Value::Object(map)) => map.keys().cloned().collect::<Vec<_>>().join(", "),
        Ok(_) => "not an object".into(),
        Err(_) if bytes.is_empty() => "empty".into(),
        Err(_) => "not JSON".into(),
    }
}

#[cfg(test)]
async fn run_hook(
    input: HookInput,
    state_dir: Option<&Path>,
    tools: &[String],
    exclude: &[String],
    wait_seconds: u64,
    global_settings: Option<&Path>,
    home: Option<&Path>,
) -> Option<HookDecision> {
    traced_hook(
        input,
        state_dir,
        tools,
        exclude,
        wait_seconds,
        global_settings,
        home,
    )
    .await
    .0
}

/// The hook's answer, and why it gave that one (for its log). The bridge
/// hears of the call before the client goes on with it.
async fn traced_hook(
    input: HookInput,
    state_dir: Option<&Path>,
    tools: &[String],
    exclude: &[String],
    wait_seconds: u64,
    global_settings: Option<&Path>,
    home: Option<&Path>,
) -> (Option<HookDecision>, String) {
    let dir = bridge_dir(state_dir, &input.cwd);
    let event = (input.hook_event_name == "PreToolUse")
        .then(|| call_event(&input))
        .flatten();
    let answer = decide(
        input,
        state_dir,
        tools,
        exclude,
        wait_seconds,
        global_settings,
        home,
    )
    .await;
    if let Some(dir) = dir
        && let Some(event) = event.and_then(|e| after(e, answer.0.as_ref()))
    {
        tell_calls(&dir, &event).await;
    }
    answer
}

async fn decide(
    input: HookInput,
    state_dir: Option<&Path>,
    tools: &[String],
    exclude: &[String],
    wait_seconds: u64,
    global_settings: Option<&Path>,
    home: Option<&Path>,
) -> (Option<HookDecision>, String) {
    if input.hook_event_name != "PreToolUse" {
        return (None, "not a PreToolUse call: left to Antigravity".into());
    }
    let project = crate::adapters::profiles::project_root(Path::new(&input.cwd)).ok();
    // Paused for quota: no tool but koine's own, without asking anyone.
    if !input.tool_call.name.starts_with(OWN_TOOLS_PREFIX) {
        let dir = match state_dir {
            Some(dir) => Some(dir.to_owned()),
            None => crate::adapters::quota::default_state_dir()
                .zip(project.as_deref())
                .map(|(state, root)| project_dir(&state, root)),
        };
        let now = chrono::Utc::now();
        if let Some((pause, subtask)) = dir.and_then(|dir| active_mark(&dir, now)) {
            let decision = HookDecision::Deny {
                reason: tool_refusal(&pause, subtask.as_deref(), now),
            };
            return (
                Some(decision),
                "refused: the agent is paused for quota".into(),
            );
        }
    }
    if !reviews(tools, exclude, &input.tool_call.name) {
        return (
            None,
            "a tool the panel does not review: left to Antigravity".into(),
        );
    }
    let policy = antigravity_policy::AntigravityPolicy::load(
        global_settings,
        project.as_deref(),
        &input.workspace_paths,
        home,
    );
    if policy.evaluate(&input) == antigravity_policy::LocalDecision::DeferToAntigravity {
        return (
            None,
            "Antigravity's settings allow, deny or run it on their own: left to Antigravity".into(),
        );
    }
    let dir = match state_dir {
        Some(dir) => dir.to_owned(),
        None => {
            let Some(state) = crate::adapters::quota::default_state_dir() else {
                return (
                    None,
                    "no state directory (HOME unset): left to Antigravity".into(),
                );
            };
            let Some(root) = project else {
                return (
                    None,
                    format!(
                        "cannot resolve the project of {}: left to Antigravity",
                        input.cwd
                    ),
                );
            };
            let current = project_dir(&state, &root);
            // A newly installed binary may run the hook before an existing
            // Antigravity session restarts. Use its old socket only if the
            // new path is absent, never after an unanswered approval.
            if matches!(std::fs::symlink_metadata(current.join(SOCKET)), Err(e) if e.kind() == io::ErrorKind::NotFound)
            {
                state.join("approvals").join(project_hash(&root))
            } else {
                current
            }
        }
    };
    let why = policy.why(&input);
    let socket = dir.join(SOCKET);
    let Some(mut req) = LocalRequest::from_hook(input, tools, exclude, wait_seconds) else {
        let served = !is_absent(&socket);
        return (
            served.then_some(HookDecision::Ask),
            "the request cannot go to the panel: asked in the terminal if there is a bridge".into(),
        );
    };
    req.why = why;
    let wait = req.wait_seconds;
    let begun = std::time::Instant::now();
    match timeout(Duration::from_secs(wait) + HOOK_EXTRA, exchange(&dir, req)).await {
        Ok(Ok(Some(decision))) => {
            let why = match &decision {
                HookDecision::AutoApprove | HookDecision::Answered { .. } => {
                    "approved in the panel".to_owned()
                }
                HookDecision::Deny { reason } if reason == NOT_RUN => {
                    "nobody answered in time: not run".to_owned()
                }
                HookDecision::Deny { .. } => "denied in the panel".to_owned(),
                HookDecision::Ask => {
                    "it could not go to the panel (see the bridge's log): asked in the terminal"
                        .to_owned()
                }
            };
            (Some(decision), why)
        }
        Ok(Ok(None)) if begun.elapsed() >= WAS_WAITING => (
            Some(HookDecision::Ask),
            "the bridge stopped waiting for the panel: asked in the terminal".into(),
        ),
        Ok(Ok(None)) => (
            None,
            "the panel does not manage it (see the bridge's log): left to Antigravity".into(),
        ),
        // No bridge was started here: koine takes no part.
        Ok(Err(e)) if is_absent(&socket) => (
            None,
            format!("{}: {e:#}: left to Antigravity", socket.display()),
        ),
        Ok(Err(e)) => (
            Some(HookDecision::Ask),
            format!("{}: {e:#}: asked in the terminal", socket.display()),
        ),
        Err(_) => (
            Some(HookDecision::Ask),
            format!("no answer within {wait} s: asked in the terminal"),
        ),
    }
}

/// Whether no bridge serves `socket`: one that died leaves it behind.
fn is_absent(socket: &Path) -> bool {
    matches!(std::fs::symlink_metadata(socket), Err(e) if e.kind() == io::ErrorKind::NotFound)
}

/// One request to the bridge, waiting a little over its `wait_seconds`; `Err`
/// says why the bridge could not be asked.
async fn ask_socket(state_dir: &Path, req: LocalRequest) -> Result<Option<HookDecision>, String> {
    let wait = req.wait_seconds;
    let limit = Duration::from_secs(wait) + HOOK_EXTRA;
    match timeout(limit, exchange(state_dir, req)).await {
        Ok(Ok(decision)) => Ok(decision),
        Ok(Err(e)) => Err(format!(
            "bridge not reachable at {}: {e:#}",
            state_dir.display()
        )),
        Err(_) => Err(format!("no decision within {wait}s")),
    }
}

/// Tells the bridge of a confirmation that stays in the client, without
/// waiting for more than a moment.
async fn tell_left(dir: &Path, req: LocalRequest) {
    let _ = timeout(Duration::from_millis(500), exchange(dir, req)).await;
}

/// One request over the bridge's socket. `Ok(None)` when it answers with
/// no decision.
async fn exchange(state_dir: &Path, req: LocalRequest) -> anyhow::Result<Option<HookDecision>> {
    let socket = state_dir.join(SOCKET);
    let response = async {
        check_directory(state_dir)?;
        let info = std::fs::symlink_metadata(&socket)?;
        if !info.file_type().is_socket() || info.permissions().mode() & 0o777 != 0o600 {
            bail!("approval socket is not private");
        }
        let mut stream = UnixStream::connect(&socket).await?;
        stream.write_all(&serde_json::to_vec(&req)?).await?;
        stream.shutdown().await?;
        let mut bytes = Vec::new();
        stream
            .take(MAX_SOCKET_BYTES + 1)
            .read_to_end(&mut bytes)
            .await?;
        if bytes.is_empty() || bytes.len() as u64 > MAX_SOCKET_BYTES {
            return Ok(None);
        }
        Ok::<_, anyhow::Error>(serde_json::from_slice(&bytes).ok())
    };
    response.await
}

fn check_directory(dir: &Path) -> anyhow::Result<()> {
    let info = std::fs::symlink_metadata(dir).context("open approval state directory")?;
    if !info.is_dir() || info.permissions().mode() & 0o777 != 0o700 {
        bail!("approval state directory must have mode 0700");
    }
    Ok(())
}

/// A bound private approval socket and its exclusive project lease.
pub struct ApprovalSocket {
    listener: UnixListener,
    path: PathBuf,
    _lease: File,
    codex: Option<codex::Scope>,
}

/// The private directory the bridge of `target` in `cwd` shares with the
/// client's hooks (where the approval socket and the quota pause mark live),
/// created if missing. `state_dir` overrides it. `None` for other clients.
pub fn client_dir(
    target: Target,
    state_dir: Option<&Path>,
    cwd: &Path,
) -> anyhow::Result<Option<PathBuf>> {
    if !matches!(target, Target::Antigravity | Target::Codex | Target::Claude) {
        return Ok(None);
    }
    if let Some(dir) = state_dir {
        return Ok(Some(dir.to_owned()));
    }
    let Some(state) = crate::adapters::quota::default_state_dir() else {
        return Ok(None);
    };
    let root = crate::adapters::profiles::project_root(cwd)?;
    let dir = match target {
        Target::Antigravity => project_dir(&state, &root),
        Target::Codex => {
            let Some(home) = crate::adapters::targets::codex::codex_home() else {
                return Ok(None);
            };
            codex::Scope::new(home, root)?.socket_dir(&state)
        }
        Target::Claude => claude::socket_dir(&state, std::os::unix::process::parent_id()),
        _ => unreachable!("checked target"),
    };
    create_dir(&dir)?;
    Ok(Some(dir))
}

impl ApprovalSocket {
    /// Binds the socket before its capability can be advertised on the card.
    pub fn prepare(
        target: Target,
        state_dir: Option<&Path>,
        cwd: &Path,
    ) -> anyhow::Result<Option<Self>> {
        if !matches!(target, Target::Antigravity | Target::Codex | Target::Claude) {
            return Ok(None);
        }
        if let Some(dir) = state_dir {
            return Self::bind(dir).map(Some);
        }
        let Some(state) = crate::adapters::quota::default_state_dir() else {
            return Ok(None);
        };
        let root = crate::adapters::profiles::project_root(cwd)?;
        let (dir, codex) = match target {
            Target::Antigravity => (project_dir(&state, &root), None),
            Target::Codex => {
                let Some(home) = crate::adapters::targets::codex::codex_home() else {
                    return Ok(None);
                };
                let scope = codex::Scope::new(home, root)?;
                (scope.socket_dir(&state), Some(scope))
            }
            Target::Claude => {
                claude::forget_ended(&state);
                let client = std::os::unix::process::parent_id();
                (claude::socket_dir(&state, client), None)
            }
            _ => unreachable!("checked target"),
        };
        create_dir(&dir)?;
        let mut socket = Self::bind(&dir)?;
        socket.codex = codex;
        Ok(Some(socket))
    }

    fn bind(dir: &Path) -> anyhow::Result<Self> {
        check_directory(dir)?;
        let lease = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(dir.join("approvals.lock"))?;
        // A bridge restarted quickly may find the old one still exiting.
        let mut tries = 0;
        while let Err(e) = lease.try_lock() {
            tries += 1;
            if tries >= 25 {
                return Err(
                    anyhow::Error::new(e).context("another bridge owns the approval socket")
                );
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let path = dir.join(SOCKET);
        match std::fs::symlink_metadata(&path) {
            Ok(info) if info.file_type().is_socket() => std::fs::remove_file(&path)?,
            Ok(_) => bail!("approval socket path already exists and is not a socket"),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let socket = Self {
            listener: UnixListener::bind(&path)?,
            path,
            _lease: lease,
            codex: None,
        };
        std::fs::set_permissions(&socket.path, Permissions::from_mode(0o600))?;
        Ok(socket)
    }
}

impl Drop for ApprovalSocket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The prompts of the client's own terminal, for the operator.
pub struct Prompts {
    /// Where they show.
    pub panes: Arc<dyn FindPane>,
    /// How long the operator has for each.
    pub wait: Duration,
}

/// Serves Antigravity hooks with the bridge's approval client.
pub struct ApprovalBridge {
    client: ApprovalClient,
    calls: Option<Calls>,
}

/// Keeps the private approval socket alive for the lifetime of the bridge.
pub struct ApprovalServer(JoinHandle<()>);

impl Drop for ApprovalServer {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl ApprovalBridge {
    /// Starts serving Antigravity hooks.
    pub fn start(
        http: reqwest::Client,
        api: &str,
        token: Secret,
        signer: SigningKey,
        bus: Arc<dyn BusPort>,
        state_dir: &Path,
    ) -> anyhow::Result<ApprovalServer> {
        let client = ApprovalClient::new(http, api, token, signer, bus)?;
        Self::serve(client, ApprovalSocket::bind(state_dir)?)
    }

    /// Serves the prepared socket with the bridge's approval client.
    pub fn serve(client: ApprovalClient, socket: ApprovalSocket) -> anyhow::Result<ApprovalServer> {
        Self::serve_with(client, socket, None, None)
    }

    /// [`Self::serve`], and tells `calls` of the client's. With
    /// `prompts`, those go to the operator too.
    pub fn serve_with(
        client: ApprovalClient,
        socket: ApprovalSocket,
        calls: Option<Calls>,
        prompts: Option<Prompts>,
    ) -> anyhow::Result<ApprovalServer> {
        let bridge = Arc::new(Self {
            client,
            calls: calls.clone(),
        });
        Ok(ApprovalServer(tokio::spawn(async move {
            match calls.zip(prompts) {
                Some((calls, prompts)) => {
                    let prompts = bridge.clone().ask_prompts(calls, prompts);
                    tokio::join!(bridge.run(socket), prompts);
                }
                None => bridge.run(socket).await,
            }
        })))
    }

    async fn run(self: Arc<Self>, socket: ApprovalSocket) {
        let mut tasks = JoinSet::new();
        let capacity = Arc::new(Semaphore::new(MAX_WAITING));
        loop {
            tokio::select! {
                accepted = socket.listener.accept() => match accepted {
                    Ok((mut stream, _)) => {
                        if let Ok(permit) = capacity.clone().try_acquire_owned() {
                            let client = self.clone();
                            let scope = socket.codex.clone();
                            tasks.spawn(async move {
                                let _permit = permit;
                                client.handle(stream, scope.as_ref()).await;
                            });
                        } else {
                            tasks.spawn(async move { write_answer(&mut stream, &HookDecision::Ask).await });
                        }
                    }
                    Err(e) => {
                        tracing::warn!("approval socket stopped: {e}");
                        break;
                    }
                },
                _ = tasks.join_next(), if !tasks.is_empty() => {},
            }
        }
    }

    async fn handle(&self, mut stream: UnixStream, scope: Option<&codex::Scope>) {
        let mut bytes = Vec::new();
        let mut limited = tokio::io::BufReader::new((&mut stream).take(MAX_SOCKET_BYTES + 1));
        // Up to its end, or to the line's end if the hook stays on.
        let read = limited.read_until(b'\n', &mut bytes);
        if !matches!(timeout(LOCAL_IO_TIMEOUT, read).await, Ok(Ok(_)))
            || bytes.len() as u64 > MAX_SOCKET_BYTES
        {
            return;
        }
        if bytes.is_empty() {
            // A hook that only looked whether the bridge is here.
            return;
        }
        if let Ok(event) = serde_json::from_slice::<CallEvent>(&bytes) {
            if let Some(calls) = &self.calls {
                match event {
                    CallEvent::Opened { call } => {
                        calls.turn(&call.conversation);
                        calls.open(call);
                    }
                    CallEvent::Turn { conversation } => calls.turn(&conversation),
                    CallEvent::Closed { id } => calls.close(&id),
                    CallEvent::Stopped { conversation } => calls.stopped(&conversation),
                }
            }
            return;
        }
        let Ok(request) = serde_json::from_slice::<LocalRequest>(&bytes) else {
            tracing::info!("approval socket: unreadable request, dropped");
            return;
        };
        if let Some(left) = request.left.filter(|_| request.valid()) {
            // Nothing to decide: the hook does not wait for this.
            self.client.left(&request.review(Utc::now()), left);
            return;
        }
        if !request.valid() {
            tracing::info!("approval request for {} dropped: invalid", request.tool);
            write_answer(&mut stream, &HookDecision::Ask).await;
            return;
        }
        let (tool, conversation) = (request.tool.clone(), request.conversation.clone());
        tracing::info!("approval request for {tool} in conversation {conversation}");
        if let Some(extra) = &request.claude {
            let answer = self.ask_claude(&request, extra, &mut stream).await;
            tracing::info!(
                "approval request for {tool}: {}",
                match &answer {
                    Some(HookDecision::Ask) => "nobody answered, left to the terminal",
                    Some(HookDecision::Deny { .. }) => "denied in the panel",
                    Some(_) => "answered in the panel",
                    None => "left to the terminal, or answered there",
                }
            );
            if let Some(answer) = answer {
                write_answer(&mut stream, &answer).await;
            }
            return;
        }
        let wait = Duration::from_secs(request.wait_seconds);
        let expires_at = Utc::now() + chrono::Duration::seconds(request.wait_seconds as i64);
        // `review` ends in time by itself.
        let result = timeout(wait + HOOK_EXTRA / 2, async {
            match (scope, request.codex.as_ref()) {
                (Some(scope), Some(context)) => {
                    if request.tool != "Bash" {
                        return Ok(None);
                    }
                    if let Err(why) = scope.verify(&request.conversation, context).await {
                        tracing::info!(
                            "approval request for {tool} in conversation {conversation}: {why}"
                        );
                        return Ok(None);
                    }
                }
                (None, None) => {}
                _ => return Ok(None),
            }
            self.review(request, expires_at).await
        })
        .await;
        let answer = match result {
            Ok(Ok(Some(answer))) => {
                let verdict = match &answer {
                    HookDecision::AutoApprove | HookDecision::Answered { .. } => {
                        "approved in the panel"
                    }
                    HookDecision::Deny { reason } if reason == NOT_RUN => {
                        "nobody answered in time, not run"
                    }
                    HookDecision::Deny { .. } => "denied in the panel",
                    HookDecision::Ask => "not sent to the panel, asked in the client",
                };
                tracing::info!("approval request for {tool}: {verdict}");
                answer
            }
            Ok(Ok(None)) => {
                tracing::info!("approval request for {tool}: left to the client");
                return;
            }
            Ok(Err(e)) => {
                tracing::warn!(
                    "approval request for {tool}: panel unavailable, asked in the client: {e:#}"
                );
                HookDecision::Ask
            }
            Err(_) => {
                tracing::warn!("approval request for {tool}: took too long, asked in the client");
                HookDecision::Ask
            }
        };
        write_answer(&mut stream, &answer).await;
    }

    /// Takes to the operator the command prompts of the client's own pane,
    /// one at a time, as there is one on screen, and types the answer.
    async fn ask_prompts(self: Arc<Self>, calls: Calls, prompts: Prompts) {
        let Prompts { panes, wait } = prompts;
        let mut tick = tokio::time::interval(PROMPT_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            if !calls.any_open() {
                continue;
            }
            let Some(text) = screen(&panes).await else {
                continue;
            };
            let open = calls.unasked(PROMPT_AFTER);
            let prompt = Prompt::read(&text).filter(Prompt::can_answer);
            let asks = |c: &&Call| {
                let exact = c.exact.as_deref();
                exact.is_some_and(|e| prompt.as_ref().is_some_and(|p| p.asks_for(e)))
            };
            let Some(call) = open.iter().find(asks) else {
                // One it cannot answer: at least it is told, as it is sure.
                if prompt::has_menu(&text) {
                    calls.menu_on_screen();
                }
                continue;
            };
            calls.asked(&call.id, true);
            // They approved this very call: they are not asked twice.
            let done = if call.approved {
                type_answer(&panes, call, true).await
            } else {
                self.ask_prompt(call, &calls, &panes, wait).await
            };
            if let Err(e) = done {
                tracing::warn!("a prompt of {} stays in its terminal: {e:#}", call.tool);
                calls.asked(&call.id, false);
                // Not again at once: the alert tells of it meanwhile.
                tokio::time::sleep(PROMPT_RETRY).await;
            }
        }
    }

    /// Asks the operator about the prompt of `call` and answers it. An
    /// error leaves the prompt as it is.
    async fn ask_prompt(
        &self,
        call: &Call,
        calls: &Calls,
        panes: &Arc<dyn FindPane>,
        wait: Duration,
    ) -> anyhow::Result<()> {
        let command = call.exact.clone().context("no command")?;
        let review = Review {
            conversation: call.conversation.clone(),
            tool: call.tool.clone(),
            summary: command.clone(),
            truncated: command.len() > MAX_SUMMARY || call.cwd.len() > MAX_CWD,
            cwd: call.cwd.clone(),
            expires_at: Utc::now() + chrono::Duration::from_std(wait)?,
            why: Why::Unknown,
            call: Some(call.id.clone()),
            prompt: true,
            more: Default::default(),
        };
        let submitted =
            (self.client.submit_prompt(review).await?).context("the panel does not take it")?;
        let on_screen = async {
            // Twice in a row, or a redraw would count as an answer.
            let mut missing = 0;
            while missing < 2 {
                tokio::time::sleep(PROMPT_EVERY).await;
                let there = calls.is_open(&call.id)
                    && look(panes).await.is_some_and(|p| p.asks_for(&command));
                missing = if there { 0 } else { missing + 1 };
            }
        };
        let approve = tokio::select! {
            () = on_screen => {
                tracing::info!("a prompt was answered in its terminal");
                return self.client.cancel(&submitted).await;
            }
            decision = timeout(wait, self.client.decision(&submitted)) => match decision {
                Ok(Ok(decision)) => Some(decision.approved),
                // Nobody answered: it is not run.
                _ => None,
            },
        };
        let answered = type_answer(panes, call, approve == Some(true)).await;
        if approve.is_none() {
            let did = match &answered {
                Ok(()) => Unanswered::NotRun,
                Err(_) => Unanswered::LeftToClient,
            };
            self.client.unanswered(&submitted, did);
        }
        answered
    }

    /// The operator's answer to `request`; `None` when the panel does not
    /// manage it.
    async fn review(
        &self,
        request: LocalRequest,
        expires_at: DateTime<Utc>,
    ) -> anyhow::Result<Option<HookDecision>> {
        let submitted = match self.client.submit(request.review(expires_at)).await? {
            Submission::Sent(submitted) => submitted,
            Submission::Unmanaged => return Ok(None),
            Submission::NotSent => return Ok(Some(HookDecision::Ask)),
        };
        let left = (expires_at - Utc::now()).to_std().unwrap_or_default();
        match timeout(left, self.client.decision(&submitted)).await {
            Ok(Ok(decision)) => Ok(Some(if decision.approved {
                HookDecision::AutoApprove
            } else {
                HookDecision::Deny {
                    reason: decision
                        .reason
                        .unwrap_or_else(|| "Denied by the Koine operator".into()),
                }
            })),
            // koined forgets a request at about the same moment.
            Ok(Err(e)) if Utc::now() + chrono::Duration::seconds(2) < expires_at => {
                self.client.unanswered(&submitted, Unanswered::LeftToClient);
                Err(e)
            }
            Ok(Err(_)) | Err(_) => {
                self.client.unanswered(&submitted, Unanswered::NotRun);
                Ok(Some(HookDecision::Deny {
                    reason: NOT_RUN.into(),
                }))
            }
        }
    }
}

async fn find(panes: &Arc<dyn FindPane>) -> Option<Box<dyn prompt::Pane>> {
    let panes = panes.clone();
    tokio::task::spawn_blocking(move || panes.find())
        .await
        .ok()
        .flatten()
}

/// Types the answer to the prompt of `call`, if it is still the one there.
async fn type_answer(panes: &Arc<dyn FindPane>, call: &Call, approve: bool) -> anyhow::Result<()> {
    let command = call.exact.as_deref().context("no command")?;
    let pane = (find(panes).await).context("the panel may no longer type here")?;
    prompt::answer(&*pane, command, approve).await
}

/// The text of the client's pane, if the panel may type there.
async fn screen(panes: &Arc<dyn FindPane>) -> Option<String> {
    find(panes).await?.screen().ok()
}

/// The prompt on it.
async fn look(panes: &Arc<dyn FindPane>) -> Option<Prompt> {
    Prompt::read(&screen(panes).await?)
}

async fn write_answer(stream: &mut UnixStream, answer: &HookDecision) {
    if let Ok(bytes) = serde_json::to_vec(answer) {
        let _ = timeout(LOCAL_IO_TIMEOUT, stream.write_all(&bytes)).await;
    }
}

#[cfg(test)]
mod tests;
