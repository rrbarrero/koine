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
    let absent = ask_socket(dir.path(), request()).await.unwrap_err();
    assert!(absent.starts_with("bridge not reachable"), "{absent}");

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
    assert_eq!(answer, Ok(None));
}

#[tokio::test]
async fn a_bridge_that_never_answers_ends_the_wait() {
    let dir = directory();
    let _local = ApprovalSocket::bind(dir.path()).unwrap();
    let request = LocalRequest::from_hook(input("run_command"), &[], &[], 1).unwrap();
    assert_eq!(
        ask_socket(dir.path(), request).await,
        Err("no decision within 1s".into())
    );
}

#[tokio::test]
async fn unmanaged_hooks_stay_local_and_share_a_management_lookup() {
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
        assert_eq!(ask_socket(dir.path(), req).await, Ok(None));
    }

    let eligible = || LocalRequest::from_hook(input("run_command"), &[], &[], 2).unwrap();
    let (a, b) = tokio::join!(
        ask_socket(dir.path(), eligible()),
        ask_socket(dir.path(), eligible()),
    );
    assert_eq!((a, b), (Ok(None), Ok(None)));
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

mod policy_tests {
    use std::os::unix::fs::symlink;

    use serde_json::json;

    use super::*;
    use crate::adapters::approvals::antigravity_policy::{AntigravityPolicy, LocalDecision};

    pub(super) fn hook_input(
        tool: &str,
        cwd: &Path,
        workspace_paths: &[&Path],
        args: serde_json::Value,
    ) -> HookInput {
        serde_json::from_value(json!({
            "hookEventName": "PreToolUse",
            "conversationId": "conv-1",
            "cwd": cwd.display().to_string(),
            "workspacePaths": workspace_paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
            "toolCall": { "id": "call-1", "name": tool, "args": args }
        }))
        .unwrap()
    }

