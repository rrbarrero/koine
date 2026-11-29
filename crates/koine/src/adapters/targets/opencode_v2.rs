//! OpenCode v2: pushes through its authenticated local background service.
//! The service file (`{url, password}`) is reloaded on every operation,
//! because a service restart can rotate both port and password.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use async_trait::async_trait;
use koine_protocol::AgentKind;
use reqwest::{Client, RequestBuilder, Url};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{http_failure, opencode_v1, render};
use crate::ports::{Delivered, Inbound, PushError, TargetAdapter, ToolSet};

/// Contents of the OpenCode v2 service state file.
#[derive(Deserialize)]
pub struct Service {
    url: String,
    password: String,
}

impl Service {
    /// Reads and validates the service file.
    pub async fn load(path: &Path) -> anyhow::Result<Self> {
        let bytes = tokio::fs::read(path)
            .await
            .context("cannot read OpenCode v2 service state")?;
        let service: Self =
            serde_json::from_slice(&bytes).context("invalid OpenCode v2 service state")?;
        service.validate()?;
        Ok(service)
    }

    /// Only `http://127.0.0.1[:port]` or `http://[::1][:port]`, without
    /// credentials, path, query or fragment, and with a password.
    fn validate(&self) -> anyhow::Result<()> {
        let url = Url::parse(&self.url).context("invalid OpenCode v2 service URL")?;
        if url.scheme() != "http"
            || !matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
            || self.password.is_empty()
        {
            bail!("OpenCode v2 service must use an authenticated loopback HTTP endpoint");
        }
        Ok(())
    }

    async fn latest(&self, http: &Client, cwd: &str) -> anyhow::Result<String> {
        let mut url = Url::parse(&format!("{}/api/session", self.url.trim_end_matches('/')))?;
        url.query_pairs_mut().extend_pairs([
            ("directory", cwd),
            ("archived", "false"),
            ("parentID", "null"),
            ("limit", "100"),
        ]);
        let response: Value = http
            .get(url)
            .basic_auth("opencode", Some(&self.password))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        select_session(&response, cwd)
            .with_context(|| format!("no OpenCode v2 root session in {cwd}; call bind_session"))
    }

    fn prompt(&self, http: &Client, session: &str, text: String) -> anyhow::Result<RequestBuilder> {
        // Session ids are opaque path segments, never URL syntax.
        let mut url = Url::parse(&self.url)?;
        url.path_segments_mut()
            .map_err(|()| anyhow::anyhow!("invalid service URL"))?
            .clear()
            .extend(["api", "session", session, "prompt"]);
        Ok(http
            .post(url)
            .basic_auth("opencode", Some(&self.password))
            .json(&json!({ "text": text })))
    }
}

/// Live root sessions in `cwd`, busy before idle, then most recent.
fn select_session(response: &Value, cwd: &str) -> Option<String> {
    response["data"]
        .as_array()?
        .iter()
        .filter(|s| {
            s["location"]["directory"].as_str() == Some(cwd)
                && s["parentID"].is_null()
                && s["time"]["archived"].is_null()
        })
        .max_by_key(|s| {
            let time = &s["time"];
            (
                time["busy"].as_u64().unwrap_or(0) > time["idle"].as_u64().unwrap_or(0),
                time["updated"].as_u64().unwrap_or(0),
            )
        })
        .and_then(|s| s["id"].as_str())
        .map(str::to_owned)
}

/// OpenCode v2 target.
#[derive(Debug, Clone)]
pub struct OpencodeV2Target {
    http: Client,
    service_file: PathBuf,
    cwd: String,
}

impl OpencodeV2Target {
    /// Target reading the service state from `service_file`.
    pub fn new(http: Client, service_file: PathBuf, cwd: String) -> Self {
        Self {
            http,
            service_file,
            cwd,
        }
    }
}

