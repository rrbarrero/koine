//! Operational events: bridges report about themselves, administrators read.

use std::sync::Arc;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use koine_protocol::AgentIdentity;
use koine_protocol::telemetry::Batch;
use serde::Deserialize;
use serde_json::json;

use super::PublicState;
use super::api_admin::{admin_error, session};
use super::api_attachments::{caller, unauthorized};
use super::api_operator::error;
use crate::app::telemetry::IngestError;
use crate::domain::telemetry::{EventQuery, KINDS};

/// `POST /api/v1/telemetry`: a batch of the calling bridge's own events.
/// The agent comes from the token; a disabled koined answers 404, which
/// tells the bridge to stop sending.
pub async fn ingest(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    body: Result<Json<Batch>, JsonRejection>,
) -> Response {
    if !state.telemetry.enabled() {
        return error(StatusCode::NOT_FOUND, "telemetry is disabled");
    }
    let Some(agent) = caller(&state, &headers) else {
        return unauthorized();
    };
    let Json(batch) = match body {
        Ok(body) => body,
        Err(e) => return error(StatusCode::BAD_REQUEST, e.body_text()),
    };
    match state.telemetry.ingest(&agent, &batch) {
        Ok(accepted) => {
            (StatusCode::ACCEPTED, Json(json!({ "accepted": accepted }))).into_response()
        }
        Err(IngestError::Disabled) => error(StatusCode::NOT_FOUND, "telemetry is disabled"),
        Err(IngestError::RateLimited(retry)) => (
            [(header::RETRY_AFTER, retry.to_string())],
            error(StatusCode::TOO_MANY_REQUESTS, "telemetry rate limit"),
        )
            .into_response(),
        Err(e @ IngestError::TooLarge) => error(StatusCode::PAYLOAD_TOO_LARGE, e),
        Err(e @ IngestError::Invalid { .. }) => error(StatusCode::BAD_REQUEST, e),
        Err(IngestError::Store(e)) => {
            tracing::warn!("could not store telemetry: {e}");
            error(StatusCode::SERVICE_UNAVAILABLE, "could not store events")
        }
    }
}

/// `GET /api/v1/admin/telemetry` query.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TelemetryQuery {
    agent: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    since: Option<DateTime<Utc>>,
    until: Option<DateTime<Utc>>,
    before: Option<i64>,
    limit: Option<u32>,
}

/// `GET /api/v1/admin/telemetry?agent=<ns>:<id>&type=&since=&until=&before=&limit=`:
/// events, newest first (default 100, at most 1000). `before` is the
/// smallest `id` of the previous page.
pub async fn query(
    State(state): State<Arc<PublicState>>,
    query: Result<Query<TelemetryQuery>, axum::extract::rejection::QueryRejection>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    let Query(q) = match query {
        Ok(q) => q,
        Err(e) => return error(StatusCode::BAD_REQUEST, e.body_text()),
    };
    let agent = match q.agent.as_deref().map(AgentIdentity::parse).transpose() {
        Ok(agent) => agent,
        Err(e) => return error(StatusCode::BAD_REQUEST, e),
    };
    if let Some(kind) = &q.kind
        && !KINDS.contains(&kind.as_str())
    {
        return error(
            StatusCode::BAD_REQUEST,
            format!("unknown event type {kind}"),
        );
    }
    let filter = EventQuery {
        agent,
        kind: q.kind,
        since: q.since,
        until: q.until,
        before_id: q.before,
        limit: q.limit.unwrap_or(100),
    };
    match state.telemetry.query(filter) {
        Ok(events) => Json(
            events
                .iter()
                .map(|e| {
                    json!({
                        "id": e.id, "at": e.at, "received_at": e.received_at,
                        "agent": e.agent.to_string(), "source": e.source.as_str(),
                        "type": e.kind, "data": e.data,
                    })
                })
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => {
            tracing::warn!("telemetry query failed: {e}");
            error(StatusCode::SERVICE_UNAVAILABLE, "could not read events")
        }
    }
}