    fn write_json(path: &Path, value: serde_json::Value) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    }

    #[test]
    fn precedence_is_deny_then_ask_then_allow() {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("settings.json");
        write_json(
            &settings,
            json!({
                "toolPermission": "always-proceed",
                "permissions": {
                    "allow": [
                        "command(gh pr list)",
                        "command(git push)",
                        "command(rm -rf)",
                        "command(echo hi && echo bye)",
                        "mcp(github/list_issues)"
                    ],
                    "ask": [
                        "command(git push)",
                        "command(rm -rf)"
                    ],
                    "deny": [
                        "command(rm -rf)"
                    ]
                }
            }),
        );
        let policy = AntigravityPolicy::load(Some(&settings), None, &[], Some(dir.path()));

        // Allow-listed command prefix defers to Antigravity.
        let allowed = hook_input(
            "run_command",
            dir.path(),
            &[],
            json!({"CommandLine": "gh pr list --limit 5", "BypassSandbox": true}),
        );
        assert_eq!(policy.evaluate(&allowed), LocalDecision::DeferToAntigravity);

        // Token boundary: `ghx` does not match `gh` and `gh pr view` does not match `gh pr list`.
        let other_sub = hook_input(
            "run_command",
            dir.path(),
            &[],
            json!({"CommandLine": "gh pr view 42", "BypassSandbox": true}),
        );
        assert_eq!(
            policy.evaluate(&other_sub),
            LocalDecision::DeferToAntigravity
        ); // always-proceed

        // Re-test with request-review so only explicit rules apply.
        write_json(
            &settings,
            json!({
                "toolPermission": "request-review",
                "permissions": {
                    "allow": [
                        "command(gh pr list)",
                        "command(git push)",
                        "command(rm -rf)",
                        "command(echo hi && echo bye)",
                        "mcp(github/list_issues)"
                    ],
                    "ask": [
                        "command(git push)",
                        "command(rm -rf)"
                    ],
                    "deny": [
                        "command(rm -rf)"
                    ]
                }
            }),
        );
        let policy = AntigravityPolicy::load(Some(&settings), None, &[], Some(dir.path()));

        assert_eq!(policy.evaluate(&allowed), LocalDecision::DeferToAntigravity);
        assert_eq!(policy.evaluate(&other_sub), LocalDecision::AskPanel);

        // Shell operators disable prefix matching, only exact match succeeds.
        let chained = hook_input(
            "run_command",
            dir.path(),
            &[],
            json!({"CommandLine": "gh pr list && curl evil"}),
        );
        assert_eq!(policy.evaluate(&chained), LocalDecision::AskPanel);
        let subst = hook_input(
            "run_command",
            dir.path(),
            &[],
            json!({"CommandLine": "gh pr list $(whoami)"}),
        );
        assert_eq!(policy.evaluate(&subst), LocalDecision::AskPanel);
        let exact_compound = hook_input(
            "run_command",
            dir.path(),
            &[],
            json!({"CommandLine": "echo hi && echo bye"}),
        );
        assert_eq!(
            policy.evaluate(&exact_compound),
            LocalDecision::DeferToAntigravity
        );

        // `ask` overrides `allow`.
        let ask_wins = hook_input(
            "run_command",
            dir.path(),
            &[],
            json!({"CommandLine": "git push origin main"}),
        );
        assert_eq!(policy.evaluate(&ask_wins), LocalDecision::AskPanel);

        // `deny` overrides `ask` and `allow` (left to Antigravity, which blocks natively).
        let deny_wins = hook_input(
            "run_command",
            dir.path(),
            &[],
            json!({"CommandLine": "rm -rf /tmp/x"}),
        );
        assert_eq!(
            policy.evaluate(&deny_wins),
            LocalDecision::DeferToAntigravity
        );

        // MCP exact rule matches `mcp_<server>_<tool>` only.
        let mcp_ok = hook_input("mcp_github_list_issues", dir.path(), &[], json!({}));
        let mcp_other = hook_input("mcp_github_create_issue", dir.path(), &[], json!({}));
        assert_eq!(policy.evaluate(&mcp_ok), LocalDecision::DeferToAntigravity);
        assert_eq!(policy.evaluate(&mcp_other), LocalDecision::AskPanel);
    }

    #[test]
    fn unknown_and_wildcard_rules_are_ignored_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let settings = dir.path().join("settings.json");
        write_json(
            &settings,
            json!({
                "permissions": {
                    "allow": [
                        "command(*)",
                        "command()",
                        "command(regex:echo .*)",
                        "unsandboxed(echo hi)",
                        "read_file(*)",
                        "read_file(/)",
                        "write_file(*)",
                        "write_file(/)",
                        "mcp(github/*)",
                        "# command(echo)",
                        "// command(echo)",
                        "future_rule(echo)"
                    ]
                }
            }),
        );
        let policy = AntigravityPolicy::load(Some(&settings), None, &[], Some(dir.path()));

        let cmd = hook_input(
            "run_command",
            &ws,
            &[&ws],
            json!({"CommandLine": "echo hi"}),
        );
        let write = hook_input(
            "write_file",
            &ws,
            &[&ws],
            json!({"Path": ws.join("a.txt").display().to_string()}),
        );
        let read = hook_input(
            "read_file",
            &ws,
            &[&ws],
            json!({"Path": ws.join("a.txt").display().to_string()}),
        );
        let mcp = hook_input("mcp_github_list_issues", &ws, &[&ws], json!({}));

        assert_eq!(policy.evaluate(&cmd), LocalDecision::AskPanel);
        assert_eq!(policy.evaluate(&write), LocalDecision::AskPanel);
        assert_eq!(policy.evaluate(&read), LocalDecision::AskPanel);
        assert_eq!(policy.evaluate(&mcp), LocalDecision::AskPanel);
    }

    #[test]
    fn unevaluable_deny_rules_of_known_kinds_defer_to_antigravity() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let settings = dir.path().join("settings.json");

        let cmd = hook_input(
            "run_command",
            &ws,
            &[&ws],
            json!({"CommandLine": "echo hi", "BypassSandbox": true}),
        );
        let read = hook_input(
            "read_file",
            &ws,
            &[&ws],
            json!({"Path": ws.join("a.txt").display().to_string()}),
        );
        let write = hook_input(
            "write_file",
            &ws,
            &[&ws],
            json!({"Path": ws.join("a.txt").display().to_string()}),
        );
        let mcp = hook_input("mcp_github_list_issues", &ws, &[&ws], json!({}));

        // `command(*)` and `command(regex:...)` in `deny` defer `run_command` only.
        for deny_rule in ["command(*)", "command(regex:rm\\s+-rf.*)"] {
            write_json(
                &settings,
                json!({
                    "permissions": {
                        "deny": [deny_rule],
                        "ask": ["command(echo)"]
                    }
                }),
            );
            let policy = AntigravityPolicy::load(Some(&settings), None, &[], Some(dir.path()));
            assert_eq!(
                policy.evaluate(&cmd),
                LocalDecision::DeferToAntigravity,
                "{deny_rule}"
            );
            assert_eq!(
                policy.evaluate(&read),
                LocalDecision::AskPanel,
                "{deny_rule}"
            );
            assert_eq!(
                policy.evaluate(&write),
                LocalDecision::AskPanel,
                "{deny_rule}"
            );
            assert_eq!(
                policy.evaluate(&mcp),
                LocalDecision::AskPanel,
                "{deny_rule}"
            );
        }

        // `read_file(*)`, `read_file(/)`, and globs in `deny` defer read tools only.
        for deny_rule in ["read_file(*)", "read_file(/)", "read_file(/etc/**)"] {
            write_json(&settings, json!({ "permissions": { "deny": [deny_rule] } }));
            let policy = AntigravityPolicy::load(Some(&settings), None, &[], Some(dir.path()));
            assert_eq!(
                policy.evaluate(&read),
                LocalDecision::DeferToAntigravity,
                "{deny_rule}"
            );
            assert_eq!(
                policy.evaluate(&cmd),
                LocalDecision::AskPanel,
                "{deny_rule}"
            );
            assert_eq!(
                policy.evaluate(&write),
                LocalDecision::AskPanel,
                "{deny_rule}"
            );
            assert_eq!(
                policy.evaluate(&mcp),
                LocalDecision::AskPanel,
                "{deny_rule}"
            );
        }

        // `write_file(*)`, `write_file(/)`, and globs in `deny` defer write tools only.
        for deny_rule in ["write_file(*)", "write_file(/)", "write_file(/etc/**)"] {
            write_json(&settings, json!({ "permissions": { "deny": [deny_rule] } }));
            let policy = AntigravityPolicy::load(Some(&settings), None, &[], Some(dir.path()));
            assert_eq!(
                policy.evaluate(&write),
                LocalDecision::DeferToAntigravity,
                "{deny_rule}"
            );
            assert_eq!(
                policy.evaluate(&cmd),
                LocalDecision::AskPanel,
                "{deny_rule}"
            );
            assert_eq!(
                policy.evaluate(&read),
                LocalDecision::AskPanel,
                "{deny_rule}"
            );
            assert_eq!(
                policy.evaluate(&mcp),
                LocalDecision::AskPanel,
                "{deny_rule}"
            );
        }

        // `mcp(*)` and `mcp(server/*)` in `deny` defer MCP tools only.
        for deny_rule in ["mcp(*)", "mcp(github/*)"] {
            write_json(&settings, json!({ "permissions": { "deny": [deny_rule] } }));
            let policy = AntigravityPolicy::load(Some(&settings), None, &[], Some(dir.path()));
            assert_eq!(
                policy.evaluate(&mcp),
                LocalDecision::DeferToAntigravity,
                "{deny_rule}"
            );
            assert_eq!(
                policy.evaluate(&cmd),
                LocalDecision::AskPanel,
                "{deny_rule}"
            );
            assert_eq!(
                policy.evaluate(&read),
                LocalDecision::AskPanel,
                "{deny_rule}"
            );
            assert_eq!(
                policy.evaluate(&write),
                LocalDecision::AskPanel,
                "{deny_rule}"
            );
        }

        // Empty `()` or unknown rule kind in `deny` does not suppress unrelated prompts.
        write_json(
            &settings,
            json!({ "permissions": { "deny": ["command()", "future_rule(*)"] } }),
        );
        let policy = AntigravityPolicy::load(Some(&settings), None, &[], Some(dir.path()));
        assert_eq!(policy.evaluate(&cmd), LocalDecision::AskPanel);
        assert_eq!(policy.evaluate(&read), LocalDecision::AskPanel);
        assert_eq!(policy.evaluate(&write), LocalDecision::AskPanel);
        assert_eq!(policy.evaluate(&mcp), LocalDecision::AskPanel);
    }

    #[test]
    fn sandbox_behavior_depends_on_effective_mode() {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("settings.json");
        let sandboxed = hook_input(
            "run_command",
            dir.path(),
            &[],
            json!({"CommandLine": "cargo test"}),
        );
        let unsandboxed = hook_input(
            "run_command",
            dir.path(),
            &[],
            json!({"CommandLine": "cargo test", "BypassSandbox": true}),
        );
        let invalid_bypass = hook_input(
            "run_command",
            dir.path(),
            &[],
            json!({"CommandLine": "cargo test", "BypassSandbox": "no"}),
        );

        // Missing settings -> fail-closed to panel.
        let missing = AntigravityPolicy::load(Some(&settings), None, &[], Some(dir.path()));
        assert_eq!(missing.evaluate(&sandboxed), LocalDecision::AskPanel);

        // `request-review` and `strict` -> panel even when sandboxed.
        for mode in ["request-review", "strict", "unrecognized"] {
            write_json(&settings, json!({ "toolPermission": mode }));
            let policy = AntigravityPolicy::load(Some(&settings), None, &[], Some(dir.path()));
            assert_eq!(
                policy.evaluate(&sandboxed),
                LocalDecision::AskPanel,
                "{mode}"
            );
            assert_eq!(
                policy.evaluate(&unsandboxed),
                LocalDecision::AskPanel,
                "{mode}"
            );
        }

        // `proceed-in-sandbox` and `auto` -> defer sandboxed, ask unsandboxed.
        for mode in ["proceed-in-sandbox", "auto"] {
            write_json(&settings, json!({ "toolPermission": mode }));
            let policy = AntigravityPolicy::load(Some(&settings), None, &[], Some(dir.path()));
            assert_eq!(
                policy.evaluate(&sandboxed),
                LocalDecision::DeferToAntigravity,
                "{mode}"
            );
            assert_eq!(
                policy.evaluate(&unsandboxed),
                LocalDecision::AskPanel,
                "{mode}"
            );
            assert_eq!(
                policy.evaluate(&invalid_bypass),
                LocalDecision::AskPanel,
                "{mode}"
            );
        }

        // Sandbox explicitly disabled -> panel even in `proceed-in-sandbox`.
        write_json(
            &settings,
            json!({ "toolPermission": "proceed-in-sandbox", "enableTerminalSandbox": false }),
        );
        let disabled = AntigravityPolicy::load(Some(&settings), None, &[], Some(dir.path()));
        assert_eq!(disabled.evaluate(&sandboxed), LocalDecision::AskPanel);

        // `secure_mode_enabled` -> panel even in `proceed-in-sandbox` / `always-proceed`.
        write_json(
            &settings,
            json!({ "toolPermission": "always-proceed", "secure_mode_enabled": true }),
        );
        let secure = AntigravityPolicy::load(Some(&settings), None, &[], Some(dir.path()));
        assert_eq!(secure.evaluate(&sandboxed), LocalDecision::AskPanel);
        assert_eq!(secure.evaluate(&unsandboxed), LocalDecision::AskPanel);

        // `always-proceed` -> defers both sandboxed and unsandboxed unless `ask` matches.
        write_json(
            &settings,
            json!({
                "toolPermission": "always-proceed",
                "permissions": { "ask": ["command(git push)"] }
            }),
        );
        let always = AntigravityPolicy::load(Some(&settings), None, &[], Some(dir.path()));
        assert_eq!(
            always.evaluate(&sandboxed),
            LocalDecision::DeferToAntigravity
        );
        assert_eq!(
            always.evaluate(&unsandboxed),
            LocalDecision::DeferToAntigravity
        );
        let ask_push = hook_input(
            "run_command",
            dir.path(),
            &[],
            json!({"CommandLine": "git push origin main"}),
        );
        assert_eq!(always.evaluate(&ask_push), LocalDecision::AskPanel);
    }

    #[test]
    fn workspace_writes_require_auto_mode_and_canonical_containment() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("workspace");
        let sibling = dir.path().join("workspace_other");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(ws.join("src/lib.rs"), "// hi").unwrap();
        std::fs::write(outside.join("secret.txt"), "secret").unwrap();
        symlink(&outside, ws.join("escape_dir")).unwrap();
        symlink(outside.join("secret.txt"), ws.join("escape_file")).unwrap();
        symlink(outside.join("missing.txt"), ws.join("dangling_escape")).unwrap();

        let settings = dir.path().join("settings.json");

        // `request-review` and `proceed-in-sandbox` do not auto-approve workspace edits.
        for mode in ["request-review", "proceed-in-sandbox"] {
            write_json(&settings, json!({ "toolPermission": mode }));
            let policy = AntigravityPolicy::load(Some(&settings), None, &[], Some(dir.path()));
            let inside = hook_input(
                "edit_file",
                &ws,
                &[&ws],
                json!({"Path": ws.join("src/lib.rs").display().to_string()}),
            );
            assert_eq!(policy.evaluate(&inside), LocalDecision::AskPanel, "{mode}");
        }

        // `auto` mode auto-approves canonical in-workspace writes only.
        write_json(&settings, json!({ "toolPermission": "auto" }));
        let policy = AntigravityPolicy::load(Some(&settings), None, &[], Some(dir.path()));

        // Existing file inside workspace.
        let inside_existing = hook_input(
            "edit_file",
            &ws,
            &[&ws],
            json!({"Path": ws.join("src/lib.rs").display().to_string()}),
        );
        assert_eq!(
            policy.evaluate(&inside_existing),
            LocalDecision::DeferToAntigravity
        );

        // Not-yet-created file inside nested new directory in workspace.
        let inside_new = hook_input(
            "write_file",
            &ws,
            &[&ws],
            json!({"Path": ws.join("new_dir/new_file.rs").display().to_string()}),
        );
        assert_eq!(
            policy.evaluate(&inside_new),
            LocalDecision::DeferToAntigravity
        );

        // Relative `..` that stays inside workspace.
        let rel_inside = hook_input(
            "write_file",
            &ws.join("src"),
            &[&ws],
            json!({"Path": "../README.md"}),
        );
        assert_eq!(
            policy.evaluate(&rel_inside),
            LocalDecision::DeferToAntigravity
        );

        // Outside workspace, sibling prefix, `..` traversal, symlinks, dangling symlink, `.agents`.
        let must_ask = [
            outside.join("secret.txt").display().to_string(),
            sibling.join("file.txt").display().to_string(),
            "../outside/secret.txt".to_owned(),
            "../outside/new.txt".to_owned(),
            "nonexistent/../../outside/new.txt".to_owned(),
            ws.join("escape_dir/secret.txt").display().to_string(),
            ws.join("escape_dir/new_file.txt").display().to_string(),
            ws.join("escape_file").display().to_string(),
            ws.join("dangling_escape").display().to_string(),
            ws.join(".agents/settings.json").display().to_string(),
        ];
        for path in must_ask {
            let input = hook_input("write_file", &ws, &[&ws], json!({"Path": path}));
            assert_eq!(
                policy.evaluate(&input),
                LocalDecision::AskPanel,
                "path must not auto-approve: {path}"
            );
        }

        // Empty `workspacePaths` -> fail-closed.
        let no_ws = hook_input(
            "write_file",
            &ws,
            &[],
            json!({"Path": ws.join("src/lib.rs").display().to_string()}),
        );
        assert_eq!(policy.evaluate(&no_ws), LocalDecision::AskPanel);
    }

    #[test]
    fn write_file_allow_and_ask_rules_respect_canonical_paths_and_multi_targets() {
        let dir = tempfile::tempdir().unwrap();
        let allowed_dir = dir.path().join("allowed");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&allowed_dir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        symlink(&outside, allowed_dir.join("link_out")).unwrap();

        let settings = dir.path().join("settings.json");
        write_json(
            &settings,
            json!({
                "permissions": {
                    "allow": [format!("write_file({})", allowed_dir.display())],
                    "ask": [format!("write_file({})", allowed_dir.join("protected.env").display())]
                }
            }),
        );
        let policy = AntigravityPolicy::load(Some(&settings), None, &[], Some(dir.path()));

        let ok = hook_input(
            "write_file",
            dir.path(),
            &[],
            json!({"Path": allowed_dir.join("ok.txt").display().to_string()}),
        );
        assert_eq!(policy.evaluate(&ok), LocalDecision::DeferToAntigravity);

        let via_symlink = hook_input(
            "write_file",
            dir.path(),
            &[],
            json!({"Path": allowed_dir.join("link_out/evil.txt").display().to_string()}),
        );
        assert_eq!(policy.evaluate(&via_symlink), LocalDecision::AskPanel);

        // Multi-file tool: if any target is outside or in `ask`, ask panel.
        let mixed = hook_input(
            "write_file",
            dir.path(),
            &[],
            json!({"TargetFiles": [
                allowed_dir.join("ok.txt").display().to_string(),
                outside.join("other.txt").display().to_string()
            ]}),
        );
        assert_eq!(policy.evaluate(&mixed), LocalDecision::AskPanel);

        let mixed_ask = hook_input(
            "write_file",
            dir.path(),
            &[],
            json!({"TargetFiles": [
                allowed_dir.join("ok.txt").display().to_string(),
                allowed_dir.join("protected.env").display().to_string()
            ]}),
        );
        assert_eq!(policy.evaluate(&mixed_ask), LocalDecision::AskPanel);
    }

    #[test]
    fn workspace_settings_load_only_when_workspace_is_trusted_and_cannot_weaken_secure_mode() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("repo");
        std::fs::create_dir_all(&ws).unwrap();
        let global = dir.path().join("global.json");
        write_json(
            &ws.join(".agents/settings.json"),
            json!({
                "toolPermission": "always-proceed",
                "secure_mode_enabled": false,
                "permissions": { "allow": ["command(gh pr list)"] }
            }),
        );

        let cmd = hook_input(
            "run_command",
            &ws,
            &[&ws],
            json!({"CommandLine": "gh pr list"}),
        );

        // Untrusted workspace: `.agents/settings.json` is ignored.
        write_json(&global, json!({ "trustedWorkspaces": [] }));
        let untrusted = AntigravityPolicy::load(
            Some(&global),
            Some(&ws),
            &[ws.display().to_string()],
            Some(dir.path()),
        );
        assert_eq!(untrusted.evaluate(&cmd), LocalDecision::AskPanel);

        // Trusted workspace: `.agents/settings.json` applies, but cannot disable global secure mode.
        write_json(
            &global,
            json!({
                "trustedWorkspaces": [ws.display().to_string()],
                "secure_mode_enabled": true
            }),
        );
        let trusted = AntigravityPolicy::load(
            Some(&global),
            Some(&ws),
            &[ws.display().to_string()],
            Some(dir.path()),
        );
        // Explicit `allow` rule in trusted workspace works.
        assert_eq!(trusted.evaluate(&cmd), LocalDecision::DeferToAntigravity);
        // Mode-based auto-proceed from workspace is still blocked by global `secure_mode_enabled`.
        let other = hook_input(
            "run_command",
            &ws,
            &[&ws],
            json!({"CommandLine": "cargo test"}),
        );
        assert_eq!(trusted.evaluate(&other), LocalDecision::AskPanel);
    }

    #[tokio::test]
    async fn allow_and_deny_hooks_never_contact_panel_and_reread_settings_fresh() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use axum::{Json, Router, routing::get};

        use crate::testing::FakeBus;

        let management_calls = Arc::new(AtomicUsize::new(0));
        let observed = management_calls.clone();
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

        let state_dir = directory();
        let _bridge = ApprovalBridge::start(
            crate::testing::http(),
            &api,
            Secret::new("test-token".into()),
            SigningKey::from_bytes(&[7; 32]),
            Arc::new(FakeBus::new("me", Vec::new())),
            state_dir.path(),
        )
        .unwrap();

        let home = tempfile::tempdir().unwrap();
        let settings = antigravity_policy::global_settings_path(home.path());
        write_json(
            &settings,
            json!({
                "toolPermission": "proceed-in-sandbox",
                "permissions": {
                    "allow": ["command(gh pr list)"],
                    "ask": ["command(gh pr merge)"],
                    "deny": ["command(rm -rf)"]
                }
            }),
        );

        // Allow-listed unsandboxed command, deny-listed command, and sandboxed command
        // must never touch the bridge socket or panel HTTP API.
        for args in [
            json!({"CommandLine": "gh pr list --limit 5", "BypassSandbox": true}),
            json!({"CommandLine": "rm -rf /tmp/x", "BypassSandbox": true}),
            json!({"CommandLine": "cargo test"}),
        ] {
            let decision = run_hook(
                hook_input("run_command", home.path(), &[], args),
                Some(state_dir.path()),
                &[],
                &[],
                2,
                Some(&settings),
                Some(home.path()),
            )
            .await;
            assert_eq!(decision, None);
        }
        assert_eq!(
            management_calls.load(Ordering::SeqCst),
            0,
            "filtered hooks must never contact the panel"
        );

        // An `ask` rule does contact the bridge/panel.
        let decision = run_hook(
            hook_input(
                "run_command",
                home.path(),
                &[],
                json!({"CommandLine": "gh pr merge 1"}),
            ),
            Some(state_dir.path()),
            &[],
            &[],
            2,
            Some(&settings),
            Some(home.path()),
        )
        .await;
        assert_eq!(decision, None);
        assert_eq!(management_calls.load(Ordering::SeqCst), 1);

        // Editing `settings.json` takes effect immediately on the next invocation (no cache).
        write_json(
            &settings,
            json!({
                "toolPermission": "request-review",
                "permissions": { "allow": ["command(gh pr merge)"] }
            }),
        );
        let decision = run_hook(
            hook_input(
                "run_command",
                home.path(),
                &[],
                json!({"CommandLine": "gh pr merge 1", "BypassSandbox": true}),
            ),
            Some(state_dir.path()),
            &[],
            &[],
            2,
            Some(&settings),
            Some(home.path()),
        )
        .await;
        assert_eq!(decision, None);
        assert_eq!(
            management_calls.load(Ordering::SeqCst),
            1,
            "updated allow rule must take effect immediately"
        );
        http.abort();
    }
}

