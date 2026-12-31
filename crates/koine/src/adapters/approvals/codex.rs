//! Codex PermissionRequest adapter for ordinary Bash prompts in interactive CLI threads.

use koine_protocol::confirmation;
use serde_json::{Value, json};

use super::*;
use crate::adapters::profiles::project_root;
use crate::adapters::targets::codex::{Rpc, codex_home};

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct RequestContext {
    session_cwd: PathBuf,
    turn_id: String,
}

#[derive(Clone)]
pub(super) struct Scope {
    home: PathBuf,
    root: PathBuf,
}

impl Scope {
    pub(super) fn new(home: PathBuf, root: PathBuf) -> anyhow::Result<Self> {
        Ok(Self {
            home: home.canonicalize()?,
            root,
        })
    }

    pub(super) fn socket_dir(&self, state: &Path) -> PathBuf {
        let mut hash = sha2::Sha256::new();
        hash.update(self.home.as_os_str().as_encoded_bytes());
        hash.update([0]);
        hash.update(self.root.as_os_str().as_encoded_bytes());
        state
            .join("approvals/codex")
            .join(hex::encode(&hash.finalize()[..8]))
    }

    /// Whether a loaded local CLI thread of this project owns the request,
    /// or why not (for the bridge's log).
    pub(super) async fn verify(
        &self,
        session: &str,
        context: &RequestContext,
    ) -> Result<(), String> {
        if !identifier(&context.turn_id) || !context.session_cwd.is_absolute() {
            return Err("malformed request context".into());
        }
        if !project_root(&context.session_cwd).is_ok_and(|root| root == self.root) {
            return Err("the session is in another project".into());
        }
        let verify = async {
            let mut rpc = Rpc::connect(&self.home).await?;
            rpc.call("thread/read", json!({"threadId": session})).await
        };
        let response = match timeout(LOCAL_IO_TIMEOUT, verify).await {
            Ok(Ok(response)) => response,
            Ok(Err(e)) => return Err(format!("Codex app-server could not read the thread: {e:#}")),
            Err(_) => return Err("Codex app-server did not answer in time".into()),
        };
        check_cli_thread(&response["thread"], session, &context.session_cwd)
    }
}

/// Whether `thread` is the root interactive CLI thread `session`, local,
/// in `session_cwd`, or which of those it is not.
fn check_cli_thread(thread: &Value, session: &str, session_cwd: &Path) -> Result<(), String> {
    // Codex 0.174's TUI also uses the local app-server transport, whose
    // session source is "vscode". Its originator still identifies the TUI.
    let interactive = thread["source"] == "cli"
        || (thread["source"] == "vscode" && thread["originator"] == "codex-tui");
    if thread["id"] != session || thread["sessionId"] != session {
        return Err(format!(
            "thread id {} / session {} is not {session}",
            thread["id"], thread["sessionId"]
        ));
    }
    if !interactive {
        return Err(format!(
            "not an interactive CLI thread (source {}, originator {})",
            thread["source"], thread["originator"]
        ));
    }
    if !thread["parentThreadId"].is_null() {
        return Err(format!(
            "a subagent thread (parent {})",
            thread["parentThreadId"]
        ));
    }
    // A TUI with its own in-process app-server (Codex 0.177) has the thread
    // loaded there, not in the shared one: this one reads it from disk,
    // without environments. Only a thread loaded elsewhere is refused.
    let local = match &thread["environments"] {
        Value::Null => true,
        Value::Array(environments) => {
            matches!(environments.as_slice(), [environment] if environment["environmentId"] == "local")
        }
        _ => false,
    };
    if !local {
        return Err(format!(
            "not a local thread (environments {})",
            thread["environments"]
        ));
    }
    let cwd = thread["cwd"]
        .as_str()
        .map(|cwd| Path::new(cwd).canonicalize());
    match cwd {
        Some(Ok(cwd)) if cwd == session_cwd => Ok(()),
        _ => Err(format!(
            "thread directory {} is not {}",
            thread["cwd"],
            session_cwd.display()
        )),
    }
}

#[derive(Deserialize)]
struct HookInput {
    hook_event_name: String,
    session_id: String,
    turn_id: String,
    cwd: PathBuf,
    permission_mode: String,
    tool_name: String,
    tool_input: Value,
}

