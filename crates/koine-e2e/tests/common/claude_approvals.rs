//! Claude Code's prompts, from its hook to the panel and back. The test is
//! the client: the bridge and the hooks are its children, as they are of a
//! `claude` process.

use std::path::Path;
use std::process::Stdio;

use koine::adapters::profiles::write_private;
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};

use super::codex_approvals::pending;
use super::*;

#[tokio::test]
#[ignore = "requires make dev-up"]
async fn a_claude_prompt_is_answered_in_the_panel_or_goes_when_its_terminal_answers() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let state = root.path().join("state");
    let settings = home.join(".claude/settings.json");
    std::fs::create_dir_all(home.join(".claude/sessions")).unwrap();
    std::fs::write(&settings, r#"{"model":"opus"}"#).unwrap();
    let configure = async |yes: &[&str]| {
        let out = Command::new(common::koine_bin())
            .args(["configure", "claude", "--approvals-hook"])
            .args(yes)
            .env("HOME", &home)
            .env_remove("CLAUDE_CONFIG_DIR")
            .stdin(Stdio::null())
            .output()
            .await
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    let shown = configure(&[]).await;
    assert!(shown.contains("Nothing was written"));
    assert!(shown.contains(koine::cli::clients::CLAUDE_MEASURED));
    let before = std::fs::read_to_string(&settings).unwrap();
    assert_eq!(before, r#"{"model":"opus"}"#);
    assert!(
        configure(&["--yes"])
            .await
            .contains("settings.json.before-koine")
    );

    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let (token, key) = admin.enroll(&ns, "claude-approval").await;
    let id = AgentId::parse(agent_id("claude-approval")).unwrap();
    let identity = AgentIdentity::new(ns.clone(), id.clone());
    let (token_file, key_file) = (root.path().join("token"), root.path().join("key"));
    write_private(&token_file, token.as_bytes()).unwrap();
    write_private(&key_file, hex::encode(key.to_bytes()).as_bytes()).unwrap();
    let ca = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/.dev-certs/ca.pem");
    let mut bridge = Command::new(common::koine_bin())
        .args(["bridge", "--target", "claude", "--no-quota"])
        .args(["--broker", BROKER, "--api-url", API])
        .args(["--namespace", ns.as_str(), "--id", id.as_str()])
        .arg("--ca-cert")
        .arg(ca)
        .arg("--token-file")
        .arg(token_file)
        .arg("--signing-key-file")
        .arg(key_file)
        .env("HOME", &home)
        .env("KOINE_STATE_DIR", &state)
        .env_remove("CLAUDE_CONFIG_DIR")
        .current_dir(root.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let conn = connection(&identity, &token);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let topics = Topics::new(ns.clone());
            let cards = read_cards(&conn, &topics, &identity).await.unwrap();
            if let Some(card) = cards.iter().find(|card| card.id == id) {
                assert_eq!(card.approvals, ["claude"]);
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the bridge says that its prompts can be answered");

    // The session's state, as Claude Code writes it.
    let session = home.join(format!(".claude/sessions/{}.json", std::process::id()));
    let says = |status: &str| {
        std::fs::write(&session, json!({"status": status}).to_string()).unwrap();
    };
    let invoke = async |conversation: &str, tool: &str, input: Value| -> Child {
        let payload = json!({
            "hook_event_name": "PermissionRequest", "session_id": conversation,
            "transcript_path": root.path().join("none.jsonl"), "cwd": root.path(),
            "permission_mode": "default", "tool_name": tool, "tool_input": input,
        });
        let mut child = Command::new(common::koine_bin())
            .args(["hook", "claude"])
            .env("HOME", &home)
            .env("KOINE_STATE_DIR", &state)
            .env_remove("CLAUDE_CONFIG_DIR")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin
            .write_all(payload.to_string().as_bytes())
            .await
            .unwrap();
        child
    };
    let output = async |child: Child| -> String {
        let wait = tokio::time::timeout(Duration::from_secs(15), child.wait_with_output());
        let out = wait.await.expect("the hook ends").unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    let open = async || {
        let all = admin.get("/api/v1/admin/approvals").await;
        let all = all.as_array().unwrap().iter();
        all.filter(|r| r["agent"] == identity.to_string().as_str())
            .count()
    };
    let gone = async |limit: u64| {
        tokio::time::timeout(Duration::from_secs(limit), async {
            while open().await > 0 {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("it goes from the panel");
    };
    let make = json!({"command": "make deploy"});

    // Off, the hook says nothing.
    says("waiting");
    assert_eq!(output(invoke("off", "Bash", make.clone()).await).await, "");
    assert_eq!(open().await, 0);
    let r = admin
        .http
        .put(format!("{API}/api/v1/admin/approval-management/{identity}"))
        .header("cookie", &admin.cookie)
        .header("x-koine-csrf", &admin.csrf)
        .json(&json!({"managed": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    tokio::time::sleep(Duration::from_secs(6)).await;

    // A plan, read whole.
    let plan = json!({"plan": "# Move it\n\n1. Copy\n2. Delete", "planFilePath": "/p"});
    let hook = invoke("plan", "ExitPlanMode", plan.clone()).await;
    let request = pending(&admin, &identity, "plan").await;
    assert_eq!(
        request.detail.as_deref(),
        Some("# Move it\n\n1. Copy\n2. Delete")
    );
    assert!(request.ring_at > request.asked_at, "the terminal first");
    let decide = format!("/api/v1/admin/approvals/{}", request.id);
    admin
        .post(&decide, json!({"approved": true, "whole": true}))
        .await;
    let answer: Value = serde_json::from_str(&output(hook).await).unwrap();
    let decision = &answer["hookSpecificOutput"]["decision"];
    assert_eq!(
        decision,
        &json!({"behavior": "allow", "updatedInput": plan})
    );

    // Answered Yes in the terminal: the hook goes on, and sees it.
    let hook = invoke("yes", "Bash", make.clone()).await;
    pending(&admin, &identity, "yes").await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    says("busy");
    assert_eq!(output(hook).await, "");
    gone(3).await;

    // Answered No there: Claude Code ends the hook.
    says("waiting");
    let mut hook = invoke("no", "Bash", make.clone()).await;
    pending(&admin, &identity, "no").await;
    hook.kill().await.unwrap();
    gone(3).await;

    // The session dies with its bridge: nobody is left to withdraw it.
    let _hook = invoke("dead", "Bash", make).await;
    pending(&admin, &identity, "dead").await;
    bridge.kill().await.unwrap();
    gone(30).await;
}