#[async_trait]
impl TargetAdapter for OpencodeV2Target {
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
        opencode_v1::caller_session(meta, hint)
    }

    async fn infer_session(&self) -> anyhow::Result<String> {
        Service::load(&self.service_file)
            .await?
            .latest(&self.http, &self.cwd)
            .await
    }

    async fn push(&self, msg: &Inbound, session: Option<&str>) -> Result<Delivered, PushError> {
        let transient = |e: anyhow::Error| PushError::Transient(format!("{e:#}"));
        let service = Service::load(&self.service_file).await.map_err(transient)?;
        let session = match session {
            Some(s) => s.to_owned(),
            None => service
                .latest(&self.http, &self.cwd)
                .await
                .map_err(transient)?,
        };
        let resp = service
            .prompt(&self.http, &session, render(msg))
            .map_err(transient)?
            .send()
            .await
            .map_err(|e| PushError::Transient(format!("OpenCode v2 service unreachable: {e}")))?;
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
         session in this directory, bound automatically from native tool metadata; if a message \
         seems missing, call session_status to see the bound session and any push error, and \
         bind_session (no argument) to rebind."
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{inbound, mock_http};

    async fn service_file(dir: &Path, url: &str, password: &str) -> PathBuf {
        let path = dir.join("service.json");
        tokio::fs::write(
            &path,
            json!({ "url": url, "password": password }).to_string(),
        )
        .await
        .unwrap();
        path
    }

    #[tokio::test]
    async fn reloads_service_port_and_password_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = service_file(dir.path(), "http://127.0.0.1:40001", "old").await;
        let first = Service::load(&path).await.unwrap();
        service_file(dir.path(), "http://127.0.0.1:40002", "new").await;
        let second = Service::load(&path).await.unwrap();
        assert_ne!(first.url, second.url);
        assert_ne!(first.password, second.password);
    }

    #[test]
    fn rejects_non_loopback_and_url_credentials() {
        for url in [
            "http://example.org",
            "https://127.0.0.1",
            "http://user@127.0.0.1",
            "http://127.0.0.1/?token=x",
            "http://127.0.0.1/path",
            "http://10.0.0.1:4096",
        ] {
            let s = Service {
                url: url.into(),
                password: "private".into(),
            };
            assert!(s.validate().is_err(), "{url}");
        }
        let empty = Service {
            url: "http://127.0.0.1:1".into(),
            password: String::new(),
        };
        assert!(empty.validate().is_err());
        let ok = Service {
            url: "http://127.0.0.1:49374".into(),
            password: "private".into(),
        };
        assert!(ok.validate().is_ok());
    }

    #[test]
    fn selects_only_live_root_in_correct_directory_and_prefers_busy() {
        let response = json!({"data": [
            {"id":"other", "location":{"directory":"/other"}, "time":{"updated":999}},
            {"id":"child", "parentID":"parent", "location":{"directory":"/w"}, "time":{"updated":999}},
            {"id":"archived", "location":{"directory":"/w"}, "time":{"updated":999,"archived":1}},
            {"id":"idle", "location":{"directory":"/w"}, "time":{"updated":100,"busy":1,"idle":2}},
            {"id":"busy", "location":{"directory":"/w"}, "time":{"updated":50,"busy":3,"idle":2}}
        ]});
        assert_eq!(select_session(&response, "/w").as_deref(), Some("busy"));
        assert!(select_session(&response, "/missing").is_none());
    }

    #[tokio::test]
    async fn push_authenticates_and_posts_text() {
        let (url, requests) = mock_http(vec![200]).await;
        let dir = tempfile::tempdir().unwrap();
        let path = service_file(dir.path(), &url, "test-password").await;
        let t = OpencodeV2Target::new(crate::testing::http(), path, "/w".into());
        let delivered = t
            .push(&inbound("m1", "alice", None), Some("ses_test"))
            .await
            .unwrap();
        assert_eq!(delivered.session.as_deref(), Some("ses_test"));
        let req = requests.lock().unwrap()[0].clone();
        assert!(
            req.starts_with("POST /api/session/ses_test/prompt HTTP/1.1"),
            "{req}"
        );
        assert!(req.to_lowercase().contains("authorization: basic "));
        let body: Value = serde_json::from_str(req.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert!(
            body["text"]
                .as_str()
                .unwrap()
                .starts_with("[koine] Message from alice")
        );
    }
}
