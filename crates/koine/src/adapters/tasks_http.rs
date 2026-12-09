//! Group tasks in koined over HTTP, with the agent's token.

use async_trait::async_trait;
use reqwest::StatusCode;
use serde_json::{Value, json};

use super::secrets::Secret;
use crate::ports::{TaskApi, TaskApiError};

/// `<api>/api/v1/...`.
pub struct HttpTasks {
    http: reqwest::Client,
    base: reqwest::Url,
    token: Secret,
}

impl HttpTasks {
    /// Client for koined's API at `api`.
    pub fn new(http: reqwest::Client, api: &str, token: Secret) -> anyhow::Result<Self> {
        let base = reqwest::Url::parse(api)?;
        if base.cannot_be_a_base() {
            anyhow::bail!("invalid API URL");
        }
        Ok(Self { http, base, token })
    }

    /// The URL of `path`, each part percent-encoded as one segment.
    fn url(&self, path: &[&str]) -> reqwest::Url {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .expect("checked in new")
            .pop_if_empty()
            .extend(["api", "v1"])
            .extend(path);
        url
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> Result<Value, TaskApiError> {
        let response = req
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(|e| TaskApiError::Failed(e.to_string()))?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|e| TaskApiError::Failed(e.to_string()))?;
        let body: Option<Value> = serde_json::from_str(&text).ok();
        if status.is_success() {
            return Ok(body.unwrap_or_else(|| json!({ "ok": true })));
        }
        let message = body
            .as_ref()
            .and_then(|b| b["error"].as_str())
            .map(str::to_owned);
        match (status, message) {
            // An unknown route answers without a JSON error: an older koined.
            (StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED, None) => {
                Err(TaskApiError::Unsupported)
            }
            (s, Some(m)) if s.is_client_error() => Err(TaskApiError::Refused(m)),
            (s, m) => Err(TaskApiError::Failed(format!(
                "HTTP {}{}",
                s.as_u16(),
                m.map(|m| format!(": {m}")).unwrap_or_default()
            ))),
        }
    }
}

#[async_trait]
impl TaskApi for HttpTasks {
    async fn get(&self, path: &[&str]) -> Result<Value, TaskApiError> {
        self.send(self.http.get(self.url(path))).await
    }

    async fn post(&self, path: &[&str], body: Value) -> Result<Value, TaskApiError> {
        self.send(self.http.post(self.url(path)).json(&body)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_part_is_one_segment() {
        let t = HttpTasks::new(
            crate::testing::http(),
            "https://bus.example.com/",
            Secret::new("t".into()),
        )
        .unwrap();
        assert_eq!(
            t.url(&["subtasks", "tk-1/../x?", "assign"]).as_str(),
            "https://bus.example.com/api/v1/subtasks/tk-1%2F..%2Fx%3F/assign"
        );
    }
}