fn identifier(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= MAX_IDENTIFIER
        && !value.chars().any(char::is_control)
}

/// Words that mark a command as carrying a secret. Such a command stays
/// with Codex: a redacted one would no longer show what is being approved.
const SECRET_WORDS: [&str; 6] = [
    "authorization:",
    "bearer ",
    "api_key",
    "api-key",
    "password",
    "token=",
];

fn mentions_secret(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    SECRET_WORDS.iter().any(|secret| lower.contains(secret))
}

impl HookInput {
    /// A short head for the hook's log line. Never the command.
    fn head(&self) -> String {
        format!(
            "{} {} conversation {}",
            self.hook_event_name, self.tool_name, self.session_id
        )
    }

    /// The panel request, or why this prompt stays in Codex's terminal.
    fn into_request(self, session_cwd: PathBuf, wait_seconds: u64) -> Result<LocalRequest, String> {
        if self.hook_event_name != "PermissionRequest" {
            return Err("not a PermissionRequest: left to Codex".into());
        }
        if self.tool_name != "Bash" {
            return Err("only shell commands go to the panel: left to Codex".into());
        }
        if self.permission_mode != "default" {
            return Err(format!(
                "permission mode {:?}: left to Codex",
                self.permission_mode
            ));
        }
        if !identifier(&self.turn_id) || !identifier(&self.session_id) || !self.cwd.is_absolute() {
            return Err("malformed session, turn or directory: left to Codex".into());
        }
        let command = self.tool_input["command"]
            .as_str()
            .filter(|command| !command.trim().is_empty())
            .ok_or("no command: left to Codex")?;
        // Never sent whole: only its covered form, for the record.
        let secret = mentions_secret(command);
        let command = if secret {
            confirmation::cover(command)
        } else {
            command.to_owned()
        };
        let command = command.as_str();
        let why = match self.tool_input.get("description") {
            Some(Value::String(r)) if r.starts_with("network-access ") => Why::Network,
            Some(Value::String(r)) if !r.trim().is_empty() => Why::OutsideSandbox,
            _ => Why::Unknown,
        };
        // Codex 0.174 sends its reason as `description`: "network-access
        // <target>" for network access, the agent's justification when it
        // asks to run outside the sandbox.
        let summary = match self.tool_input.get("description") {
            Some(Value::String(reason)) => match reason.strip_prefix("network-access ") {
                Some(target) => format!("[network access to {target}]\n{command}"),
                None if reason.trim().is_empty() || mentions_secret(reason) => command.to_owned(),
                None => {
                    let full = format!("{command}\n[outside the sandbox: {}]", reason.trim());
                    if full.len() <= MAX_SUMMARY {
                        full
                    } else {
                        command.to_owned()
                    }
                }
            },
            Some(Value::Null) | None => command.to_owned(),
            Some(_) => return Err("unexpected description: left to Codex".into()),
        };
        if summary.len() > MAX_SUMMARY {
            return Err(format!(
                "command longer than {MAX_SUMMARY} bytes: left to Codex"
            ));
        }
        let cwd = self
            .cwd
            .to_str()
            .ok_or("directory is not UTF-8: left to Codex")?
            .to_owned();
        let request = LocalRequest {
            tool: self.tool_name,
            conversation: self.session_id,
            summary,
            truncated: false,
            cwd,
            wait_seconds,
            codex: Some(RequestContext {
                session_cwd,
                turn_id: self.turn_id,
            }),
            claude: None,
            why,
            left: secret.then_some(Left::Secret),
            call: None,
        };
        if request.valid() {
            Ok(request)
        } else {
            Err("request out of limits: left to Codex".into())
        }
    }
}

/// Codex's own prompt has no answer: it shows when the hook gives none.
fn response(decision: HookDecision) -> Option<Value> {
    let decision = match decision {
        HookDecision::AutoApprove | HookDecision::Answered { .. } => {
            json!({"behavior": "allow"})
        }
        HookDecision::Deny { reason } => json!({"behavior": "deny", "message": reason}),
        HookDecision::Ask => return None,
    };
    Some(
        json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": decision}}),
    )
}

/// koine's own MCP tools, as Codex names them: never refused for quota.
const OWN_TOOLS_PREFIX: &str = "mcp__koine__";

