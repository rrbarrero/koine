//! Codex: pushes with `codex queue --thread <id> --message <text>`. The
//! thread comes from the `threadId` Codex sends in every tool call's
//! `_meta`, or is discovered from the local Codex app-server by cwd.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use koine_protocol::AgentKind;
use serde_json::{Map, Value, json};
use tokio::net::UnixStream;
use tokio_tungstenite::tungstenite::Message;

use super::{meta_str, render};
use crate::ports::{Delivered, Inbound, PushError, TargetAdapter, ToolSet};

/// Bound on talking to the app-server.
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(5);

/// Bound on the `codex queue` subprocess.
const QUEUE_TIMEOUT: Duration = Duration::from_secs(30);

/// Codex target.
#[derive(Debug, Clone)]
pub struct CodexTarget {
    bin: PathBuf,
    home: Option<PathBuf>,
    cwd: String,
}

impl CodexTarget {
    /// Target using `bin`, the Codex home (`$CODEX_HOME` or `~/.codex`) and
    /// the agent's working directory.
    pub fn new(bin: PathBuf, home: Option<PathBuf>, cwd: String) -> Self {
        Self { bin, home, cwd }
    }

    async fn discover(&self) -> anyhow::Result<String> {
        let home = self.home.as_deref().context("cannot locate CODEX_HOME")?;
        discover_thread(home, &self.cwd)
            .await?
            .with_context(|| format!("no loaded Codex thread with cwd {}", self.cwd))
    }
}

/// `$CODEX_HOME`, or `~/.codex`.
pub fn codex_home() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("CODEX_HOME") {
        return Some(PathBuf::from(home));
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".codex"))
}

#[async_trait]
impl TargetAdapter for CodexTarget {
    fn kind(&self) -> AgentKind {
        AgentKind::Codex
    }

    fn supports_direct_push(&self) -> bool {
        true
    }

    fn exposes_tools(&self) -> ToolSet {
        ToolSet {
            bind_session: true,
            ..ToolSet::default()
        }
    }

    fn caller_session(&self, meta: &Map<String, Value>, _hint: Option<&str>) -> Option<String> {
        meta_str(meta, "threadId")
    }

    async fn infer_session(&self) -> anyhow::Result<String> {
        self.discover().await
    }

    async fn push(&self, msg: &Inbound, session: Option<&str>) -> Result<Delivered, PushError> {
        let (thread, discovered) = match session {
            Some(s) => (s.to_owned(), false),
            None => (
                self.discover()
                    .await
                    .map_err(|e| PushError::Transient(format!("{e:#}")))?,
                true,
            ),
        };
        let mut command = tokio::process::Command::new(&self.bin);
        command
            .args(["queue", "--thread", &thread, "--message", &render(msg)])
            .stdin(std::process::Stdio::null())
            // Kill the child if the future is dropped on timeout.
            .kill_on_drop(true);
        let out = tokio::time::timeout(QUEUE_TIMEOUT, command.output())
            .await
            .map_err(|_| {
                PushError::Transient(format!(
                    "codex queue timed out after {}s",
                    QUEUE_TIMEOUT.as_secs()
                ))
            })?
            .map_err(|e| {
                PushError::Transient(format!("failed to run {}: {e}", self.bin.display()))
            })?;
        if !out.status.success() {
            return Err(PushError::Transient(format!(
                "codex queue failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        Ok(Delivered {
            session: Some(thread),
            discovered,
        })
    }

    fn instructions(&self) -> &'static str {
        "Incoming messages appear as user messages starting with [koine]. After sending a message, \
         do not sleep, wait, or poll inbox solely for its reply. Finish your turn; the reply will be \
         queued into this thread when it arrives."
    }
}

fn control_socket(codex_home: &Path) -> PathBuf {
    codex_home
        .join("app-server-control")
        .join("app-server-control.sock")
}

/// Most recently updated loaded top-level thread whose cwd is `cwd`, asked
/// to the Codex app-server over its control socket (WebSocket over a Unix
/// socket, JSON-RPC without the `jsonrpc` field).
pub async fn discover_thread(codex_home: &Path, cwd: &str) -> anyhow::Result<Option<String>> {
    tokio::time::timeout(DISCOVERY_TIMEOUT, discover(codex_home, cwd))
        .await
        .context("Codex app-server did not answer in time")?
}

async fn discover(codex_home: &Path, cwd: &str) -> anyhow::Result<Option<String>> {
    let path = control_socket(codex_home);
    let stream = UnixStream::connect(&path)
        .await
        .with_context(|| format!("Codex app-server not reachable at {}", path.display()))?;
    let (ws, _) = tokio_tungstenite::client_async("ws://localhost/", stream)
        .await
        .context("control socket handshake failed")?;
    let mut rpc = Rpc { ws, next_id: 0 };
    rpc.call(
        "initialize",
        json!({ "clientInfo": { "name": "koine", "title": null, "version": env!("CARGO_PKG_VERSION") } }),
    )
    .await?;
    rpc.notify("initialized").await?;
    let loaded = rpc.call("thread/loaded/list", json!({})).await?;
    let mut threads = Vec::new();
    for id in loaded["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        match rpc.call("thread/read", json!({ "threadId": id })).await {
            Ok(read) => threads.push((id.to_owned(), read["thread"].clone())),
            Err(e) => tracing::debug!(%id, "thread/read failed: {e:#}"),
        }
    }
    let _ = rpc.ws.close(None).await;
    Ok(select_thread(&threads, cwd))
}

