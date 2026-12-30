//! The record of requests to confirm, read by an agent through a real
//! bridge's `confirmation_log` tool, only while the operator lets it.

use std::path::Path;
use std::process::Stdio;

use koine::adapters::profiles::write_private;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{ChildStdin, ChildStdout, Command};

use super::codex_approvals::{pending, simulated_app_server};
use super::*;

const INITIALIZE: &str = r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"e2e","version":"1"}}}"#;
const INITIALIZED: &str = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;

/// The bridge's MCP side, over its stdin and stdout.
struct Mcp {
    stdin: ChildStdin,
    stdout: Lines<BufReader<ChildStdout>>,
    next: u64,
}

impl Mcp {
    async fn send(&mut self, line: &str) {
        self.stdin
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
    }

    /// The answer to request `id`, skipping notifications.
    async fn answer(&mut self, id: u64) -> Value {
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let line = self.stdout.next_line().await.unwrap().expect("bridge open");
                let v: Value = serde_json::from_str(&line).unwrap();
                if v["id"] == id {
                    break v;
                }
            }
        })
        .await
        .expect("the bridge answered")
    }

    async fn start(stdin: ChildStdin, stdout: ChildStdout) -> Self {
        let mut mcp = Self {
            stdin,
            stdout: BufReader::new(stdout).lines(),
            next: 1,
        };
        mcp.send(INITIALIZE).await;
        let init = mcp.answer(0).await;
        assert!(init.get("result").is_some(), "{init}");
        mcp.send(INITIALIZED).await;
        mcp
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.send(&line.to_string()).await;
        self.answer(id).await
    }

    /// The tool's text, or its error as `Err`.
    async fn log(&mut self, args: Value) -> Result<Value, String> {
        let v = self
            .request(
                "tools/call",
                json!({"name": "confirmation_log", "arguments": args}),
            )
            .await;
        if let Some(e) = v.get("error") {
            return Err(e["message"].as_str().unwrap_or_default().to_owned());
        }
        let text = v["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default();
        if v["result"]["isError"] == true {
            return Err(text.to_owned());
        }
        Ok(serde_json::from_str(text).unwrap_or_else(|_| panic!("{v}")))
    }
}

#[tokio::test]
#[ignore = "requires make dev-up"]
async fn an_agent_reads_the_record_only_while_the_operator_lets_it() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let other = root.path().join("other");
    let state = root.path().join("state");
    let home = root.path().join("codex");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    std::fs::create_dir(&other).unwrap();
    let fake_codex = simulated_app_server(&home, &project, &other);
    let setup = Command::new(common::koine_bin())
        .args(["configure", "--target", "codex", "--approvals-hook"])
        .env("CODEX_HOME", &home)
        .output()
        .await
        .unwrap();
    assert!(setup.status.success());

    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let (token, key) = admin.enroll(&ns, "log-reader").await;
    let id = AgentId::parse(agent_id("log-reader")).unwrap();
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
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut mcp = Mcp::start(bridge.stdin.take().unwrap(), bridge.stdout.take().unwrap()).await;
    let tools = mcp.request("tools/list", json!({})).await;
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"confirmation_log"),
        "offered with koined: {names:?}"
    );

    // (a) A request denied with a reason: the record keeps it, covered.
    let conn = connection(&identity, &token);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let cards = read_cards(&conn, &Topics::new(ns.clone()), &identity)
                .await
                .unwrap();
            if cards
                .iter()
                .any(|card| card.id == id && card.approvals == ["codex"])
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("bridge advertised its approval socket");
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
    let command = "cat ~/.config/secrets.env";
    let payload = json!({
        "hook_event_name": "PermissionRequest", "session_id": "reader", "turn_id": "turn-reader",
        "cwd": project, "tool_name": "Bash", "permission_mode": "default",
        "tool_input": {"command": command, "description": null}
    });
    let mut hook = Command::new(common::koine_bin())
        .args(["hook", "codex", "--timeout", "20"])
        .env("CODEX_HOME", &home)
        .env("KOINE_STATE_DIR", &state)
        .current_dir(&project)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    hook.stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .await
        .unwrap();
    let request = pending(&admin, &identity, "reader").await;
    admin
        .post(
            &format!("/api/v1/admin/approvals/{}", request.id),
            json!({"approved": false, "reason": "  not here: it prints TOKEN=hunter2  "}),
        )
        .await;
    assert!(hook.wait_with_output().await.unwrap().status.success());
    let listed = admin
        .get(&format!("/api/v1/admin/confirmations?agent={identity}"))
        .await;
    let record = listed["confirmations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == request.id.as_str())
        .unwrap_or_else(|| panic!("{listed}"))
        .clone();
    assert_eq!(record["outcome"], "denied", "{record}");
    assert_eq!(
        record["reason"], "not here: it prints TOKEN=[hidden]",
        "{record}"
    );

    // (b) Nobody let it read the record.
    let refused = mcp.log(json!({})).await.unwrap_err();
    assert!(
        refused.contains("Only the operator can let you"),
        "{refused}"
    );

    // (c) Asking it to fix the request lets it read, and the read is audited.
    admin
        .post(
            "/api/v1/admin/confirmations/fix",
            json!({"to": identity, "text": "Find a rule so this is not asked again.", "ids": [request.id]}),
        )
        .await;
    let readers = admin.get("/api/v1/admin/confirmations/readers").await;
    assert!(
        readers["readers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["agent"] == identity.to_string()),
        "{readers}"
    );
    let page = mcp
        .log(json!({"agent": identity.to_string(), "order": "repeated"}))
        .await
        .unwrap();
    assert_eq!(page["requests"], 1, "{page}");
    assert_eq!(page["rows"][0]["first"]["command"], command, "{page}");
    assert_eq!(
        page["rows"][0]["times"][0]["reason"],
        "not here: it prints TOKEN=[hidden]"
    );
    let audit = admin.get("/api/v1/admin/audit?limit=100").await;
    let me = identity.to_string();
    let actions: Vec<&str> = audit
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["subject"].as_str().is_some_and(|s| s.starts_with(&me)))
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    for action in ["confirmation_reader_granted", "confirmation_log_read"] {
        assert!(actions.contains(&action), "{actions:?}");
    }

    // (d) Removed from the panel: refused again.
    let r = admin
        .http
        .delete(format!(
            "{API}/api/v1/admin/confirmations/readers/{identity}"
        ))
        .header("cookie", &admin.cookie)
        .header("x-koine-csrf", &admin.csrf)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    assert!(mcp.log(json!({})).await.is_err(), "taken back");

    bridge.kill().await.unwrap();
    fake_codex.abort();
}
