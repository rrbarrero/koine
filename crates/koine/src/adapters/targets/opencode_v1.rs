//! OpenCode v1: pushes through the local HTTP server
//! (`POST /session/<id>/prompt_async`). The session comes from the binding
//! plugin's hidden `__session` argument, or is the busy (else latest) root
//! session in this directory.

use std::collections::{HashMap, HashSet};

use anyhow::Context;
use async_trait::async_trait;
use koine_protocol::AgentKind;
use serde_json::{Map, Value, json};

use super::{http_failure, render};
use crate::ports::{Delivered, Inbound, PushError, TargetAdapter, ToolSet};

/// `_meta` key OpenCode v2 uses for the caller's session.
pub const SESSION_META: &str = "ai.opencode/sessionID";

/// OpenCode v1 target.
#[derive(Debug, Clone)]
pub struct OpencodeV1Target {
    http: reqwest::Client,
    base_url: String,
    cwd: String,
}

impl OpencodeV1Target {
    /// Target talking to the OpenCode server at `base_url`.
    pub fn new(http: reqwest::Client, base_url: &str, cwd: String) -> Self {
        Self {
            http,
            base_url: base_url.trim_end_matches('/').to_owned(),
            cwd,
        }
    }

    async fn latest(&self) -> anyhow::Result<String> {
        let sessions: Vec<Value> = self
            .http
            .get(format!("{}/session", self.base_url))
            .send()
            .await
            .context("OpenCode server unreachable (start OpenCode with --port)")?
            .error_for_status()?
            .json()
            .await?;
        // Best effort: older servers may not expose /session/status.
        let busy = match self
            .http
            .get(format!("{}/session/status", self.base_url))
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r
                .json::<HashMap<String, Value>>()
                .await
                .unwrap_or_default()
                .into_iter()
                .filter(|(_, v)| v["type"].as_str() == Some("busy"))
                .map(|(id, _)| id)
                .collect(),
            _ => HashSet::new(),
        };
        select_session(&sessions, &self.cwd, &busy).with_context(|| {
            format!(
                "no OpenCode session in {}; bind one with bind_session",
                self.cwd
            )
        })
    }
}

/// Session the caller reports: OpenCode v2 `_meta` first, then the v1
/// plugin's `__session` hint.
pub fn caller_session(meta: &Map<String, Value>, hint: Option<&str>) -> Option<String> {
    meta.get(SESSION_META)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or(hint)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Root sessions in `cwd`, busy first, then most recently updated. Never
/// falls back to another directory.
fn select_session(sessions: &[Value], cwd: &str, busy: &HashSet<String>) -> Option<String> {
    let roots: Vec<&Value> = sessions
        .iter()
        .filter(|s| s["directory"].as_str() == Some(cwd) && s["parentID"].is_null())
        .collect();
    let updated = |s: &&&Value| s["time"]["updated"].as_f64().unwrap_or(0.0);
    let pick = |busy_only: bool| {
        roots
            .iter()
            .filter(|s| !busy_only || s["id"].as_str().is_some_and(|id| busy.contains(id)))
            .max_by(|a, b| updated(a).total_cmp(&updated(b)))
            .and_then(|s| s["id"].as_str())
            .map(str::to_owned)
    };
    pick(true).or_else(|| pick(false))
}

#[async_trait]
impl TargetAdapter for OpencodeV1Target {
    fn kind(&self) -> AgentKind {
        AgentKind::Opencode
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

    fn caller_session(&self, meta: &Map<String, Value>, hint: Option<&str>) -> Option<String> {
        caller_session(meta, hint)
    }

    async fn infer_session(&self) -> anyhow::Result<String> {
        self.latest().await
    }

    async fn push(&self, msg: &Inbound, session: Option<&str>) -> Result<Delivered, PushError> {
        let session = match session {
            Some(s) => s.to_owned(),
            None => self
                .latest()
                .await
                .map_err(|e| PushError::Transient(format!("{e:#}")))?,
        };
        let resp = self
            .http
            .post(format!("{}/session/{session}/prompt_async", self.base_url))
            .json(&json!({ "parts": [{ "type": "text", "text": render(msg) }] }))
            .send()
            .await
            .map_err(|e| {
                PushError::Transient(format!(
                    "OpenCode server unreachable (start OpenCode with --port): {e}"
                ))
            })?;
        let status = resp.status();
        if !status.is_success() {
            let detail = resp.text().await.unwrap_or_default();
            return Err(http_failure("OpenCode", status.as_u16(), &detail));
        }
        Ok(Delivered {
            session: Some(session),
            discovered: false,
        })
    }

    fn instructions(&self) -> &'static str {
        "Incoming messages appear as user messages starting with [koine]. Delivery targets the busy \
         session in this directory; if a message seems missing, call session_status to see the bound \
         session and any push error, and bind_session (no argument) to rebind. OpenCode v1 needs the \
         binding plugin to report the session."
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{inbound, mock_http};

    fn session(id: &str, dir: &str, updated: f64, parent: Option<&str>) -> Value {
        json!({ "id": id, "directory": dir, "parentID": parent, "time": { "updated": updated } })
    }

    #[test]
    fn select_prefers_busy_root_and_never_crosses_directory() {
        let sessions = vec![
            session("idle", "/w", 100.0, None),
            session("busy", "/w", 50.0, None),
            session("child", "/w", 99.0, Some("busy")),
            session("other", "/x", 999.0, None),
        ];
        let busy: HashSet<String> = ["busy".into(), "child".into()].into();
        assert_eq!(
            select_session(&sessions, "/w", &busy).as_deref(),
            Some("busy")
        );
        assert_eq!(
            select_session(&sessions, "/w", &HashSet::new()).as_deref(),
            Some("idle")
        );
        assert!(select_session(&sessions, "/none", &busy).is_none());
    }

    #[test]
    fn v2_metadata_wins_over_the_v1_hint() {
        let mut meta = Map::new();
        meta.insert(SESSION_META.into(), json!("ses_v2"));
        assert_eq!(
            caller_session(&meta, Some("ses_v1")).as_deref(),
            Some("ses_v2")
        );
        assert_eq!(
            caller_session(&Map::new(), Some(" ses_v1 ")).as_deref(),
            Some("ses_v1")
        );
        assert_eq!(caller_session(&Map::new(), Some(" ")), None);
    }

    #[tokio::test]
    async fn push_classifies_http_status() {
        for (code, expect_ok) in [(204, true), (413, false), (404, false), (500, false)] {
            let (url, requests) = mock_http(vec![code]).await;
            let t = OpencodeV1Target::new(crate::testing::http(), &url, "/w".into());
            let result = t.push(&inbound("m1", "a", None), Some("ses")).await;
            assert_eq!(result.is_ok(), expect_ok, "{code}");
            match code {
                413 => assert!(matches!(result, Err(PushError::Rejected(_)))),
                404 => assert!(matches!(result, Err(PushError::Permanent(_)))),
                500 => assert!(matches!(result, Err(PushError::Transient(_)))),
                _ => {}
            }
            let req = requests.lock().unwrap()[0].clone();
            assert!(req.starts_with("POST /session/ses/prompt_async "), "{req}");
        }
    }
}
