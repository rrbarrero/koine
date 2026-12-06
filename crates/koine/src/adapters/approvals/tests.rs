use super::*;
use koine_protocol::approval::ApprovalManagement;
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
    assert!(LocalRequest::from_hook(input("view_file"), &[], &[], 10).is_none());
    assert!(LocalRequest::from_hook(input("write_to_file"), &[], &[], 10).is_some());
    let custom = ["view_file".to_owned()];
    assert!(LocalRequest::from_hook(input("view_file"), &custom, &[], 10).is_some());
    assert!(LocalRequest::from_hook(input("run_command"), &custom, &[], 10).is_none());

    let mut payload = input("run_command");
    payload.tool_call.args = json!({"CommandLine": "😀".repeat(MAX_SUMMARY), "Cwd": "/chosen"});
    let request = LocalRequest::from_hook(payload, &[], &[], 10).unwrap();
    assert_eq!(request.cwd, "/chosen");
    assert_eq!(request.summary.len(), MAX_SUMMARY);
    assert!(request.truncated);
}

#[tokio::test]
async fn absent_socket_and_unmanaged_scope_are_silent() {
    let dir = directory();
    let request = || LocalRequest::from_hook(input("run_command"), &[], &[], 1).unwrap();
    assert_eq!(ask_socket(dir.path(), request()).await, None);

    let local = ApprovalSocket::bind(dir.path()).unwrap();
    assert!(ApprovalSocket::bind(dir.path()).is_err());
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
    let _local = ApprovalSocket::bind(dir.path()).unwrap();
    let request = LocalRequest::from_hook(input("run_command"), &[], &[], 1).unwrap();
    assert_eq!(ask_socket(dir.path(), request).await, None);
}

#[tokio::test]
async fn truncated_hooks_stay_local_and_eligible_hooks_share_a_management_lookup() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::{Json, Router, routing::get};

    use crate::testing::FakeBus;

    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let router = Router::new().route(
        "/api/v1/approvals/management",
        get(move || {
            let observed = observed.clone();
            async move {
                observed.fetch_add(1, Ordering::SeqCst);
                Json(ApprovalManagement::default())
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = format!("http://{}", listener.local_addr().unwrap());
    let http = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let dir = directory();
    let _bridge = ApprovalBridge::start(
        crate::testing::http(),
        &api,
        Secret::new("test-token".into()),
        SigningKey::from_bytes(&[3; 32]),
        Arc::new(FakeBus::new("me", Vec::new())),
        dir.path(),
    )
    .unwrap();

    let mut command = input("run_command");
    command.tool_call.args = json!({"CommandLine": "x".repeat(MAX_SUMMARY + 1)});
    let mut cwd = input("run_command");
    cwd.cwd = "x".repeat(MAX_CWD + 1);
    for payload in [command, cwd] {
        let req = LocalRequest::from_hook(payload, &[], &[], 2).unwrap();
        assert!(req.truncated);
        assert_eq!(ask_socket(dir.path(), req).await, None);
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    let eligible = || LocalRequest::from_hook(input("run_command"), &[], &[], 2).unwrap();
    let (a, b) = tokio::join!(
        ask_socket(dir.path(), eligible()),
        ask_socket(dir.path(), eligible()),
    );
    assert_eq!((a, b), (None, None));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    http.abort();
}

#[test]
fn reviews_cli_and_ide_tools_everything_with_a_star_but_never_koine_itself() {
    let none: [String; 0] = [];
    for tool in ["run_command", "write_file", "edit_file", "write_to_file"] {
        assert!(reviews(&none, &none, tool), "{tool}");
    }
    assert!(!reviews(&none, &none, "view_file"));
    let all = ["*".to_owned()];
    assert!(reviews(&all, &none, "view_file"));
    assert!(reviews(&all, &none, "invoke_subagent"));
    assert!(
        !reviews(&all, &none, "mcp_koine_wait_message"),
        "would block on itself"
    );
    let skip = ["view_file".to_owned()];
    assert!(!reviews(&all, &skip, "view_file"));
    assert!(!reviews(&none, &["run_command".to_owned()], "run_command"));
}

#[test]
fn each_project_gets_its_own_short_private_directory() {
    let state = tempfile::tempdir().unwrap();
    let a = project_dir(state.path(), Path::new("/srv/work/a"));
    let b = project_dir(state.path(), Path::new("/srv/work/b"));
    assert_ne!(a, b);
    assert_eq!(
        a,
        project_dir(state.path(), Path::new("/srv/work/a")),
        "stable"
    );
    assert_eq!(a.file_name().unwrap().len(), 16);
    create_dir(&a).unwrap();
    assert_eq!(
        std::fs::metadata(&a).unwrap().permissions().mode() & 0o777,
        0o700
    );
    check_directory(&a).unwrap();
}