/// The `PreToolUse` answer while the bridge of `dir` marks a quota pause:
/// every tool but koine's own is refused.
fn quota_refusal(
    input: &HookInput,
    dir: &Path,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<Value> {
    if input.hook_event_name != "PreToolUse" || input.tool_name.starts_with(OWN_TOOLS_PREFIX) {
        return None;
    }
    let (pause, subtask) = active_mark(dir, now)?;
    Some(json!({"hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": "deny",
        "permissionDecisionReason": tool_refusal(&pause, subtask.as_deref(), now),
    }}))
}

/// A `PostToolUse` or `Stop` payload, as far as it matters here.
#[derive(Deserialize)]
struct EndEvent {
    hook_event_name: String,
    session_id: String,
    #[serde(default)]
    tool_name: String,
    #[serde(default)]
    tool_input: Value,
}

/// An id for a call, the same in every hook of it: a `PermissionRequest`
/// has none, and adds a description to the input.
fn call_id(session: &str, tool: &str, input: &Value) -> String {
    let mut input = input.clone();
    if let Some(fields) = input.as_object_mut() {
        fields.remove("description");
    }
    let text = format!("{session}\n{tool}\n{input}");
    hex::encode(&sha2::Sha256::digest(text)[..16])
}

/// The prompt that Codex shows after `input`, for the bridge.
fn prompt_event(input: &HookInput) -> CallEvent {
    CallEvent::Opened {
        call: Call {
            id: call_id(&input.session_id, &input.tool_name, &input.tool_input),
            conversation: input.session_id.clone(),
            tool: input.tool_name.clone(),
            command: input.tool_input["command"]
                .as_str()
                .map(confirmation::cover),
            nature: Nature::Asks,
            approved: false,
            exact: None,
            cwd: String::new(),
        },
    }
}

/// Tells the bridge that a call or a turn ended. `false` for any other
/// payload.
async fn told_end(bytes: &[u8], dir: impl Fn() -> Option<PathBuf>) -> bool {
    let Ok(input) = serde_json::from_slice::<EndEvent>(bytes) else {
        return false;
    };
    let event = match input.hook_event_name.as_str() {
        "PostToolUse" => CallEvent::Closed {
            id: call_id(&input.session_id, &input.tool_name, &input.tool_input),
        },
        "Stop" => CallEvent::Stopped {
            conversation: input.session_id,
        },
        _ => return false,
    };
    if let Some(dir) = dir() {
        tell_calls(&dir, &event).await;
    }
    if input.hook_event_name == "Stop" {
        // Codex wants JSON from this one.
        let _ = io::stdout().lock().write_all(b"{}\n");
    }
    true
}

/// The socket's directory for the session this hook runs in.
fn session_dir(state: &Path) -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok()?.canonicalize().ok()?;
    let scope = Scope::new(codex_home()?, project_root(&cwd).ok()?).ok()?;
    Some(scope.socket_dir(state))
}

/// Handles one Codex hook: `PermissionRequest` asks the operator about a
/// Bash command, `PreToolUse` refuses tools while the agent is paused for
/// quota, and `PostToolUse` and `Stop` say that a prompt is over. Empty stdout delegates to Codex. Each call leaves one line in
/// `<state>/logs/hooks/codex.log`.
pub async fn hook(wait_seconds: u64) {
    let mut bytes = Vec::new();
    let _ = io::stdin()
        .lock()
        .take(MAX_HOOK_BYTES)
        .read_to_end(&mut bytes);
    let state = crate::adapters::quota::default_state_dir();
    if told_end(&bytes, || session_dir(state.as_deref()?)).await {
        return;
    }
    let log = |line: &str| client_hook_log(state.as_deref(), "codex", line);
    let input = match serde_json::from_slice::<HookInput>(&bytes) {
        Ok(input) => input,
        Err(e) => {
            log(&format!(
                "unreadable payload ({e}); fields: {}",
                payload_fields(&bytes)
            ));
            return;
        }
    };
    let head = input.head();
    let asks = input.hook_event_name == "PermissionRequest";
    let event = if asks {
        prompt_event(&input)
    } else {
        CallEvent::Turn {
            conversation: input.session_id.clone(),
        }
    };
    let (answer, why) = traced_hook(input, state.as_deref(), wait_seconds).await;
    // With no answer Codex asks in its terminal.
    if (!asks || answer.is_none())
        && let Some(dir) = state.as_deref().and_then(session_dir)
    {
        tell_calls(&dir, &event).await;
    }
    log(&format!("{head}: {why}"));
    if let Some(answer) = answer {
        let _ = serde_json::to_writer(io::stdout().lock(), &answer);
        let _ = io::stdout().write_all(b"\n");
    }
}

