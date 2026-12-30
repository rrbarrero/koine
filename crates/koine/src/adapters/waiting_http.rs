//! What waits, told to koined over HTTP with the agent's token.

use async_trait::async_trait;
use koine_protocol::waiting::WaitReport;
use reqwest::StatusCode;

use super::secrets::Secret;
use crate::app::waiting::WaitingApi;
use crate::ports::TaskApiError;

/// `PUT <api>/api/v1/waiting`.
pub struct HttpWaiting {
    http: reqwest::Client,
    url: reqwest::Url,
    token: Secret,
}

impl HttpWaiting {
    /// Client for koined's API at `api`.
    pub fn new(http: reqwest::Client, api: &str, token: Secret) -> anyhow::Result<Self> {
        let mut url = reqwest::Url::parse(api)?;
        url.path_segments_mut()
            .map_err(|()| anyhow::anyhow!("invalid API URL"))?
            .pop_if_empty()
            .extend(["api", "v1", "waiting"]);
        Ok(Self { http, url, token })
    }
}

#[async_trait]
impl WaitingApi for HttpWaiting {
    async fn report(&self, report: &WaitReport) -> Result<(), TaskApiError> {
        let status = self
            .http
            .put(self.url.clone())
            .bearer_auth(self.token.expose())
            .json(report)
            .send()
            .await
            .map_err(|e| TaskApiError::Failed(e.without_url().to_string()))?
            .status();
        match status {
            s if s.is_success() => Ok(()),
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED => {
                Err(TaskApiError::Unsupported)
            }
            s => Err(TaskApiError::Failed(format!("HTTP {}", s.as_u16()))),
        }
    }
}
