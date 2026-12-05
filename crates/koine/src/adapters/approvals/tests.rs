use super::*;
use serde_json::json;

fn input(tool: &str) -> HookInput {
    serde_json::from_value(json!({
        "hookEventName": "PreToolUse",
        "conversationId": "conversation",
        "cwd": "/workspace",
        "toolCall": { "id": "call", "name": tool, "args": {"CommandLine": "echo hi"} }
    }))
    .unwrap()
}

fn directory() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), Permissions::from_mode(0o700)).unwrap();
    dir
}

#[test]
fn filters_tools_and_bounds_arguments_without_splitting_unicode() {
    assert!(LocalRequest::from_hook(input("view_file"), &[], 10).is_none());
    assert!(LocalRequest::from_hook(input("write_to_file"), &[], 10).is_some());
    let custom = ["view_file".to_owned()];
    assert!(LocalRequest::from_hook(input("view_file"), &custom, 10).is_some());
    assert!(LocalRequest::from_hook(input("run_command"), &custom, 10).is_none());

    let mut payload = input("run_command");
    payload.tool_call.args = json!({"CommandLine": "😀".repeat(MAX_SUMMARY), "Cwd": "/chosen"});
    let request = LocalRequest::from_hook(payload, &[], 10).unwrap();
    assert_eq!(request.cwd, "/chosen");
    assert_eq!(request.summary.len(), MAX_SUMMARY);
    assert!(request.truncated);
}

#[tokio::test]
async fn absent_socket_and_unmanaged_scope_are_silent() {
    let dir = directory();
    let request = || LocalRequest::from_hook(input("run_command"), &[], 1).unwrap();
    assert_eq!(ask_socket(dir.path(), request()).await, None);

    let local = LocalSocket::bind(dir.path()).unwrap();
    assert!(LocalSocket::bind(dir.path()).is_err());
    let marker = async {
        let (stream, _) = local.listener.accept().await.unwrap();
        let mut bytes = Vec::new();
        stream
            .take(MAX_SOCKET_BYTES)
            .read_to_end(&mut bytes)
            .await
            .unwrap();
        let request: LocalRequest = serde_json::from_slice(&bytes).unwrap();
        assert!(!ApprovalManagement::default().manages(&request.conversation));
        // An unmanaged bridge closes its side without a decision.
    };
    let (answer, ()) = tokio::join!(ask_socket(dir.path(), request()), marker);
    assert_eq!(answer, None);
}

#[tokio::test]
async fn bridge_timeout_leaves_the_native_policy_in_control() {
    let dir = directory();
    let _local = LocalSocket::bind(dir.path()).unwrap();
    let request = LocalRequest::from_hook(input("run_command"), &[], 1).unwrap();
    assert_eq!(ask_socket(dir.path(), request).await, None);
}
