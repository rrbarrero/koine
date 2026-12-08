//! Sends the bridge's telemetry batches to koined with the agent's token.

use async_trait::async_trait;
use koine_protocol::telemetry::Batch;
use reqwest::StatusCode;

use super::secrets::Secret;
use crate::ports::{SinkError, TelemetrySink};

/// `POST <api>/api/v1/telemetry`.
pub struct HttpTelemetry {
    http: reqwest::Client,
    url: reqwest::Url,
    token: Secret,
}

impl HttpTelemetry {
    /// Sink for koined's API at `api`.
    pub fn new(http: reqwest::Client, api: &str, token: Secret) -> anyhow::Result<Self> {
        let mut url = reqwest::Url::parse(api)?;
        url.path_segments_mut()
            .map_err(|()| anyhow::anyhow!("invalid API URL"))?
            .pop_if_empty()
            .extend(["api", "v1", "telemetry"]);
        Ok(Self { http, url, token })
    }
}

#[async_trait]
impl TelemetrySink for HttpTelemetry {
    async fn send(&self, batch: &Batch) -> Result<(), SinkError> {
        let response = self
            .http
            .post(self.url.clone())
            .bearer_auth(self.token.expose())
            .json(batch)
            .send()
            .await
            .map_err(|e| SinkError::Failed(e.to_string()))?;
        match response.status() {
            s if s.is_success() => Ok(()),
            // Disabled in koined, or a koined without telemetry; a revoked
            // token will not come back either.
            StatusCode::NOT_FOUND | StatusCode::UNAUTHORIZED => Err(SinkError::Disabled),
            s => Err(SinkError::Failed(format!("HTTP {}", s.as_u16()))),
        }
    }
}
