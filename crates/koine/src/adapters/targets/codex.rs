//! Codex: pushes with `codex queue --thread <id> --message <text>`. The
//! thread comes from the `threadId` Codex sends in every tool call's
//! `_meta`, an explicit binding, or the only eligible thread in the cwd.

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

/// Allow time for both MCP startup and the delivery of a pending batch.
const BIND_TIMEOUT: Duration = Duration::from_secs(60);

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
        let thread = match session {
            Some(s) => s.to_owned(),
            None => self
                .discover()
                .await
                .map_err(|e| PushError::Transient(format!("{e:#}")))?,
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
            // Recheck the directory on each unbound delivery. A second
            // thread can open after the first message was delivered.
            discovered: false,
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

/// The only eligible loaded top-level thread whose cwd is `cwd`.
pub async fn discover_thread(codex_home: &Path, cwd: &str) -> anyhow::Result<Option<String>> {
    tokio::time::timeout(DISCOVERY_TIMEOUT, discover(codex_home, cwd))
        .await
        .context("Codex app-server did not answer in time")?
}

async fn discover(codex_home: &Path, cwd: &str) -> anyhow::Result<Option<String>> {
    let mut rpc = Rpc::connect(codex_home).await?;
    let threads = rpc.loaded_threads().await?;
    let _ = rpc.ws.close(None).await;
    select_thread(&threads, cwd)
}

/// Do not select a thread by recency when the identity is ambiguous.
fn select_thread(threads: &[(String, Value)], cwd: &str) -> anyhow::Result<Option<String>> {
    let mut candidates = threads
        .iter()
        .filter(|(_, t)| t["cwd"].as_str() == Some(cwd) && t["parentThreadId"].is_null());
    let first = candidates.next();
    if candidates.next().is_some() {
        bail!("multiple loaded Codex threads with cwd {cwd}; bind the intended thread explicitly");
    }
    Ok(first
        .filter(|(_, t)| t["canAcceptDirectInput"].as_bool() != Some(false))
        .map(|(id, _)| id.clone()))
}

/// Bind exactly the thread a client has opened or resumed, without starting
/// a turn. The thread-specific status request waits for its MCP connection.
pub async fn bind_thread(codex_home: &Path, server: &str, thread: &str) -> anyhow::Result<()> {
    let thread = thread.trim();
    if thread.is_empty() {
        bail!("Codex thread id must not be empty");
    }
    tokio::time::timeout(BIND_TIMEOUT, async {
        let mut rpc = Rpc::connect(codex_home).await?;
        rpc.call(
            "mcpServerStatus/list",
            json!({"threadId": thread, "serverName": server, "detail": "toolsAndAuthOnly"}),
        )
        .await?;
        let result = rpc.call(
            "mcpServer/tool/call",
            json!({"threadId": thread, "server": server, "tool": "bind_session", "arguments": {"session_id": thread}}),
        )
        .await?;
        if result["isError"].as_bool() == Some(true) {
            bail!("Koine could not bind Codex thread {thread}: {}", result["content"]);
        }
        anyhow::ensure!(result["content"].is_array(), "invalid Koine bind response");
        let _ = rpc.ws.close(None).await;
        Ok(())
    })
    .await
    .context("timed out waiting for the Codex MCP connection or bind")?
}

pub(crate) struct Rpc {
    ws: tokio_tungstenite::WebSocketStream<UnixStream>,
    next_id: u64,
}

impl Rpc {
    pub(crate) async fn connect(codex_home: &Path) -> anyhow::Result<Self> {
        let path = control_socket(codex_home);
        let stream = UnixStream::connect(&path)
            .await
            .with_context(|| format!("Codex app-server not reachable at {}", path.display()))?;
        let (ws, _) = tokio_tungstenite::client_async("ws://localhost/", stream)
            .await
            .context("control socket handshake failed")?;
        let mut rpc = Self { ws, next_id: 0 };
        rpc.call(
            "initialize",
            json!({ "clientInfo": { "name": "koine", "title": null, "version": env!("CARGO_PKG_VERSION") } }),
        )
        .await?;
        rpc.notify("initialized").await?;
        Ok(rpc)
    }

    pub(crate) async fn loaded_threads(&mut self) -> anyhow::Result<Vec<(String, Value)>> {
        let loaded = self.call("thread/loaded/list", json!({})).await?;
        // A partial result can hide another thread for the same project.
        anyhow::ensure!(
            loaded["nextCursor"].is_null(),
            "incomplete loaded thread list"
        );
        let ids = loaded["data"]
            .as_array()
            .context("invalid loaded thread list")?;
        let mut threads = Vec::with_capacity(ids.len());
        for id in ids {
            let id = id.as_str().context("invalid loaded thread id")?;
            let read = self.call("thread/read", json!({ "threadId": id })).await?;
            anyhow::ensure!(
                read["thread"]["cwd"].is_string(),
                "invalid Codex thread {id}"
            );
            threads.push((id.to_owned(), read["thread"].clone()));
        }
        Ok(threads)
    }

    async fn notify(&mut self, method: &str) -> anyhow::Result<()> {
        let msg = json!({ "method": method }).to_string();
        self.ws.send(Message::Text(msg.into())).await?;
        Ok(())
    }

    /// Sends a request and waits for its response, skipping notifications.
    pub(crate) async fn call(&mut self, method: &str, params: Value) -> anyhow::Result<Value> {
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
    use crate::app::inbox::Inbox;
    use crate::testing::{inbound, tracked};
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    #[test]
    fn thread_id_comes_from_meta() {
        let t = CodexTarget::new("codex".into(), None, "/w".into());
        let mut meta = Map::new();
        meta.insert("threadId".into(), json!("th_1"));
        assert_eq!(t.caller_session(&meta, None).as_deref(), Some("th_1"));
        assert!(t.caller_session(&Map::new(), Some("x")).is_none());
    }

    #[test]
    fn selects_the_only_top_level_thread_in_cwd() {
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
                "old".into(),
                json!({"cwd": "/w", "parentThreadId": null, "updatedAt": 10}),
            ),
            (
                "new".into(),
                json!({"cwd": "/w", "parentThreadId": null, "recencyAt": 20, "canAcceptDirectInput": false}),
            ),
        ];
        assert_eq!(
            select_thread(&threads[..3], "/w").unwrap().as_deref(),
            Some("old")
        );
        assert!(select_thread(&threads, "/w").is_err());
        assert!(select_thread(&threads[3..], "/w").unwrap().is_none());
        assert!(select_thread(&threads, "/none").unwrap().is_none());
    }

    fn serve_control_requests(
        home: &Path,
        requests: impl IntoIterator<Item = (&'static str, Option<Value>, Value)>,
    ) -> tokio::task::JoinHandle<()> {
        let path = control_socket(home);
        std::fs::create_dir(path.parent().unwrap()).unwrap();
        let listener = tokio::net::UnixListener::bind(path).unwrap();
        let requests: Vec<_> = [
            ("initialize", None, json!({})),
            ("initialized", None, Value::Null),
        ]
        .into_iter()
        .chain(requests)
        .collect();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            for (method, params, result) in requests {
                let request = socket.next().await.unwrap().unwrap().into_text().unwrap();
                let request: Value = serde_json::from_str(&request).unwrap();
                assert_eq!(request["method"], method);
                if let Some(params) = params {
                    assert_eq!(request["params"], params);
                }
                if let Some(id) = request.get("id") {
                    socket
                        .send(Message::Text(
                            json!({"id":id,"result":result}).to_string().into(),
                        ))
                        .await
                        .unwrap();
                }
            }
        })
    }

    #[tokio::test]
    async fn binds_the_exact_thread_after_waiting_for_its_mcp_connection() {
        let home = tempfile::tempdir().unwrap();
        let server = serve_control_requests(
            home.path(),
            [
                (
                    "mcpServerStatus/list",
                    Some(
                        json!({"threadId":"old","serverName":"koine","detail":"toolsAndAuthOnly"}),
                    ),
                    json!({"data":[{"name":"koine","runtimeStatus":"connected"}]}),
                ),
                (
                    "mcpServer/tool/call",
                    Some(
                        json!({"threadId":"old","server":"koine","tool":"bind_session","arguments":{"session_id":"old"}}),
                    ),
                    json!({"content":[{"type":"text","text":"bound"}]}),
                ),
            ],
        );
        bind_thread(home.path(), "koine", "old").await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn ambiguous_delivery_stays_pending_until_explicitly_bound() {
        let home = tempfile::tempdir().unwrap();
        let server = serve_control_requests(
            home.path(),
            [
                (
                    "thread/loaded/list",
                    Some(json!({})),
                    json!({"data":["new","old"]}),
                ),
                (
                    "thread/read",
                    Some(json!({"threadId":"new"})),
                    json!({"thread":{"cwd":"/w","updatedAt":20}}),
                ),
                (
                    "thread/read",
                    Some(json!({"threadId":"old"})),
                    json!({"thread":{"cwd":"/w","updatedAt":10}}),
                ),
            ],
        );
        let target = CodexTarget::new("true".into(), Some(home.path().to_owned()), "/w".into());
        let inbox = Inbox::new(Arc::new(target), None, None);
        let (message, acknowledgements) = tracked("m1", "alice");
        inbox.receive(message).await;
        let pending = inbox.status().await;
        assert_eq!(pending.pending, 1);
        assert_eq!(pending.session, None);
        assert!(
            pending
                .last_error
                .unwrap()
                .contains("multiple loaded Codex threads")
        );
        assert_eq!(acknowledgements.load(Ordering::SeqCst), 0);
        assert_eq!(inbox.bind(Some("old".into())).await.unwrap(), 1);
        let delivered = inbox.status().await;
        assert_eq!(delivered.pending, 0);
        assert_eq!(delivered.last_delivery.as_deref(), Some("old"));
        assert_eq!(acknowledgements.load(Ordering::SeqCst), 1);
        server.await.unwrap();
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
