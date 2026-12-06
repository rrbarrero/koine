//! Selects OpenCode's API on each operation, without hiding broken v2 state.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::Context;
use async_trait::async_trait;
use koine_protocol::AgentKind;
use serde_json::{Map, Value};

use super::{opencode_v1::OpencodeV1Target, opencode_v2::OpencodeV2Target};
use crate::ports::{Delivered, Inbound, PushError, TargetAdapter, ToolSet};

/// Default endpoint when no service file or explicit URL is available.
pub const DEFAULT_OPENCODE_URL: &str = "http://127.0.0.1:4096";

const V2_HINT: &str = "OpenCode v2 autodetected; pass --opencode-url to force v1";

/// XDG state takes precedence; empty/relative XDG paths are ignored.
/// Without either directory there is no autodetection path: use v1.
pub fn service_path(state: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    state
        .filter(|p| p.is_absolute())
        .map(Path::to_path_buf)
        .or_else(|| {
            home.filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.join(".local/state"))
        })
        .map(|p| p.join("opencode/service.json"))
}

/// Only a missing file permits falling back to v1.
fn present(result: std::io::Result<std::fs::Metadata>) -> anyhow::Result<bool> {
    match result {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).context("cannot inspect OpenCode v2 service state"),
    }
}

/// Automatic selection; explicit CLI overrides bypass this wrapper.
pub struct OpencodeAutoTarget {
    v1: OpencodeV1Target,
    v2: Option<OpencodeV2Target>,
    service_file: Option<PathBuf>,
}

impl OpencodeAutoTarget {
    /// Paths and v1 endpoint are injected, including in tests.
    pub fn new(
        http: reqwest::Client,
        service_file: Option<PathBuf>,
        v1_url: &str,
        cwd: String,
    ) -> Self {
        Self {
            v1: OpencodeV1Target::new(http.clone(), v1_url, cwd.clone()),
            v2: service_file
                .clone()
                .map(|p| OpencodeV2Target::new(http, p, cwd)),
            service_file,
        }
    }

    /// Remembers OpenCode v2 sessions in `memory` (see
    /// [`OpencodeV2Target::with_memory`]).
    #[must_use]
    pub fn with_memory(mut self, memory: Option<super::opencode_v2::SessionMemory>) -> Self {
        self.v2 = self.v2.map(|v2| v2.with_memory(memory));
        self
    }

    async fn v2(&self) -> anyhow::Result<Option<&OpencodeV2Target>> {
        match &self.service_file {
            Some(path) if present(tokio::fs::metadata(path).await).context(V2_HINT)? => {
                Ok(self.v2.as_ref())
            }
            _ => Ok(None),
        }
    }
}

#[async_trait]
impl TargetAdapter for OpencodeAutoTarget {
    fn kind(&self) -> AgentKind {
        self.v1.kind()
    }

    fn supports_direct_push(&self) -> bool {
        self.v1.supports_direct_push()
    }

    fn exposes_tools(&self) -> ToolSet {
        self.v1.exposes_tools()
    }

    fn caller_session(&self, meta: &Map<String, Value>, hint: Option<&str>) -> Option<String> {
        self.v1.caller_session(meta, hint)
    }

    async fn infer_session(&self) -> anyhow::Result<String> {
        match self.v2().await? {
            Some(v2) => v2.infer_session().await.context(V2_HINT),
            None => self.v1.infer_session().await,
        }
    }

    fn session_bound(&self, session: &str) {
        if let Some(v2) = &self.v2 {
            v2.session_bound(session);
        }
    }

    async fn push(&self, msg: &Inbound, session: Option<&str>) -> Result<Delivered, PushError> {
        match self
            .v2()
            .await
            .map_err(|e| PushError::Transient(format!("{e:#}")))?
        {
            Some(v2) => v2.push(msg, session).await.map_err(|e| match e {
                PushError::Transient(s) => PushError::Transient(format!("{V2_HINT}: {s}")),
                PushError::Permanent(s) => PushError::Permanent(format!("{V2_HINT}: {s}")),
                PushError::Rejected(s) => PushError::Rejected(format!("{V2_HINT}: {s}")),
                PushError::TimedOut(s) => PushError::TimedOut(format!("{V2_HINT}: {s}")),
            }),
            None => self.v1.push(msg, session).await,
        }
    }

    fn instructions(&self) -> &'static str {
        "Incoming messages appear as user messages starting with [koine]. Your session is bound \
         from your koine tool calls, or discovered in this directory. OpenCode v2 is detected \
         from its local service state; otherwise the v1 server is used. If a message seems \
         missing, call session_status to see pending messages and any push error; use \
         bind_session to bind your session."
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{http, inbound, mock_http};
    use serde_json::json;