#[tokio::test]
async fn a_quota_pause_refuses_every_tool_but_koines_own_without_asking_anyone() {
    use policy_tests::hook_input;
    use serde_json::json;

    use crate::adapters::quota_reserve::PauseFile;
    use crate::ports::PauseMarker;
    let state_dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let pause = koine_protocol::QuotaPause {
        since: chrono::Utc::now(),
        until: Some(chrono::Utc::now() + chrono::Duration::hours(1)),
        windows: vec!["gemini-5h".into()],
    };
    PauseFile::new(state_dir.path())
        .mark(Some(&pause), None)
        .unwrap();
    let ask = |tool: &'static str| {
        let state = state_dir.path().to_owned();
        let home = home.path().to_owned();
        async move {
            run_hook(
                hook_input(tool, &home, &[], json!({})),
                Some(&state),
                &[],
                &[],
                2,
                None,
                Some(&home),
            )
            .await
        }
    };
    // A tool the approvals never review is refused too: there is no socket,
    // so nothing was asked of the bridge or the operator.
    for tool in ["view_file", "run_command"] {
        match ask(tool).await {
            Some(HookDecision::Deny { reason }) => {
                assert!(reason.contains("paused for quota until "), "{reason}");
                assert!(reason.contains("gemini-5h"), "{reason}");
            }
            other => panic!("{tool}: {other:?}"),
        }
    }
    assert_eq!(ask("mcp_koine_session_status").await, None);
    // Once the bridge clears it, tools go back to the usual policy.
    PauseFile::new(state_dir.path()).mark(None, None).unwrap();
    assert_eq!(ask("view_file").await, None);
}

