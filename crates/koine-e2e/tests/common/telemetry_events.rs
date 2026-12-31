use std::path::Path;
use std::process::Stdio;

use koine::adapters::profiles::write_private;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use super::*;

const INITIALIZE: &str = r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"e2e","version":"1"}}}"#;
const INITIALIZED: &str = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;

/// A `codex` that accepts every `codex queue` and records the calls.
fn fake_codex(dir: &Path) -> std::path::PathBuf {
    let script = dir.join("codex");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho \"$1\" >> '{}'\n",
            dir.join("calls").display()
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

fn envelope(from: &Agent, to: &AgentId, text: &str) -> Envelope {
    let mut env = Envelope {
        id: MessageId::parse(uuid::Uuid::new_v4().to_string()).unwrap(),
        from: from.identity.agent_id().clone(),
        to: Some(to.clone()),
        group: None,
        wake: false,
        fyi: false,
        for_user: None,
        text: text.into(),
        in_reply_to: None,
        hops: 0,
        sent_at: chrono::Utc::now(),
        attachments: Vec::new(),
        signature: None,
        launch: None,
    };
    from.key.sign(&mut env);
    env
}

#[tokio::test]
#[ignore = "requires make dev-up"]
async fn a_delivery_and_the_bridges_life_become_queryable_events() {
    let dir = tempfile::tempdir().unwrap();
    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let sender = agent(&admin, &ns, "teller").await;
    let (token, key) = admin.enroll(&ns, "teled").await;
    let id = AgentId::parse(agent_id("teled")).unwrap();
    let identity = AgentIdentity::new(ns.clone(), id.clone());
    write_private(&dir.path().join("token"), token.as_bytes()).unwrap();
    write_private(
        &dir.path().join("key"),
        hex::encode(key.to_bytes()).as_bytes(),
    )
    .unwrap();
    let codex = fake_codex(dir.path());
    let ca = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/.dev-certs/ca.pem");
    let mut bridge = Command::new(common::koine_bin())
        .args([
            "bridge",
            "--target",
            "codex",
            "--no-quota",
            "--no-approvals",
        ])
        .args(["--broker", BROKER, "--api-url", API, "--session", "th_e2e"])
        .args(["--namespace", ns.as_str(), "--id", id.as_str()])
        .arg("--codex-bin")
        .arg(&codex)
        .arg("--ca-cert")
        .arg(ca)
        .arg("--token-file")
        .arg(dir.path().join("token"))
        .arg("--signing-key-file")
        .arg(dir.path().join("key"))
        .env("CODEX_HOME", dir.path().join("codex-home"))
        .env("KOINE_STATE_DIR", dir.path().join("state"))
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
    wait_for_card(&sender.bus, &id).await;

    sender
        .bus
        .publish(&envelope(&sender, &id, "ping"))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        while !dir.path().join("calls").exists() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the message reached the client");

    drop(stdin);
    let status = tokio::time::timeout(Duration::from_secs(20), bridge.wait())
        .await
        .expect("the bridge ended")
        .unwrap();
    assert!(status.success());

    let events = admin
        .get(&format!(
            "/api/v1/admin/telemetry?agent={identity}&limit=100"
        ))
        .await;
    let events = events.as_array().unwrap();
    let of = |kind: &str| {
        events
            .iter()
            .filter(|e| e["type"] == kind)
            .collect::<Vec<_>>()
    };
    let start = of("start");
    assert_eq!(start.len(), 1, "{events:?}");
    assert_eq!(start[0]["data"]["target"], "codex");
    assert_eq!(start[0]["data"]["os"], std::env::consts::OS);
    let delivery = of("delivery");
    assert_eq!(delivery.len(), 1, "{events:?}");
    assert_eq!(delivery[0]["data"]["outcome"], "ok");
    assert_eq!(delivery[0]["data"]["bound"], true);
    assert!(delivery[0]["data"]["latency_ms"].is_u64());
    assert_eq!(of("turn")[0]["data"]["outcome"], "taken");
    assert_eq!(of("stop")[0]["data"]["clean"], true);
    assert!(of("lost").is_empty());
    let raw = serde_json::to_string(events).unwrap();
    assert!(!raw.contains("ping"), "no message content: {raw}");

    // koined saw the publish from the sender's side, without its payload.
    let sent = admin
        .get(&format!(
            "/api/v1/admin/telemetry?agent={}&type=publish",
            sender.identity
        ))
        .await;
    let sent = sent.as_array().unwrap();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["source"], "broker");
    assert_eq!(sent[0]["data"]["to"]["agent"], id.as_str());
    assert_eq!(sent[0]["data"]["allowed"], true);

    // Volume of this session, for sizing: one message in, one bridge life.
    let mut counts = std::collections::BTreeMap::new();
    for e in events.iter().chain(sent.iter()) {
        *counts
            .entry(e["type"].as_str().unwrap().to_owned())
            .or_insert(0) += 1;
    }
    eprintln!("telemetry volume for one delivered message: {counts:?}");
}