    #[test]
    fn resolves_xdg_state_then_home_without_environment_mutation() {
        let home = Path::new("/test-home");
        assert_eq!(
            service_path(Some(Path::new("/state")), Some(home)),
            Some(PathBuf::from("/state/opencode/service.json"))
        );
        for state in [None, Some(Path::new("")), Some(Path::new("relative"))] {
            assert_eq!(
                service_path(state, Some(home)),
                Some(home.join(".local/state/opencode/service.json"))
            );
        }
        assert_eq!(service_path(None, None), None);
        assert_eq!(service_path(None, Some(Path::new(""))), None);
        assert!(service_path(Some(Path::new("/state")), None).is_some());
    }

    #[test]
    fn only_not_found_is_absence() {
        assert!(!present(Err(ErrorKind::NotFound.into())).unwrap());
        for kind in [
            ErrorKind::PermissionDenied,
            ErrorKind::NotADirectory,
            ErrorKind::Other,
        ] {
            assert!(present(Err(kind.into())).is_err());
        }
    }

    async fn write_service(path: &Path, url: &str, password: &str) {
        tokio::fs::write(path, json!({"url":url,"password":password}).to_string())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn switches_apis_as_service_appears_rotates_and_disappears() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("service.json");
        let (v1, requests1) = mock_http(vec![204, 204]).await;
        let (v2, requests2) = mock_http(vec![200]).await;
        let (restarted, requests3) = mock_http(vec![200]).await;
        let target = OpencodeAutoTarget::new(http(), Some(path.clone()), &v1, "/w".into());
        let msg = inbound("m", "alice", None);
        target.push(&msg, Some("session")).await.unwrap();
        write_service(&path, &v2, "old").await;
        target.push(&msg, Some("session")).await.unwrap();
        write_service(&path, &restarted, "new").await;
        target.push(&msg, Some("session")).await.unwrap();
        tokio::fs::remove_file(&path).await.unwrap();
        target.push(&msg, Some("session")).await.unwrap();
        let r1 = requests1.lock().unwrap();
        assert_eq!(r1.len(), 2);
        assert!(
            r1.iter()
                .all(|r| r.starts_with("POST /session/session/prompt_async "))
        );
        let r2 = requests2.lock().unwrap();
        let r3 = requests3.lock().unwrap();
        assert!(r2[0].starts_with("POST /api/session/session/prompt "));
        let auth = |r: &str| {
            r.lines()
                .find(|l| l.to_lowercase().starts_with("authorization:"))
                .unwrap()
                .to_owned()
        };
        assert_ne!(auth(&r2[0]), auth(&r3[0]));
    }

    #[tokio::test]
    async fn broken_v2_never_sends_to_v1() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("service.json");
        let (v1, requests) = mock_http(vec![204; 10]).await;
        let target = OpencodeAutoTarget::new(http(), Some(path.clone()), &v1, "/w".into());
        let msg = inbound("m", "alice", None);
        for data in [
            "not json",
            r#"{"url":"http://example.org","password":"secret"}"#,
        ] {
            tokio::fs::write(&path, data).await.unwrap();
            let err = target.push(&msg, Some("s")).await.unwrap_err();
            assert!(err.to_string().contains("--opencode-url"));
            assert!(target.infer_session().await.is_err());
        }
        // A closed local listener models a stale service without any external I/O.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        write_service(&path, &url, "secret").await;
        let err = target.push(&msg, Some("s")).await.unwrap_err();
        assert!(err.to_string().contains("service unreachable"));
        // A non-directory ancestor is an I/O error, not absence.
        let invalid = OpencodeAutoTarget::new(http(), Some(path.join("child")), &v1, "/w".into());
        assert!(invalid.push(&msg, Some("s")).await.is_err());
        assert!(requests.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn infers_sessions_using_the_selected_api() {
        use axum::{Json, Router, routing::get};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new()
            .route(
                "/session",
                get(|| async { Json(json!([{"id":"v1","directory":"/w","time":{"updated":1}}])) }),
            )
            .route("/session/status", get(|| async { Json(json!({})) }))
            .route(
                "/api/session",
                get(|| async { Json(json!({"data":[{"id":"v2","location":{"directory":"/w"}}]})) }),
            );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("service.json");
        let target = OpencodeAutoTarget::new(http(), Some(path.clone()), &url, "/w".into());
        assert_eq!(target.infer_session().await.unwrap(), "v1");
        write_service(&path, &url, "secret").await;
        assert_eq!(target.infer_session().await.unwrap(), "v2");
        // No resolved HOME/XDG path keeps v1 even when a v2 service exists.
        let no_path = OpencodeAutoTarget::new(http(), None, &url, "/w".into());
        assert_eq!(no_path.infer_session().await.unwrap(), "v1");
        server.abort();
    }
}
