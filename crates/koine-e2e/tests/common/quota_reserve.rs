use std::path::Path;
use std::process::Stdio;

use koine::adapters::profiles::write_private;
use koine_protocol::{AgentKind, AgentQuota, QuotaWindow};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use super::*;

const INITIALIZE: &str = r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"e2e","version":"1"}}}"#;
const INITIALIZED: &str = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;

impl Admin {
    async fn put(&self, path: &str, body: Value) -> Value {
        let r = self
            .http
            .put(format!("{API}{path}"))
            .header("cookie", &self.cookie)
            .header("x-koine-csrf", &self.csrf)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "{path}: {}", r.status());
        r.json().await.unwrap_or(Value::Null)
    }

    async fn delete(&self, path: &str) {
        let r = self
            .http
            .delete(format!("{API}{path}"))
            .header("cookie", &self.cookie)
            .header("x-koine-csrf", &self.csrf)
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "{path}: {}", r.status());
    }
}

/// A wake command that records each message id it is asked to wake for.
fn wake_script(dir: &Path) -> std::path::PathBuf {
    let script = dir.join("wake");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho \"$1\" >> '{}'\n",
            dir.join("woken").display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    script
}

fn woken(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("woken"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// What `koine statusline` would write for Antigravity.
fn write_quota(state: &Path, remaining: f64, resets_at: Option<chrono::DateTime<chrono::Utc>>) {
    let quota = AgentQuota {
        source: AgentKind::Antigravity,
        plan: None,
        measured_at: chrono::Utc::now(),
        windows: vec![
            QuotaWindow::normalized(
                "gemini-5h",
                None,
                remaining,
                resets_at,
                Some(5 * 3600),
                false,
            )
            .unwrap(),
            QuotaWindow::normalized("gemini-weekly", None, 0.9, None, Some(7 * 86_400), false)
                .unwrap(),
        ],
        account: None,
    };
    let path = koine::adapters::quota::quota_file(state, "antigravity");
    write_private(&path, &serde_json::to_vec(&quota).unwrap()).unwrap();
}

async fn card_of(bus: &MqttBus, id: &AgentId) -> Option<AgentCard> {
    bus.agents().await.into_iter().find(|c| &c.id == id)
}

async fn until<T>(what: &str, secs: u64, mut check: impl AsyncFnMut() -> Option<T>) -> T {
    tokio::time::timeout(Duration::from_secs(secs), async {
        loop {
            if let Some(found) = check().await {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

/// A real Antigravity bridge whose quota file starts below the reserve.
struct Paused {
    dir: tempfile::TempDir,
    state: std::path::PathBuf,
    hooks: std::path::PathBuf,
    sender: Agent,
    id: AgentId,
    identity: AgentIdentity,
    bridge: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
}

async fn start_paused(
    admin: &Admin,
    remaining: f64,
    resets_at: chrono::DateTime<chrono::Utc>,
) -> Paused {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let hooks = dir.path().join("hooks");
    koine::adapters::approvals::create_dir(&hooks).unwrap();
    let ns = admin.namespace().await;
    let sender = agent(admin, &ns, "asker").await;
    let (token, key) = admin.enroll(&ns, "paused").await;
    let id = AgentId::parse(agent_id("paused")).unwrap();
    let identity = AgentIdentity::new(ns.clone(), id.clone());
    write_private(&dir.path().join("token"), token.as_bytes()).unwrap();
    write_private(
        &dir.path().join("key"),
        hex::encode(key.to_bytes()).as_bytes(),
    )
    .unwrap();
    write_quota(&state, remaining, Some(resets_at));

    let script = wake_script(dir.path());
    let on_wake = serde_json::to_string(&[script.to_str().unwrap(), "{message_id}"]).unwrap();
    let ca = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/.dev-certs/ca.pem");
    let mut bridge = Command::new(common::koine_bin())
        .args(["bridge", "--target", "antigravity"])
        .args(["--broker", BROKER, "--api-url", API])
        .args(["--namespace", ns.as_str(), "--id", id.as_str()])
        .args(["--on-wake", &on_wake])
        .arg("--wake-state-dir")
        .arg(dir.path().join("wake-state"))
        .args(["--wake-from", sender.identity.agent_id().as_str()])
        .arg("--approval-state-dir")
        .arg(&hooks)
        .arg("--ca-cert")
        .arg(ca)
        .arg("--token-file")
        .arg(dir.path().join("token"))
        .arg("--signing-key-file")
        .arg(dir.path().join("key"))
        .env("KOINE_STATE_DIR", &state)
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = bridge.stdin.take().unwrap();
    for line in [INITIALIZE, INITIALIZED] {
        stdin
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
    }

    Paused {
        dir,
        state,
        hooks,
        sender,
        id,
        identity,
        bridge,
        stdin,
    }
}

/// What the Antigravity tool hook answers for `tool`; `None` when it lets
/// the call through (`allow`, which hands it to Antigravity's own policy).
async fn hook_answer(hooks: &Path, cwd: &Path, tool: &str) -> Option<Value> {
    let mut hook = Command::new(common::koine_bin())
        .args(["hook", "antigravity", "--state-dir"])
        .arg(hooks)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let payload = json!({
        "hookEventName": "PreToolUse",
        "conversationId": "c1",
        "cwd": cwd.display().to_string(),
        "toolCall": {"id": "t1", "name": tool, "args": {"CommandLine": "ls", "AbsolutePath": "/dev/null"}}
    });
    let mut hook_in = hook.stdin.take().unwrap();
    hook_in
        .write_all(payload.to_string().as_bytes())
        .await
        .unwrap();
    drop(hook_in);
    let out = tokio::time::timeout(Duration::from_secs(5), hook.wait_with_output())
        .await
        .expect("the hook answers at once")
        .unwrap();
    let answer: Value = serde_json::from_slice(&out.stdout).expect("the hook always answers");
    (answer != json!({"decision": "allow"})).then_some(answer)
}

/// A signed message from `sender` to `to` that asks for a turn.
async fn peer_wake(sender: &Agent, to: &AgentId) -> Envelope {
    let mut env = Envelope {
        id: MessageId::parse(uuid::Uuid::new_v4().to_string()).unwrap(),
        from: sender.identity.agent_id().clone(),
        to: Some(to.clone()),
        group: None,
        wake: true,
        fyi: false,
        for_user: None,
        text: "please run the report".into(),
        in_reply_to: None,
        hops: 0,
        sent_at: chrono::Utc::now(),
        attachments: Vec::new(),
        signature: None,
        launch: None,
    };
    sender.key.sign(&mut env);
    sender.bus.publish(&env).await.unwrap();
    env
}

/// The whole cycle with a real Antigravity bridge: a window below the
/// reserve pauses it, a peer's wake waits, the tool hook refuses tools, koined
/// wakes it when the window resets, and a fresh reading resumes it.
#[tokio::test]
#[ignore = "requires make dev-up"]
async fn a_window_below_the_reserve_pauses_the_agent_until_koined_wakes_it_and_a_fresh_reading_resumes_it()
 {
    let admin = Admin::login().await;
    admin
        .put(
            "/api/v1/admin/quota-reserves/antigravity",
            json!({"short": 0.2, "long": 0.05}),
        )
        .await;
    // 0.18 is below the 0.20 reserve plus the 2-point margin.
    let resets_at = chrono::Utc::now() + chrono::Duration::seconds(15);
    let Paused {
        dir,
        state,
        hooks,
        sender,
        id,
        identity,
        mut bridge,
        stdin,
    } = start_paused(&admin, 0.18, resets_at).await;

    // The card says it is paused, and until when.
    let pause = until("the pause on the card", 30, async || {
        card_of(&sender.bus, &id).await?.quota_pause
    })
    .await;
    assert_eq!(pause.windows, ["gemini-5h"]);
    assert_eq!(
        pause.until.map(|u| u.timestamp()),
        Some(resets_at.timestamp())
    );

    // The tool hook refuses tools at once, from the local mark.
    let answer = hook_answer(&hooks, dir.path(), "run_command")
        .await
        .expect("a refusal");
    assert_eq!(answer["decision"], "deny", "{answer}");
    assert!(
        answer["reason"]
            .as_str()
            .unwrap()
            .contains("paused for quota until"),
        "{answer}"
    );

    // A peer's wake waits while paused.
    let env = peer_wake(&sender, &id).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(woken(dir.path()).is_empty(), "no turn while paused");

    // At the reset, koined wakes it with a message of its own.
    let first = until("koined's wake after the reset", 60, async || {
        woken(dir.path()).first().cloned()
    })
    .await;
    assert_ne!(
        first,
        env.id.as_str(),
        "the operator's wake, not the peer's"
    );
    assert!(chrono::Utc::now() >= resets_at);

    // The turn it started reads the quota again: back above the reserve.
    write_quota(&state, 1.0, None);
    until("the peer's wake after the resume", 40, async || {
        woken(dir.path())
            .contains(&env.id.as_str().to_owned())
            .then_some(())
    })
    .await;
    until("the pause to leave the card", 10, async || {
        card_of(&sender.bus, &id)
            .await
            .is_some_and(|c| c.quota_pause.is_none())
            .then_some(())
    })
    .await;
    assert!(
        !hooks.join("quota-pause.json").exists(),
        "the hooks see the resume"
    );

    drop(stdin);
    let _ = tokio::time::timeout(Duration::from_secs(20), bridge.wait()).await;

    // Both ends of the pause are queryable events, with window and threshold.
    let events = admin
        .get(&format!(
            "/api/v1/admin/telemetry?agent={identity}&type=pause"
        ))
        .await;
    let events = events.as_array().unwrap();
    assert_eq!(events.len(), 2, "{events:?}");
    let (resumed, paused) = (&events[0]["data"], &events[1]["data"]);
    assert_eq!(paused["outcome"], "paused");
    assert_eq!(paused["window"], "gemini-5h");
    assert_eq!(paused["remaining"], 0.18);
    assert!((paused["threshold"].as_f64().unwrap() - 0.22).abs() < 1e-9);
    assert_eq!(resumed["outcome"], "resumed");
    assert_eq!(resumed["remaining"], 1.0);

    admin
        .put(
            "/api/v1/admin/quota-reserves/antigravity",
            json!({"short": 0.15, "long": 0.05}),
        )
        .await;
}

/// An administrator lets a paused agent spend its reserve: tools and peer
/// wakes go through; taking the override back pauses it again.
#[tokio::test]
#[ignore = "requires make dev-up"]
async fn an_override_lets_a_paused_agent_work_until_an_administrator_takes_it_back() {
    let admin = Admin::login().await;
    // 0.05 is below any reserve the other test sets, so this one changes none.
    let resets_at = chrono::Utc::now() + chrono::Duration::hours(2);
    let Paused {
        dir,
        hooks,
        sender,
        id,
        identity,
        mut bridge,
        stdin,
        ..
    } = start_paused(&admin, 0.05, resets_at).await;
    let paused = async |paused: bool| {
        until(
            if paused {
                "the pause on the card"
            } else {
                "the pause to leave the card"
            },
            45,
            async || {
                card_of(&sender.bus, &id)
                    .await
                    .is_some_and(|c| c.quota_pause.is_some() == paused)
                    .then_some(())
            },
        )
        .await;
    };
    paused(true).await;
    let refusal = hook_answer(&hooks, dir.path(), "view_file")
        .await
        .expect("a refusal while paused");
    assert_eq!(refusal["decision"], "deny", "{refusal}");
    let env = peer_wake(&sender, &id).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(woken(dir.path()).is_empty(), "no turn while paused");

    // The override lasts until the pause would have ended.
    let uri = format!("/api/v1/admin/agents/{identity}/quota-override");
    let set = admin.put(&uri, Value::Null).await;
    let until_at: chrono::DateTime<chrono::Utc> =
        serde_json::from_value(set["until"].clone()).unwrap();
    assert_eq!(until_at.timestamp(), resets_at.timestamp());

    // A paused bridge asks koined often, so it applies within half a minute:
    // the card stops announcing the pause, the hook lets tools through and
    // the waiting peer wake goes out.
    paused(false).await;
    assert!(!hooks.join("quota-pause.json").exists());
    assert_eq!(hook_answer(&hooks, dir.path(), "view_file").await, None);
    until("the peer's wake under the override", 20, async || {
        woken(dir.path())
            .contains(&env.id.as_str().to_owned())
            .then_some(())
    })
    .await;

    // Taken back: the quota is still low, so the pause returns.
    admin.delete(&uri).await;
    paused(true).await;
    let refusal = hook_answer(&hooks, dir.path(), "view_file")
        .await
        .expect("a refusal after the withdrawal");
    assert_eq!(refusal["decision"], "deny", "{refusal}");

    drop(stdin);
    let _ = tokio::time::timeout(Duration::from_secs(20), bridge.wait()).await;

    let events = admin
        .get(&format!(
            "/api/v1/admin/telemetry?agent={identity}&type=override"
        ))
        .await;
    let events = events.as_array().unwrap();
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[0]["data"]["outcome"], "withdrawn");
    assert_eq!(events[1]["data"]["outcome"], "applied");
    assert_eq!(
        events[1]["data"]["until"]
            .as_str()
            .and_then(|u| chrono::DateTime::parse_from_rfc3339(u).ok())
            .map(|u| u.timestamp()),
        Some(resets_at.timestamp())
    );
}