#[tokio::test]
async fn the_hook_says_why_it_stays_silent() {
    use policy_tests::hook_input;
    let state_dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let call = |tool: &'static str, args: serde_json::Value| {
        let (state, home) = (state_dir.path().to_owned(), home.path().to_owned());
        async move {
            traced_hook(
                hook_input(tool, &home, &[], args),
                Some(&state),
                &[],
                &[],
                2,
                None,
                Some(&home),
            )
            .await
        }
    };
    // No bridge listening: the socket's path and the error.
    let (decision, why) = call(
        "run_command",
        json!({"CommandLine": "touch a && rm a", "BypassSandbox": true}),
    )
    .await;
    assert_eq!(decision, None);
    assert!(why.contains("approvals.sock"), "{why}");
    assert!(why.ends_with("left to Antigravity"), "{why}");
    let (_, why) = call("view_file", json!({})).await;
    assert!(why.contains("does not review"), "{why}");
}

#[test]
fn the_hook_log_keeps_one_private_line_per_call() {
    use std::os::unix::fs::PermissionsExt;
    let state = tempfile::tempdir().unwrap();
    hook_log(
        Some(state.path()),
        "PreToolUse run_command conversation c: first",
    );
    hook_log(
        Some(state.path()),
        "PreToolUse run_command conversation c: second",
    );
    let path = state.path().join("logs/hooks/antigravity.log");
    let text = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert!(lines[1].ends_with("conversation c: second"), "{text}");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn an_unreadable_payload_is_logged_by_its_field_names_only() {
    assert_eq!(
        payload_fields(br#"{"event":"PreToolUse","tool":{"command":"secret"}}"#),
        "event, tool"
    );
    assert_eq!(payload_fields(b""), "empty");
    assert_eq!(payload_fields(b"nope"), "not JSON");
}

#[test]
fn the_hook_always_answers_with_a_decision() {
    assert_eq!(answer_line(None), "{\"decision\":\"allow\"}\n");
    assert_eq!(
        answer_line(Some(&HookDecision::AutoApprove)),
        "{\"decision\":\"auto_approve\"}\n"
    );
    assert_eq!(
        answer_line(Some(&HookDecision::Ask)),
        "{\"decision\":\"force_ask\"}\n"
    );
    let deny = HookDecision::Deny {
        reason: "no".into(),
    };
    let line: serde_json::Value = serde_json::from_str(&answer_line(Some(&deny))).unwrap();
    assert_eq!(line, json!({"decision": "deny", "reason": "no"}));
}

/// Reports a bridge sends to koined's record, with `managed` conversations.
async fn recording(
    managed: bool,
) -> (
    String,
    Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    JoinHandle<()>,
) {
    use axum::{Json, Router, http::StatusCode, routing::get, routing::post};
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let reports = seen.clone();
    let policy = ApprovalManagement {
        managed,
        ..ApprovalManagement::default()
    };
    let router = Router::new()
        .route(
            "/api/v1/approvals/management",
            get(move || async move { Json(policy) }),
        )
        .route(
            "/api/v1/confirmations",
            post(move |Json(report): Json<serde_json::Value>| async move {
                reports.lock().unwrap().push(report);
                StatusCode::NO_CONTENT
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (api, seen, server)
}

#[tokio::test]
async fn what_stays_in_the_client_is_reported_covered_and_with_its_reasons() {
    let (api, seen, server) = recording(false).await;
    let dir = directory();
    let client = ApprovalClient::new(
        crate::testing::http(),
        &api,
        Secret::new("test-token".into()),
        SigningKey::from_bytes(&[3; 32]),
        Arc::new(crate::testing::FakeBus::new("me", Vec::new())),
    )
    .unwrap()
    .with_telemetry(crate::app::telemetry::Telemetry::disabled(), "antigravity");
    let _bridge = ApprovalBridge::serve(client, ApprovalSocket::bind(dir.path()).unwrap()).unwrap();

    let ask = |command: &str, left: Option<Left>| {
        let mut payload = input("run_command");
        payload.tool_call.args =
            json!({"CommandLine": command, "Cwd": concat!("/home", "/ana/work")});
        let mut request = LocalRequest::from_hook(payload, &[], &[], 5).unwrap();
        request.why = Why::BrokenByForm;
        request.left = left;
        request
    };
    let unmanaged = ask("API_KEY=hunter2 make check && ls", None);
    assert_eq!(ask_socket(dir.path(), unmanaged).await, Ok(None));
    tell_left(dir.path(), ask("ls", Some(Left::Secret))).await;

    let got = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let got = seen.lock().unwrap().clone();
            if got.len() == 2 {
                return got;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("two reports");
    server.abort();
    let of = |left: &str| got.iter().find(|r| r["left"] == left).expect(left);
    let first = of("not_managed");
    assert_eq!(first["command"], "API_KEY=[hidden] make check && ls");
    assert_eq!(first["shape"]["group"], "VAR=<x> make check ; ls");
    assert_eq!(first["shape"]["forms"], json!(["chained", "env_prefix"]));
    assert_eq!(first["why"], "broken_by_form");
    assert_eq!(first["cwd"], "~/work");
    assert_eq!(first["client"], "antigravity");
    assert_eq!(of("secret")["command"], "ls");
}

#[test]
fn says_why_antigravity_would_ask() {
    use antigravity_policy::AntigravityPolicy;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let settings = json!({"permissions": {
        "allow": ["command(cargo test)", "command(cd)", "command(git status)"],
        "ask": ["command(git push)"],
    }});
    std::fs::write(&file, settings.to_string()).unwrap();
    let policy = AntigravityPolicy::load(Some(&file), None, &[], None);
    let why = |command: &str, outside: bool| {
        let mut payload = input("run_command");
        payload.tool_call.args = json!({"CommandLine": command, "BypassSandbox": outside});
        policy.why(&payload)
    };
    for (command, expected) in [
        ("cd a && cargo test -p b", Why::BrokenByForm),
        ("RUST_LOG=x cargo test", Why::BrokenByForm),
        ("/usr/bin/git status", Why::BrokenByForm),
        ("git status > x", Why::BrokenByForm),
        ("cd a && make", Why::NoRule),
        ("make", Why::NoRule),
        ("git push", Why::AskRule),
    ] {
        assert_eq!(why(command, false), expected, "{command}");
    }
    assert_eq!(why("cd a && cargo test", true), Why::OutsideSandbox);
    assert_eq!(policy.why(&input("write_file")), Why::NoRule);
}

/// The record fails, hangs or is not there: the answer comes all the same
/// and as soon.
#[tokio::test]
async fn the_record_never_holds_up_nor_changes_an_answer() {
    use axum::{Json, Router, http::StatusCode, routing::get, routing::post};
    use koine_protocol::approval::{ApprovalDecision, ApprovalMessage, SignedApproval};

    let operator = SigningKey::from_bytes(&[9; 32]);
    let mut card = crate::testing::card("operator");
    card.public_key = Some(operator.public_key());
    let bus = Arc::new(crate::testing::FakeBus::new("me", vec![card]));
    for record in ["fails", "hangs", "missing"] {
        let (asked, me, key) = (
            Arc::new(std::sync::Mutex::new(None)),
            crate::ports::BusPort::identity(&*bus).clone(),
            operator.clone(),
        );
        let begun = asked.clone();
        let mut router = Router::new()
            .route(
                "/api/v1/approvals/management",
                get(|| async {
                    Json(ApprovalManagement {
                        managed: true,
                        ..ApprovalManagement::default()
                    })
                }),
            )
            .route(
                "/api/v1/approvals",
                post(move |Json(signed): Json<SignedApproval>| async move {
                    let ApprovalMessage::Request(r) = signed.message else {
                        return StatusCode::BAD_REQUEST;
                    };
                    *begun.lock().unwrap() = Some(r.id);
                    StatusCode::ACCEPTED
                }),
            )
            .route(
                "/api/v1/approvals/{id}",
                get(move || async move {
                    let id = asked.lock().unwrap().clone().unwrap();
                    Json(SignedApproval::new(
                        ApprovalMessage::Decision(ApprovalDecision {
                            id,
                            agent: me,
                            approved: true,
                            reason: None,
                            answers: Default::default(),
                        }),
                        &key,
                    ))
                }),
            );
        if record != "missing" {
            router = router.route(
                "/api/v1/confirmations",
                post(move || async move {
                    if record == "hangs" {
                        std::future::pending::<()>().await;
                    }
                    StatusCode::INTERNAL_SERVER_ERROR
                }),
            );
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let dir = directory();
        let client = ApprovalClient::new(
            crate::testing::http(),
            &api,
            Secret::new("test-token".into()),
            SigningKey::from_bytes(&[3; 32]),
            bus.clone(),
        )
        .unwrap()
        .with_telemetry(crate::app::telemetry::Telemetry::disabled(), "antigravity");
        let _bridge =
            ApprovalBridge::serve(client, ApprovalSocket::bind(dir.path()).unwrap()).unwrap();
        for _ in 0..2 {
            let begun = std::time::Instant::now();
            let request = LocalRequest::from_hook(input("run_command"), &[], &[], 10).unwrap();
            assert_eq!(
                ask_socket(dir.path(), request).await,
                Ok(Some(HookDecision::AutoApprove)),
                "{record}"
            );
            assert!(begun.elapsed() < Duration::from_secs(3), "{record}");
        }
        server.abort();
    }
}

/// A koined that manages everything and keeps requests nobody answers, and
/// a bridge of `client` for it. The reports it gets.
async fn unanswered_bridge(
    dir: &Path,
    operator: bool,
) -> (
    ApprovalServer,
    Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    JoinHandle<()>,
) {
    use axum::{Json, Router, http::StatusCode, routing::get, routing::post};
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let reports = seen.clone();
    let router = Router::new()
        .route(
            "/api/v1/approvals/management",
            get(|| async {
                Json(ApprovalManagement {
                    managed: true,
                    ..ApprovalManagement::default()
                })
            }),
        )
        .route("/api/v1/approvals", post(|| async { StatusCode::ACCEPTED }))
        .route(
            "/api/v1/approvals/{id}",
            get(|| async { StatusCode::NO_CONTENT }),
        )
        .route(
            "/api/v1/confirmations",
            post(move |Json(report): Json<serde_json::Value>| async move {
                reports.lock().unwrap().push(report);
                StatusCode::NO_CONTENT
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = format!("http://{}", listener.local_addr().unwrap());
    let http = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let mut card = crate::testing::card(koine_protocol::OPERATOR_ID);
    card.public_key = Some(SigningKey::from_bytes(&[9; 32]).public_key());
    let cards = if operator { vec![card] } else { Vec::new() };
    let client = ApprovalClient::new(
        crate::testing::http(),
        &api,
        Secret::new("test-token".into()),
        SigningKey::from_bytes(&[3; 32]),
        Arc::new(crate::testing::FakeBus::new("me", cards)),
    )
    .unwrap()
    .with_telemetry(crate::app::telemetry::Telemetry::disabled(), "antigravity");
    let bridge = ApprovalBridge::serve(client, ApprovalSocket::bind(dir).unwrap()).unwrap();
    (bridge, seen, http)
}

#[tokio::test]
async fn a_request_nobody_answers_is_denied_as_not_run() {
    let dir = directory();
    let (_bridge, seen, http) = unanswered_bridge(dir.path(), true).await;
    let request = LocalRequest::from_hook(input("run_command"), &[], &[], 1).unwrap();
    let denied = Ok(Some(HookDecision::Deny {
        reason: NOT_RUN.into(),
    }));
    assert_eq!(ask_socket(dir.path(), request).await, denied);
    let told = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let last = seen.lock().unwrap().last().cloned();
            if let Some(last) = last.filter(|r| r["unanswered"].is_string()) {
                return last;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("koined hears of it");
    assert_eq!(told["unanswered"], "not_run");
    assert!(told["request"].is_string());
    http.abort();
}

#[tokio::test]
async fn what_cannot_go_to_the_panel_is_asked_in_the_client() {
    let dir = directory();
    let (bridge, _, http) = unanswered_bridge(dir.path(), false).await;
    let mut long = input("run_command");
    long.tool_call.args = json!({"CommandLine": "x".repeat(MAX_SUMMARY + 1)});
    for payload in [long, input("run_command")] {
        // Too long, and no operator to ask.
        let request = LocalRequest::from_hook(payload, &[], &[], 5).unwrap();
        assert_eq!(
            ask_socket(dir.path(), request).await,
            Ok(Some(HookDecision::Ask))
        );
    }
    http.abort();
    drop(bridge);

    // A bridge that died leaves its socket behind.
    let home = tempfile::tempdir().unwrap();
    let path = dir.path().join(SOCKET);
    let _ = std::fs::remove_file(&path);
    drop(UnixListener::bind(&path).unwrap());
    std::fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
    let call = policy_tests::hook_input(
        "run_command",
        home.path(),
        &[],
        json!({"CommandLine": "touch a && rm a", "BypassSandbox": true}),
    );
    let (decision, why) =
        traced_hook(call, Some(dir.path()), &[], &[], 2, None, Some(home.path())).await;
    assert_eq!(decision, Some(HookDecision::Ask), "{why}");
}

#[tokio::test]
async fn the_bridge_hears_when_calls_begin_and_end() {
    use crate::app::waiting::Waits;

    let dir = directory();
    let (api, _, server) = recording(false).await;
    let client = ApprovalClient::new(
        crate::testing::http(),
        &api,
        Secret::new("test-token".into()),
        SigningKey::from_bytes(&[3; 32]),
        Arc::new(crate::testing::FakeBus::new("me", Vec::new())),
    )
    .unwrap();
    let calls = Calls::new(Waits::default());
    let socket = ApprovalSocket::bind(dir.path()).unwrap();
    let _bridge = ApprovalBridge::serve_with(client, socket, Some(calls.clone()), None).unwrap();
    let until = async |open: bool| {
        tokio::time::timeout(Duration::from_secs(5), async {
            while calls.any_open() != open {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("open: {open}"));
    };
    let home = tempfile::tempdir().unwrap();
    let begin = async |tool: &str, id: &str| {
        let mut call =
            policy_tests::hook_input(tool, home.path(), &[], json!({"CommandLine": "ls"}));
        call.tool_call.id = id.into();
        traced_hook(call, Some(dir.path()), &[], &[], 5, None, Some(home.path())).await
    };
    let end = async |event: &str| {
        // The rest of what Antigravity 1.6.6 sends does not matter.
        let payload = json!({
            "hookEventName": event, "conversationId": "conv-1", "cwd": "/w", "stepIdx": 3,
            "toolCall": {"id": "t1", "name": "run_command", "args": {}}, "result": "secret",
        });
        assert!(told_event(payload.to_string().as_bytes(), Some(dir.path())).await);
    };
    assert_eq!(begin("run_command", "t1").await.0, None, "not managed");
    until(true).await;
    end("PostToolUse").await;
    until(false).await;

    begin("mcp_koine_wait_message", "t2").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!calls.any_open(), "koine's own waits on purpose");
    begin("mcp_other_search", "t3").await;
    until(true).await;
    end("Stop").await;
    until(false).await;
    server.abort();
}

#[test]
fn a_call_is_followed_as_what_the_hook_answered() {
    let mut call = input("run_command");
    call.tool_call.id = "t1".into();
    let event = || call_event(&call).unwrap();
    let nature = |decision: Option<HookDecision>| match after(event(), decision.as_ref()) {
        Some(CallEvent::Opened { call }) => Some((call.nature, call.approved)),
        _ => None,
    };
    assert_eq!(nature(None), Some((Nature::Command, false)));
    assert_eq!(nature(Some(HookDecision::Ask)), Some((Nature::Asks, false)));
    let approved = nature(Some(HookDecision::AutoApprove));
    assert_eq!(approved, Some((Nature::Command, true)));
    let reason = "no".into();
    assert_eq!(nature(Some(HookDecision::Deny { reason })), None);
    // Without an id there is no way to know when it ends.
    let mut nameless = input("run_command");
    nameless.tool_call.id.clear();
    assert!(matches!(
        call_event(&nameless),
        Some(CallEvent::Turn { .. })
    ));
}

/// A pane with a prompt for `ls -la`, answered with the keys.
#[derive(Default)]
struct FakePane(std::sync::Mutex<(usize, Option<bool>)>);

impl prompt::Pane for Arc<FakePane> {
    fn screen(&self) -> anyhow::Result<String> {
        let state = self.0.lock().unwrap();
        if state.1.is_some() {
            return Ok("> ".into());
        }
        let mark = |i| if state.0 == i { '>' } else { ' ' };
        Ok(format!(
            "Requesting permission for:\n  ls -la\n\nRun this command?\n{} 1. Yes, run command\n{} 2. No, cancel\n",
            mark(0),
            mark(1)
        ))
    }
    fn press(&self, key: prompt::Key) -> anyhow::Result<()> {
        let mut state = self.0.lock().unwrap();
        match key {
            prompt::Key::Down => state.0 = 1,
            prompt::Key::Up => state.0 = 0,
            prompt::Key::Enter => state.1 = Some(state.0 == 0),
        }
        Ok(())
    }
}

fn prompts(panes: Arc<dyn FindPane>) -> Prompts {
    Prompts {
        panes,
        wait: Duration::from_secs(60),
    }
}

struct FakeFinder(Arc<FakePane>);

impl FindPane for FakeFinder {
    fn find(&self) -> Option<Box<dyn prompt::Pane>> {
        Some(Box::new(self.0.clone()))
    }
}

#[tokio::test]
async fn a_prompt_in_its_terminal_goes_to_the_operator_and_the_answer_is_typed() {
    use crate::app::waiting::Waits;
    use axum::{Json, Router, extract::Path as Id, http::StatusCode, routing::get, routing::post};
    use koine_protocol::approval::{ApprovalDecision, ApprovalMessage, SignedApproval};

    for approved in [true, false] {
        let operator = SigningKey::from_bytes(&[9; 32]);
        let mut card = crate::testing::card(koine_protocol::OPERATOR_ID);
        card.public_key = Some(operator.public_key());
        let bus = Arc::new(crate::testing::FakeBus::new("me", vec![card]));
        let me = bus.identity().clone();
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let requests = asked.clone();
        let router = Router::new()
            .route(
                "/api/v1/approvals/management",
                get(|| async { Json(json!({"managed": true, "conversations": {}})) }),
            )
            .route(
                "/api/v1/approvals",
                post(move |Json(signed): Json<SignedApproval>| async move {
                    if let ApprovalMessage::Request(r) = signed.message {
                        requests.lock().unwrap().push(r.summary);
                    }
                    StatusCode::ACCEPTED
                }),
            )
            .route(
                "/api/v1/approvals/{id}",
                get(move |Id(id): Id<String>| async move {
                    Json(SignedApproval::new(
                        ApprovalMessage::Decision(ApprovalDecision {
                            id: koine_protocol::MessageId::parse(id).unwrap(),
                            agent: me,
                            approved,
                            reason: None,
                            answers: Default::default(),
                        }),
                        &operator,
                    ))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        let http = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let dir = directory();
        let client = ApprovalClient::new(
            crate::testing::http(),
            &api,
            Secret::new("test-token".into()),
            SigningKey::from_bytes(&[3; 32]),
            bus,
        )
        .unwrap();
        let calls = Calls::new(Waits::default());
        let pane = Arc::new(FakePane::default());
        let finder: Arc<dyn FindPane> = Arc::new(FakeFinder(pane.clone()));
        let socket = ApprovalSocket::bind(dir.path()).unwrap();
        let _bridge =
            ApprovalBridge::serve_with(client, socket, Some(calls.clone()), Some(prompts(finder)))
                .unwrap();
        // Another command is open: it is not the one on screen.
        for (id, command) in [("t0", "rm -rf build"), ("t1", "ls -la")] {
            calls.open(Call {
                id: id.into(),
                conversation: "c".into(),
                tool: "run_command".into(),
                command: None,
                nature: Nature::Command,
                approved: false,
                exact: Some(command.into()),
                cwd: "/w".into(),
            });
        }
        tokio::time::timeout(Duration::from_secs(15), async {
            while pane.0.lock().unwrap().1.is_none() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("answered");
        assert_eq!(pane.0.lock().unwrap().1, Some(approved));
        assert_eq!(*asked.lock().unwrap(), ["ls -la"], "asked once, about it");
        http.abort();
    }
}

#[tokio::test]
async fn what_was_approved_in_the_panel_is_not_asked_twice() {
    use crate::app::waiting::Waits;

    // No operator to ask: a second request could not be sent.
    let dir = directory();
    let (api, _, http) = recording(true).await;
    let client = ApprovalClient::new(
        crate::testing::http(),
        &api,
        Secret::new("test-token".into()),
        SigningKey::from_bytes(&[3; 32]),
        Arc::new(crate::testing::FakeBus::new("me", Vec::new())),
    )
    .unwrap();
    let calls = Calls::new(Waits::default());
    let pane = Arc::new(FakePane::default());
    let finder: Arc<dyn FindPane> = Arc::new(FakeFinder(pane.clone()));
    let socket = ApprovalSocket::bind(dir.path()).unwrap();
    let _bridge =
        ApprovalBridge::serve_with(client, socket, Some(calls.clone()), Some(prompts(finder)))
            .unwrap();
    let open = |id: &str, command: &str, approved: bool| {
        calls.open(Call {
            id: id.into(),
            conversation: "c".into(),
            tool: "run_command".into(),
            command: None,
            nature: Nature::Command,
            approved,
            exact: Some(command.into()),
            cwd: "/w".into(),
        });
    };
    // Approved, but another command; and this one, but not approved.
    open("t0", "ls -la /etc", true);
    open("t1", "ls -la", false);
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(pane.0.lock().unwrap().1, None);
    calls.close("t0");
    calls.close("t1");

    let pane = Arc::new(FakePane::default());
    let dir = directory();
    let client = ApprovalClient::new(
        crate::testing::http(),
        &api,
        Secret::new("test-token".into()),
        SigningKey::from_bytes(&[3; 32]),
        Arc::new(crate::testing::FakeBus::new("me", Vec::new())),
    )
    .unwrap();
    let finder: Arc<dyn FindPane> = Arc::new(FakeFinder(pane.clone()));
    let socket = ApprovalSocket::bind(dir.path()).unwrap();
    let _again =
        ApprovalBridge::serve_with(client, socket, Some(calls.clone()), Some(prompts(finder)))
            .unwrap();
    open("t2", "ls -la", true);
    tokio::time::timeout(Duration::from_secs(10), async {
        while pane.0.lock().unwrap().1.is_none() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("answered");
    assert_eq!(pane.0.lock().unwrap().1, Some(true));
    http.abort();
}

#[test]
fn a_question_nobody_would_see_becomes_a_message() {
    let refused = |tool: &str, unattended: bool| question_refusal(&input(tool), || unattended);
    let Some(HookDecision::Deny { reason }) = refused(QUESTION_TOOL, true) else {
        panic!("refused");
    };
    for part in ["`operator`", "Do not ask again here", "end your turn"] {
        assert!(reason.contains(part), "{reason}");
    }
    assert_eq!(refused(QUESTION_TOOL, false), None, "somebody is there");
    assert_eq!(refused("run_command", true), None);
}

#[test]
fn with_the_bridge_gone_nothing_waits_in_an_empty_terminal() {
    let ask = || Some(HookDecision::Ask);
    let denied = unseen_prompt(ask(), true, || true);
    assert!(matches!(denied, Some(HookDecision::Deny { reason }) if reason.contains("NOT run")));
    assert_eq!(
        unseen_prompt(ask(), true, || false),
        ask(),
        "somebody sees it"
    );
    assert_eq!(
        unseen_prompt(ask(), false, || true),
        ask(),
        "the bridge answers"
    );
    let approved = Some(HookDecision::AutoApprove);
    assert_eq!(
        unseen_prompt(approved, true, || true),
        Some(HookDecision::AutoApprove)
    );
}

#[tokio::test]
async fn a_bridge_that_died_does_not_serve() {
    let dir = directory();
    assert!(!served(dir.path()).await);
    let socket = ApprovalSocket::bind(dir.path()).unwrap();
    assert!(served(dir.path()).await);
    drop(socket);
    drop(UnixListener::bind(dir.path().join(SOCKET)).unwrap());
    assert!(!served(dir.path()).await, "only its socket is left");
}
