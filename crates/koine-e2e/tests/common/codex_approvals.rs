use std::path::Path;
use std::process::Stdio;

use futures_util::{SinkExt, StreamExt};
use koine::adapters::profiles::write_private;
use koine_protocol::approval::ApprovalRequest;
use tokio::io::AsyncWriteExt;
use tokio::net::UnixListener;
use tokio::process::Command;
use tokio_tungstenite::tungstenite::Message;

use super::*;

// Keep CI independent of the installed Codex version and model credentials.
// The simulator serves thread/read and applies the documented hook decisions.
pub(super) fn simulated_app_server(
    home: &Path,
    project: &Path,
    other: &Path,
) -> tokio::task::JoinHandle<()> {
    let control = home.join("app-server-control");
    std::fs::create_dir_all(&control).unwrap();
    let listener = UnixListener::bind(control.join("app-server-control.sock")).unwrap();
    let project = project.to_owned();
    let other = other.to_owned();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let project = project.clone();
            let other = other.clone();
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                while let Some(Ok(Message::Text(text))) = ws.next().await {
                    let request: Value = serde_json::from_str(&text).unwrap();
                    let Some(id) = request.get("id") else {
                        assert_eq!(request["method"], "initialized");
                        continue;
                    };
                    let result = match request["method"].as_str().unwrap() {
                        "initialize" => json!({}),
                        "thread/read" => {
                            let session = request["params"]["threadId"].as_str().unwrap();
                            let cwd = if session == "other" { &other } else { &project };
                            json!({"thread": {
                                "id": session, "sessionId": session, "source": "vscode",
                                "originator": "codex-tui", "cwd": cwd,
                                "parentThreadId": null, "environments": [{"environmentId": "local"}]
                            }})
                        }
                        method => panic!("unexpected Codex method {method}"),
                    };
                    ws.send(Message::Text(
                        json!({"id": id, "result": result}).to_string().into(),
                    ))
                    .await
                    .unwrap();
                }
            });
        }
    })
}

pub(super) async fn pending(
    admin: &Admin,
    identity: &AgentIdentity,
    session: &str,
) -> ApprovalRequest {
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let pending: Vec<ApprovalRequest> = admin
                .http
                .get(format!("{API}/api/v1/admin/approvals"))
                .header("cookie", &admin.cookie)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            if let Some(request) = pending
                .into_iter()
                .find(|r| &r.agent == identity && r.conversation == session)
            {
                break request;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the Codex prompt reached the dashboard")
}

#[tokio::test]
#[ignore = "requires make dev-up"]
async fn dashboard_decides_one_action_or_returns_to_the_native_codex_prompt() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let work = project.join("commands");
    let other = root.path().join("other");
    let state = root.path().join("state");
    let home = root.path().join("codex");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir(&other).unwrap();
    std::fs::create_dir(project.join(".git")).unwrap();
    let fake_codex = simulated_app_server(&home, &project, &other);
    let setup = Command::new(common::koine_bin())
        .args(["configure", "--target", "codex", "--approvals-hook"])
        .env("CODEX_HOME", &home)
        .output()
        .await
        .unwrap();
    assert!(setup.status.success());
    assert!(String::from_utf8_lossy(&setup.stdout).contains("/hooks"));
    assert!(home.join("hooks.json").is_file());

    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let (token, key) = admin.enroll(&ns, "codex-approval").await;
    let id = AgentId::parse(agent_id("codex-approval")).unwrap();
    let identity = AgentIdentity::new(ns.clone(), id.clone());
    let token_file = root.path().join("token");
    let key_file = root.path().join("key");
    write_private(&token_file, token.as_bytes()).unwrap();
    write_private(&key_file, hex::encode(key.to_bytes()).as_bytes()).unwrap();
    let ca = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/.dev-certs/ca.pem");
    let mut bridge = Command::new(common::koine_bin())
        .args([
            "bridge",
            "--target",
            "codex",
            "--no-quota",
            "--broker",
            BROKER,
            "--api-url",
            API,
        ])
        .args(["--namespace", ns.as_str(), "--id", id.as_str()])
        .arg("--ca-cert")
        .arg(ca)
        .arg("--token-file")
        .arg(token_file)
        .arg("--signing-key-file")
        .arg(key_file)
        .env("CODEX_HOME", &home)
        .env("KOINE_STATE_DIR", &state)
        .current_dir(&project)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let conn = connection(&identity, &token);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let cards = read_cards(&conn, &Topics::new(ns.clone()), &identity)
                .await
                .unwrap();
            if let Some(card) = cards.iter().find(|card| card.id == id) {
                assert_eq!(card.approvals, ["codex"]);
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("bridge advertised its approval socket");

    let command = "printf 'ran\\n' >> count.txt";
    let invoke = |session: &str, wait: &str| {
        let payload = json!({
            "hook_event_name": "PermissionRequest",
            "session_id": session, "turn_id": format!("turn-{session}"),
            "cwd": work, "tool_name": "Bash", "permission_mode": "default",
            "tool_input": {"command": command, "description": null}
        });
        let mut child = Command::new(common::koine_bin())
            .args(["hook", "codex", "--timeout", wait])
            .env("CODEX_HOME", &home)
            .env("KOINE_STATE_DIR", &state)
            .current_dir(&project)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let work = work.clone();
        tokio::spawn(async move {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(payload.to_string().as_bytes())
                .await
                .unwrap();
            let output = child.wait_with_output().await.unwrap();
            assert!(output.status.success());
            if output.stdout.is_empty() {
                return None;
            }
            let value: Value = serde_json::from_slice(&output.stdout).unwrap();
            let hook = &value["hookSpecificOutput"];
            assert_eq!(hook["hookEventName"], "PermissionRequest");
            let approved = match hook["decision"]["behavior"].as_str().unwrap() {
                "allow" => true,
                "deny" => false,
                behavior => panic!("unexpected hook decision {behavior}"),
            };
            if approved {
                assert!(
                    Command::new("sh")
                        .args(["-c", command])
                        .current_dir(work)
                        .status()
                        .await
                        .unwrap()
                        .success()
                );
            }
            Some(approved)
        })
    };

    assert_eq!(invoke("local-default", "4").await.unwrap(), None);
    let response = admin
        .http
        .put(format!("{API}/api/v1/admin/approval-management/{identity}"))
        .header("cookie", &admin.cookie)
        .header("x-koine-csrf", &admin.csrf)
        .json(&json!({"managed": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 204);
    tokio::time::sleep(Duration::from_secs(6)).await;

    let approved = invoke("approved", "20");
    let denied = invoke("denied", "20");
    assert_eq!(invoke("other", "4").await.unwrap(), None);
    for (session, approve) in [("approved", true), ("denied", false)] {
        let request = pending(&admin, &identity, session).await;
        assert_eq!(request.summary, command);
        assert_eq!(request.cwd, work.to_str().unwrap());
        admin
            .post(
                &format!("/api/v1/admin/approvals/{}", request.id),
                json!({"approved": approve}),
            )
            .await;
    }
    assert_eq!(approved.await.unwrap(), Some(true));
    assert_eq!(denied.await.unwrap(), Some(false));
    let timeout = invoke("timeout", "4");
    let _request = pending(&admin, &identity, "timeout").await;
    assert_eq!(
        timeout.await.unwrap(),
        Some(false),
        "nobody answered in time: denied, not run"
    );
    assert_eq!(
        std::fs::read_to_string(work.join("count.txt")).unwrap(),
        "ran\n"
    );

    bridge.kill().await.unwrap();
    fake_codex.abort();
}
