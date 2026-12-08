use std::path::Path;
use std::process::Stdio;

use koine::adapters::logs;
use koine::adapters::profiles::write_private;
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};

use super::*;

const INITIALIZE: &str = r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"e2e","version":"1"}}}"#;
const INITIALIZED: &str = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
/// A request before `initialize`: the MCP handshake fails on it.
const TOOLS_FIRST: &str = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;

fn spawn_bridge(dir: &Path, ns: &Namespace, id: &AgentId) -> Child {
    let ca = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/.dev-certs/ca.pem");
    Command::new(common::koine_bin())
        .args([
            "bridge",
            "--target",
            "generic",
            "--no-quota",
            "--broker",
            BROKER,
        ])
        .args(["--namespace", ns.as_str(), "--id", id.as_str()])
        .arg("--ca-cert")
        .arg(ca)
        .arg("--token-file")
        .arg(dir.join("token"))
        .arg("--signing-key-file")
        .arg(dir.join("key"))
        .env("KOINE_STATE_DIR", dir.join("state"))
        .env("KOINE_LOG", "debug")
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

/// Sends `lines` to the bridge, closes its stdin and waits for it to end.
async fn run_to_end(mut bridge: Child, lines: &[&str]) -> std::process::ExitStatus {
    let mut stdin = bridge.stdin.take().unwrap();
    for line in lines {
        stdin
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
    }
    drop(stdin);
    tokio::time::timeout(Duration::from_secs(20), bridge.wait())
        .await
        .expect("the bridge ended")
        .unwrap()
}

async fn wait_for_card(
    conn: &Connection,
    identity: &AgentIdentity,
    ready: impl Fn(&AgentCard) -> bool,
) -> AgentCard {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let cards = read_cards(conn, &Topics::new(identity.namespace().clone()), identity)
                .await
                .unwrap();
            if let Some(card) = cards
                .into_iter()
                .find(|c| &c.id == identity.agent_id() && ready(c))
            {
                break card;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the card reached the broker")
}

#[tokio::test]
#[ignore = "requires make dev-up"]
async fn a_failed_bridge_run_is_logged_recorded_published_and_cleared() {
    let dir = tempfile::tempdir().unwrap();
    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let (token, key) = admin.enroll(&ns, "failing").await;
    let id = AgentId::parse(agent_id("failing")).unwrap();
    let identity = AgentIdentity::new(ns.clone(), id.clone());
    write_private(&dir.path().join("token"), token.as_bytes()).unwrap();
    write_private(
        &dir.path().join("key"),
        hex::encode(key.to_bytes()).as_bytes(),
    )
    .unwrap();
    let state = dir.path().join("state");
    let failure = logs::failure_file(&state, &identity);
    let log = logs::log_file(&state, &identity);
    let conn = connection(&identity, &token);

    // 1. The client speaks before `initialize`: the run fails and says why.
    let status = run_to_end(spawn_bridge(dir.path(), &ns, &id), &[TOOLS_FIRST]).await;
    assert!(!status.success());
    let recorded = logs::read_failure(&failure).expect("failure recorded");
    assert!(
        recorded.error.starts_with("MCP handshake failed"),
        "{}",
        recorded.error
    );
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text.contains("bridge starting"), "{text}");
    assert!(
        text.contains("stopped with an error: MCP handshake failed"),
        "{text}"
    );
    let secret = token.split_once('.').map_or(token.as_str(), |(_, s)| s);
    for written in [&text, &std::fs::read_to_string(&failure).unwrap()] {
        assert!(
            !written.contains(&token) && !written.contains(secret),
            "token in {written}"
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&log), 0o600);
        assert_eq!(mode(&failure), 0o600);
        assert_eq!(mode(log.parent().unwrap()), 0o700);
        assert_eq!(mode(&state.join("logs")), 0o700);
    }

    // 2. The next start publishes it on the card; a clean end clears it.
    let bridge = spawn_bridge(dir.path(), &ns, &id);
    let card = wait_for_card(&conn, &identity, |c| c.online).await;
    assert_eq!(card.last_failure.as_ref(), Some(&recorded));
    let status = run_to_end(bridge, &[INITIALIZE, INITIALIZED]).await;
    assert!(status.success());
    assert!(!failure.exists(), "a clean end clears the record");
    let last = wait_for_card(&conn, &identity, |c| !c.online).await;
    assert!(last.last_failure.is_none(), "{:?}", last.last_failure);
    assert!(std::fs::read_to_string(&log).unwrap().contains("stopped"));
}