/// The hook's answer, and why it gave that one (for its log).
async fn traced_hook(
    input: HookInput,
    state: Option<&Path>,
    wait_seconds: u64,
) -> (Option<Value>, String) {
    // Codex puts the action's effective cwd in the payload, but launches
    // the hook in the session's cwd. Route by the latter.
    let Ok(session_cwd) = std::env::current_dir().and_then(|cwd| cwd.canonicalize()) else {
        return (None, "no working directory: left to Codex".into());
    };
    let Some(state) = state else {
        return (None, "no state directory: left to Codex".into());
    };
    let Some(home) = codex_home() else {
        return (None, "no Codex home: left to Codex".into());
    };
    let Ok(root) = project_root(&session_cwd) else {
        return (
            None,
            format!("{} is in no project: left to Codex", session_cwd.display()),
        );
    };
    let dir = match Scope::new(home, root) {
        Ok(scope) => scope.socket_dir(state),
        Err(e) => return (None, format!("Codex home unreadable ({e}): left to Codex")),
    };
    if input.hook_event_name == "PreToolUse" {
        return match quota_refusal(&input, &dir, chrono::Utc::now()) {
            Some(answer) => (Some(answer), "refused: paused for quota".into()),
            None => (None, "not paused: left to Codex".into()),
        };
    }
    let request = match input.into_request(session_cwd, wait_seconds) {
        Ok(request) => request,
        Err(why) => return (None, why),
    };
    if request.left.is_some() {
        super::tell_left(&dir, request).await;
        return (
            None,
            "the command looks like it carries a secret: left to Codex".into(),
        );
    }
    match ask_socket(&dir, request).await {
        Ok(Some(decision)) => {
            let verdict = match &decision {
                HookDecision::AutoApprove | HookDecision::Answered { .. } => {
                    "approved in the panel"
                }
                HookDecision::Deny { reason } if reason == NOT_RUN => {
                    "nobody answered in time: not run"
                }
                HookDecision::Deny { .. } => "denied in the panel",
                HookDecision::Ask => "it could not go to the panel (see the bridge's log): left to Codex",
            };
            (response(decision), verdict.into())
        }
        Ok(None) => (
            None,
            "the bridge gave no decision (unmanaged, unverified thread or panel unavailable; see the bridge log): left to Codex".into(),
        ),
        Err(why) => (None, format!("{why}: left to Codex")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prompt_and_its_end_are_the_same_call() {
        let id = |input: Value| call_id("s1", "Bash", &input);
        let asked = id(json!({"command": "git push", "description": "to publish"}));
        assert_eq!(asked, id(json!({"command": "git push"})));
        assert_ne!(asked, id(json!({"command": "git pull"})));
        assert_ne!(
            asked,
            call_id("s2", "Bash", &json!({"command": "git push"}))
        );
    }

    #[tokio::test]
    async fn the_end_of_a_call_is_not_taken_for_another_hook() {
        let none = || None;
        for event in ["PostToolUse", "Stop"] {
            let payload = json!({"hook_event_name": event, "session_id": "s1", "turn_id": "t"});
            assert!(told_end(payload.to_string().as_bytes(), none).await);
        }
        let asks = json!({"hook_event_name": "PermissionRequest", "session_id": "s1"});
        assert!(!told_end(asks.to_string().as_bytes(), none).await);
    }

    #[test]
    fn pre_tool_use_refuses_tools_but_koines_own_while_paused() {
        use crate::adapters::quota_reserve::PauseFile;
        use crate::ports::PauseMarker;
        let dir = tempfile::tempdir().unwrap();
        let input = |tool: &str| -> HookInput {
            serde_json::from_value(json!({
                "hook_event_name": "PreToolUse",
                "session_id": "thread-1",
                "turn_id": "turn-1",
                "cwd": "/workspace/action",
                "permission_mode": "bypassPermissions",
                "model": "gpt-5",
                "tool_name": tool,
                "tool_use_id": "call-1",
                "transcript_path": null,
                "tool_input": {"command": "cargo test"}
            }))
            .unwrap()
        };
        let now = chrono::Utc::now();
        assert_eq!(quota_refusal(&input("Bash"), dir.path(), now), None);
        PauseFile::new(dir.path())
            .mark(
                Some(&koine_protocol::QuotaPause {
                    since: now,
                    until: None,
                    windows: vec!["7d".into()],
                }),
                Some("tk-0a1b2c3d-2"),
            )
            .unwrap();
        for tool in ["Bash", "apply_patch", "mcp__github__create_issue"] {
            let answer = quota_refusal(&input(tool), dir.path(), now).expect(tool);
            let output = &answer["hookSpecificOutput"];
            assert_eq!(output["hookEventName"], "PreToolUse");
            assert_eq!(output["permissionDecision"], "deny");
            assert!(
                output["permissionDecisionReason"]
                    .as_str()
                    .unwrap()
                    .contains("paused for quota: 7d below the reserve")
            );
            let reason = output["permissionDecisionReason"].as_str().unwrap();
            assert!(
                reason.contains("Subtask tk-0a1b2c3d-2 is paused with you")
                    && reason.contains("hand_off_subtask"),
                "{reason}"
            );
        }
        assert_eq!(
            quota_refusal(&input("mcp__koine__send"), dir.path(), now),
            None
        );
    }

    fn input() -> Value {
        // Codex 0.174 sends the effective tool directory as cwd.
        json!({
            "hook_event_name": "PermissionRequest",
            "session_id": "thread-1",
            "turn_id": "turn-1",
            "cwd": "/workspace/action",
            "permission_mode": "default",
            "tool_name": "Bash",
            "tool_input": {"command": "echo probe", "description": null}
        })
    }

    fn parse(value: Value) -> Option<LocalRequest> {
        serde_json::from_value::<HookInput>(value)
            .unwrap()
            .into_request("/workspace/project".into(), 10)
            .ok()
    }

    #[test]
    fn preserves_only_the_action_and_its_review_context() {
        let request = parse(input()).unwrap();
        assert_eq!(request.tool, "Bash");
        assert_eq!(request.conversation, "thread-1");
        assert_eq!(request.summary, "echo probe");
        assert_eq!(request.cwd, "/workspace/action");
        let context = request.codex.unwrap();
        assert_eq!(context.session_cwd, Path::new("/workspace/project"));
        assert_eq!(context.turn_id, "turn-1");
    }

    #[test]
    fn unsupported_or_incomplete_requests_stay_native() {
        for (field, replacement) in [
            ("hook_event_name", json!("PreToolUse")),
            ("tool_name", json!("apply_patch")),
            ("permission_mode", json!("dontAsk")),
            ("session_id", json!("")),
            ("turn_id", json!("")),
            ("cwd", json!("relative")),
            ("tool_input", json!({"command": "pwd", "description": 7})),
            (
                "tool_input",
                json!({"command": "x".repeat(MAX_SUMMARY + 1)}),
            ),
        ] {
            let mut payload = input();
            payload[field] = replacement;
            assert!(parse(payload).is_none(), "{field}");
        }
    }

    #[test]
    fn network_and_sandbox_escalation_prompts_go_to_the_panel_marked() {
        // Codex 0.174 reuses the Bash payload for both: `description` is
        // "network-access <target>" or the agent's justification.
        let mut network = input();
        network["tool_input"] = json!({"command": "curl https://example.test", "description": "network-access https://example.test:443"});
        assert_eq!(
            parse(network).unwrap().summary,
            "[network access to https://example.test:443]\ncurl https://example.test"
        );
        let mut escalation = input();
        escalation["tool_input"] =
            json!({"command": "cargo build", "description": "needs to write ~/.cargo"});
        assert_eq!(
            parse(escalation).unwrap().summary,
            "cargo build\n[outside the sandbox: needs to write ~/.cargo]"
        );
        let mut long = input();
        long["tool_input"] =
            json!({"command": "cargo build", "description": "x".repeat(MAX_SUMMARY)});
        assert_eq!(parse(long).unwrap().summary, "cargo build");
    }

    #[test]
    fn says_why_a_prompt_stays_in_codex_without_the_command() {
        let why = |field: &str, value: Value| {
            let mut payload = input();
            payload[field] = value;
            serde_json::from_value::<HookInput>(payload)
                .unwrap()
                .into_request("/workspace/project".into(), 10)
                .unwrap_err()
        };
        assert_eq!(
            why("tool_name", json!("apply_patch")),
            "only shell commands go to the panel: left to Codex"
        );
        assert_eq!(
            why("permission_mode", json!("bypassPermissions")),
            "permission mode \"bypassPermissions\": left to Codex"
        );
    }

    #[test]
    fn a_command_with_a_secret_goes_covered_and_only_for_the_record() {
        for command in [
            "TOKEN=hunter2 echo probe",
            "curl -H 'Authorization: hunter2' example.test",
        ] {
            let mut payload = input();
            payload["tool_input"] = json!({"command": command});
            let request = parse(payload).unwrap();
            assert_eq!(request.left, Some(Left::Secret));
            assert!(!request.summary.contains("hunter2"), "{}", request.summary);
        }
        let request = parse(input()).unwrap();
        assert_eq!(request.left, None);
    }

    #[test]
    fn says_why_codex_asks_when_it_tells() {
        for (description, why) in [
            (json!("network-access https://a.test:443"), Why::Network),
            (json!("needs to write"), Why::OutsideSandbox),
            (json!(null), Why::Unknown),
        ] {
            let mut payload = input();
            payload["tool_input"] = json!({"command": "ls", "description": description});
            assert_eq!(parse(payload).unwrap().why, why, "{description}");
        }
    }

    #[test]
    fn verifies_interactive_thread_origin_and_directory() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().canonicalize().unwrap();
        let thread = json!({
            "id": "a", "sessionId": "a", "source": "cli", "cwd": cwd,
            "parentThreadId": null, "environments": [{"environmentId": "local"}]
        });
        assert_eq!(check_cli_thread(&thread, "a", &cwd), Ok(()));
        let why = |thread: &Value, session: &str, cwd: &Path| {
            check_cli_thread(thread, session, cwd).unwrap_err()
        };
        assert!(why(&thread, "b", &cwd).starts_with("thread id"));
        assert!(why(&thread, "a", Path::new("/other")).starts_with("thread directory"));
        for (field, value, reason) in [
            ("source", json!("exec"), "not an interactive"),
            ("parentThreadId", json!("root"), "a subagent"),
            (
                "environments",
                json!([{"environmentId": "remote"}]),
                "not a local",
            ),
            ("environments", json!([]), "not a local"),
        ] {
            let mut wrong = thread.clone();
            wrong[field] = value;
            let reason_given = why(&wrong, "a", &cwd);
            assert!(reason_given.starts_with(reason), "{field}: {reason_given}");
        }
        let mut tui = thread.clone();
        tui["source"] = json!("vscode");
        assert!(check_cli_thread(&tui, "a", &cwd).is_err());
        tui["originator"] = json!("codex-tui");
        assert_eq!(check_cli_thread(&tui, "a", &cwd), Ok(()));
        // Codex 0.177's TUI loads the thread in its own process: the shared
        // app-server reads it from disk, with no environments.
        let mut unloaded = thread;
        unloaded["environments"] = Value::Null;
        unloaded["originator"] = json!("codex-tui");
        assert_eq!(check_cli_thread(&unloaded, "a", &cwd), Ok(()));
    }

    #[test]
    fn socket_paths_isolate_clients_projects_and_codex_homes() {
        let state = tempfile::tempdir().unwrap();
        let home_a = tempfile::tempdir().unwrap();
        let home_b = tempfile::tempdir().unwrap();
        let root = PathBuf::from("/workspace/project");
        let a = Scope::new(home_a.path().to_owned(), root.clone()).unwrap();
        let b = Scope::new(home_b.path().to_owned(), root.clone()).unwrap();
        let c = Scope::new(home_a.path().to_owned(), "/workspace/other".into()).unwrap();
        assert_ne!(a.socket_dir(state.path()), b.socket_dir(state.path()));
        assert_ne!(a.socket_dir(state.path()), c.socket_dir(state.path()));
        assert_ne!(a.socket_dir(state.path()), project_dir(state.path(), &root));
        assert_eq!(a.socket_dir(state.path()).file_name().unwrap().len(), 16);
    }
}