/// Top-level threads in `cwd` that accept direct input, most recent first.
fn select_thread(threads: &[(String, Value)], cwd: &str) -> Option<String> {
    threads
        .iter()
        .filter(|(_, t)| {
            t["cwd"].as_str() == Some(cwd)
                && t["parentThreadId"].is_null()
                && t["canAcceptDirectInput"].as_bool() != Some(false)
        })
        .max_by_key(|(_, t)| {
            t["recencyAt"]
                .as_i64()
                .or(t["updatedAt"].as_i64())
                .unwrap_or(0)
        })
        .map(|(id, _)| id.clone())
}

struct Rpc {
    ws: tokio_tungstenite::WebSocketStream<UnixStream>,
    next_id: u64,
}

impl Rpc {
    async fn notify(&mut self, method: &str) -> anyhow::Result<()> {
        let msg = json!({ "method": method }).to_string();
        self.ws.send(Message::Text(msg.into())).await?;
        Ok(())
    }

    /// Sends a request and waits for its response, skipping notifications.
    async fn call(&mut self, method: &str, params: Value) -> anyhow::Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        let msg = json!({ "id": id, "method": method, "params": params }).to_string();
        self.ws.send(Message::Text(msg.into())).await?;
        while let Some(frame) = self.ws.next().await {
            let Message::Text(text) = frame? else {
                continue;
            };
            let reply: Value = serde_json::from_str(&text)?;
            if reply["id"].as_u64() != Some(id) {
                continue;
            }
            if let Some(err) = reply.get("error") {
                bail!("{method}: {err}");
            }
            return Ok(reply["result"].clone());
        }
        bail!("control socket closed during {method}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::inbound;

    #[test]
    fn thread_id_comes_from_meta() {
        let t = CodexTarget::new("codex".into(), None, "/w".into());
        let mut meta = Map::new();
        meta.insert("threadId".into(), json!("th_1"));
        assert_eq!(t.caller_session(&meta, None).as_deref(), Some("th_1"));
        assert!(t.caller_session(&Map::new(), Some("x")).is_none());
    }

    #[test]
    fn selects_the_latest_top_level_thread_in_cwd() {
        let threads = vec![
            (
                "other".into(),
                json!({"cwd": "/x", "parentThreadId": null, "recencyAt": 99}),
            ),
            (
                "child".into(),
                json!({"cwd": "/w", "parentThreadId": "p", "recencyAt": 99}),
            ),
            (
                "busy".into(),
                json!({"cwd": "/w", "parentThreadId": null, "recencyAt": 90, "canAcceptDirectInput": false}),
            ),
            (
                "old".into(),
                json!({"cwd": "/w", "parentThreadId": null, "updatedAt": 10}),
            ),
            (
                "new".into(),
                json!({"cwd": "/w", "parentThreadId": null, "recencyAt": 20}),
            ),
        ];
        assert_eq!(select_thread(&threads, "/w").as_deref(), Some("new"));
        assert!(select_thread(&threads, "/none").is_none());
    }

    #[tokio::test]
    async fn push_runs_codex_queue_with_the_thread() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("args");
        let script = dir.path().join("codex");
        std::fs::write(
            &script,
            format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n", log.display()),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let t = CodexTarget::new(script, None, "/w".into());
        let delivered = t
            .push(&inbound("m1", "alice", None), Some("th_9"))
            .await
            .unwrap();
        assert_eq!(delivered.session.as_deref(), Some("th_9"));
        assert!(!delivered.discovered);
        let args = std::fs::read_to_string(log).unwrap();
        assert!(args.starts_with("queue\n--thread\nth_9\n--message\n[koine] Message from alice"));
    }

    #[tokio::test]
    async fn failing_codex_queue_is_transient() {
        let t = CodexTarget::new("/bin/false".into(), None, "/w".into());
        let err = t
            .push(&inbound("m1", "a", None), Some("th"))
            .await
            .unwrap_err();
        assert!(matches!(err, PushError::Transient(_)));
    }
}
