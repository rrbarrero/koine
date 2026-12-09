//! Codex PermissionRequest adapter for ordinary Bash prompts in interactive CLI threads.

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

    pub(super) async fn matches(&self, session: &str, context: &RequestContext) -> bool {
        if !identifier(&context.turn_id)
            || !context.session_cwd.is_absolute()
            || !project_root(&context.session_cwd).is_ok_and(|root| root == self.root)
        {
            return false;
        }
        let verify = async {
            let mut rpc = Rpc::connect(&self.home).await?;
            rpc.call("thread/read", json!({"threadId": session})).await
        };
        let Ok(Ok(response)) = timeout(LOCAL_IO_TIMEOUT, verify).await else {
            return false;
        };
        matches_cli_thread(&response["thread"], session, &context.session_cwd)
    }
}

fn matches_cli_thread(thread: &Value, session: &str, session_cwd: &Path) -> bool {
    // Codex 0.174's TUI also uses the local app-server transport, whose
    // session source is "vscode". Its originator still identifies the TUI.
    let interactive = thread["source"] == "cli"
        || (thread["source"] == "vscode" && thread["originator"] == "codex-tui");
    thread["id"] == session
        && thread["sessionId"] == session
        && interactive
        && thread["parentThreadId"].is_null()
        && matches!(thread["environments"].as_array().map(Vec::as_slice),
            Some([environment]) if environment["environmentId"] == "local")
        && thread["cwd"].as_str().is_some_and(|cwd| {
            Path::new(cwd)
                .canonicalize()
                .is_ok_and(|cwd| cwd == session_cwd)
        })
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

impl HookInput {
    fn into_request(self, session_cwd: PathBuf, wait_seconds: u64) -> Option<LocalRequest> {
        if self.hook_event_name != "PermissionRequest"
            || self.tool_name != "Bash"
            || self.permission_mode != "default"
            || !identifier(&self.turn_id)
            || !identifier(&self.session_id)
            || !self.cwd.is_absolute()
        {
            return None;
        }
        // Codex 0.174 uses the same Bash hook for network approvals and
        // distinguishes those via the native description.
        match self.tool_input.get("description") {
            Some(Value::String(reason)) if reason.starts_with("network-access ") => return None,
            Some(Value::String(_) | Value::Null) | None => {}
            Some(_) => return None,
        }
        let command = self.tool_input["command"].as_str()?;
        let lower = command.to_ascii_lowercase();
        if command.trim().is_empty()
            || [
                "authorization:",
                "bearer ",
                "api_key",
                "api-key",
                "password",
                "token=",
            ]
            .iter()
            .any(|secret| lower.contains(secret))
        {
            // A redacted command would no longer show the action being approved.
            return None;
        }
        let request = LocalRequest {
            tool: self.tool_name,
            conversation: self.session_id,
            summary: command.to_owned(),
            truncated: false,
            cwd: self.cwd.to_str()?.to_owned(),
            wait_seconds,
            codex: Some(RequestContext {
                session_cwd,
                turn_id: self.turn_id,
            }),
        };
        request.valid().then_some(request)
    }
}

fn response(decision: HookDecision) -> Value {
    let decision = match decision {
        HookDecision::AutoApprove => json!({"behavior": "allow"}),
        HookDecision::Deny { reason } => json!({"behavior": "deny", "message": reason}),
    };
    json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": decision}})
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

/// Handles one Codex hook: `PermissionRequest` asks the operator about a
/// Bash command, `PreToolUse` refuses tools while the agent is paused for
/// quota. Empty stdout delegates to Codex.
pub async fn hook(wait_seconds: u64) {
    let input = {
        let stdin = io::stdin().lock().take(MAX_HOOK_BYTES);
        HookInput::deserialize(&mut serde_json::Deserializer::from_reader(stdin)).ok()
    };
    let Some(input) = input else { return };
    // Codex puts the action's effective cwd in the payload, but launches
    // the hook in the session's cwd. Route by the latter.
    let Ok(session_cwd) = std::env::current_dir().and_then(|cwd| cwd.canonicalize()) else {
        return;
    };
    if input.hook_event_name == "PreToolUse" {
        let dir = (|| {
            let state = crate::adapters::quota::default_state_dir()?;
            let scope = Scope::new(codex_home()?, project_root(&session_cwd).ok()?).ok()?;
            Some(scope.socket_dir(&state))
        })();
        if let Some(answer) = dir.and_then(|dir| quota_refusal(&input, &dir, chrono::Utc::now())) {
            let _ = serde_json::to_writer(io::stdout().lock(), &answer);
            let _ = io::stdout().write_all(b"\n");
        }
        return;
    }
    let Some(request) = input.into_request(session_cwd, wait_seconds) else {
        return;
    };
    let Some(context) = request.codex.as_ref() else {
        return;
    };
    let Some(state) = crate::adapters::quota::default_state_dir() else {
        return;
    };
    let Some(home) = codex_home() else { return };
    let Ok(root) = project_root(&context.session_cwd) else {
        return;
    };
    let Ok(scope) = Scope::new(home, root) else {
        return;
    };
    if let Some(decision) = ask_socket(&scope.socket_dir(&state), request).await {
        let _ = serde_json::to_writer(io::stdout().lock(), &response(decision));
        let _ = io::stdout().write_all(b"\n");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            (
                "tool_input",
                json!({"command": "pwd", "description": "network-access example.test"}),
            ),
            (
                "tool_input",
                json!({"command": "x".repeat(MAX_SUMMARY + 1)}),
            ),
            ("tool_input", json!({"command": "TOKEN=example echo probe"})),
        ] {
            let mut payload = input();
            payload[field] = replacement;
            assert!(parse(payload).is_none(), "{field}");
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
        assert!(matches_cli_thread(&thread, "a", &cwd));
        assert!(!matches_cli_thread(&thread, "b", &cwd));
        assert!(!matches_cli_thread(&thread, "a", Path::new("/other")));
        for (field, value) in [
            ("source", json!("exec")),
            ("parentThreadId", json!("root")),
            ("environments", json!([{"environmentId": "remote"}])),
        ] {
            let mut wrong = thread.clone();
            wrong[field] = value;
            assert!(!matches_cli_thread(&wrong, "a", &cwd));
        }
        let mut tui = thread;
        tui["source"] = json!("vscode");
        assert!(!matches_cli_thread(&tui, "a", &cwd));
        tui["originator"] = json!("codex-tui");
        assert!(matches_cli_thread(&tui, "a", &cwd));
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
