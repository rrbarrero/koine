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
use std::collections::BTreeMap;

use crate::app::telemetry::{IngestError, Window};
use crate::domain::telemetry::{EventQuery, KINDS, StoredEvent};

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
    let filter = match filter(q) {
        Ok(filter) => filter,
        Err(e) => return error(StatusCode::BAD_REQUEST, e),
    };
    match state.telemetry.query(filter) {
        Ok(events) => Json(events.iter().map(event_json).collect::<Vec<_>>()).into_response(),
        Err(e) => {
            tracing::warn!("telemetry query failed: {e}");
            error(StatusCode::SERVICE_UNAVAILABLE, "could not read events")
        }
    }
}

/// The filters of a query, checked.
fn filter(q: TelemetryQuery) -> Result<EventQuery, String> {
    let agent = q
        .agent
        .as_deref()
        .map(AgentIdentity::parse)
        .transpose()
        .map_err(|e| e.to_string())?;
    if let Some(kind) = &q.kind
        && !KINDS.contains(&kind.as_str())
    {
        return Err(format!("unknown event type {kind}"));
    }
    if let (Some(since), Some(until)) = (q.since, q.until)
        && since >= until
    {
        return Err("since must be before until".into());
    }
    Ok(EventQuery {
        agent,
        kind: q.kind,
        since: q.since,
        until: q.until,
        before_id: q.before,
        limit: q.limit.unwrap_or(100),
    })
}

/// One event as the API shows it.
fn event_json(e: &StoredEvent) -> serde_json::Value {
    json!({
        "id": e.id, "at": e.at, "received_at": e.received_at,
        "agent": e.agent.to_string(), "source": e.source.as_str(),
        "type": e.kind, "data": e.data,
    })
}

/// Header set on an export that left out older events.
pub const TRUNCATED_HEADER: &str = "x-koine-export-truncated";

/// `GET /api/v1/admin/telemetry/export?agent=&type=&since=&until=`: the
/// matching events as JSON Lines, oldest first; the newest [`MAX_EXPORT`]
/// when more match, with `x-koine-export-truncated: true`.
pub async fn export(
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
    if q.before.is_some() || q.limit.is_some() {
        return error(
            StatusCode::BAD_REQUEST,
            "an export takes no before or limit",
        );
    }
    let name = format!(
        "koine-events-{}.jsonl",
        q.agent.as_deref().unwrap_or("all").replace(':', "-")
    );
    let filter = match filter(q) {
        Ok(filter) => filter,
        Err(e) => return error(StatusCode::BAD_REQUEST, e),
    };
    let telemetry = state.telemetry.clone();
    let result = tokio::task::spawn_blocking(move || telemetry.export(filter)).await;
    match result {
        Ok(Ok((events, truncated))) => {
            let mut body = String::new();
            for e in &events {
                body.push_str(&event_json(e).to_string());
                body.push('\n');
            }
            (
                [
                    (header::CONTENT_TYPE, "application/x-ndjson".to_owned()),
                    (
                        header::CONTENT_DISPOSITION,
                        format!("attachment; filename=\"{name}\""),
                    ),
                    (
                        header::HeaderName::from_static(TRUNCATED_HEADER),
                        truncated.to_string(),
                    ),
                ],
                body,
            )
                .into_response()
        }
        Ok(Err(e)) => {
            tracing::warn!("telemetry export failed: {e}");
            error(StatusCode::SERVICE_UNAVAILABLE, "could not read events")
        }
        Err(e) => {
            tracing::warn!("telemetry export failed: {e}");
            error(StatusCode::SERVICE_UNAVAILABLE, "could not read events")
        }
    }
}

/// `GET /api/v1/admin/telemetry/summary` query.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SummaryQuery {
    window: Option<String>,
}

/// `GET /api/v1/admin/telemetry/summary?window=1h|24h|7d|30d` (default 24h):
/// counters of the window, in all, by host and by working group.
pub async fn summary(
    State(state): State<Arc<PublicState>>,
    query: Result<Query<SummaryQuery>, axum::extract::rejection::QueryRejection>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    let Query(q) = match query {
        Ok(q) => q,
        Err(e) => return error(StatusCode::BAD_REQUEST, e.body_text()),
    };
    let Some(window) = Window::parse(q.window.as_deref().unwrap_or("24h")) else {
        return error(StatusCode::BAD_REQUEST, "window is 1h, 24h, 7d or 30d");
    };
    // Hosts as the panel shows them: the card's, else the machine that
    // created the agent. The operator is the panel itself.
    let mut hosts: BTreeMap<AgentIdentity, String> = BTreeMap::new();
    match state.admin.list_agents() {
        Ok(agents) => {
            for a in agents {
                hosts.insert(
                    a.identity.clone(),
                    a.machine.map(|m| m.to_string()).unwrap_or_default(),
                );
            }
        }
        Err(e) => {
            tracing::warn!("telemetry summary: {e}");
            return error(StatusCode::SERVICE_UNAVAILABLE, "could not read agents");
        }
    }
    for card in state.live.snapshot() {
        if card.id.as_str() == "operator" {
            continue;
        }
        hosts.insert(
            AgentIdentity::new(card.namespace.clone(), card.id.clone()),
            card.host.clone(),
        );
    }
    let groups = state.groups.list().unwrap_or_default();
    let agents: Vec<_> = hosts.into_iter().collect();
    let telemetry = state.telemetry.clone();
    let result =
        tokio::task::spawn_blocking(move || telemetry.summary(window, &agents, &groups)).await;
    match result {
        Ok(Ok(s)) => Json(json!({
            "window": s.window.as_str(), "since": s.since, "until": s.until,
            "total": s.total,
            "hosts": s.hosts.iter().map(|h| json!({
                "host": h.key, "agents": h.agents, "counters": h.counters,
            })).collect::<Vec<_>>(),
            "groups": s.groups.iter().map(|g| json!({
                "id": format!("{}:{}", g.key.0, g.key.1), "namespace": g.key.0.as_str(),
                "name": g.key.1.as_str(), "agents": g.agents, "counters": g.counters,
            })).collect::<Vec<_>>(),
        }))
        .into_response(),
        Ok(Err(e)) => {
            tracing::warn!("telemetry summary failed: {e}");
            error(StatusCode::SERVICE_UNAVAILABLE, "could not read events")
        }
        Err(e) => {
            tracing::warn!("telemetry summary failed: {e}");
            error(StatusCode::SERVICE_UNAVAILABLE, "could not read events")
        }
    }
}

/// `GET /api/v1/admin/telemetry/usage?window=1h|24h|7d|30d` (default 7d):
/// quota spent per turn by account and window, quota pauses, deliveries and
/// messages per agent, and the messages between agents. Worked out from
/// the window's events; never their content.
pub async fn usage(
    State(state): State<Arc<PublicState>>,
    query: Result<Query<SummaryQuery>, axum::extract::rejection::QueryRejection>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    let Query(q) = match query {
        Ok(q) => q,
        Err(e) => return error(StatusCode::BAD_REQUEST, e.body_text()),
    };
    let Some(window) = Window::parse(q.window.as_deref().unwrap_or("7d")) else {
        return error(StatusCode::BAD_REQUEST, "window is 1h, 24h, 7d or 30d");
    };
    let clients: BTreeMap<AgentIdentity, String> = state
        .live
        .snapshot()
        .into_iter()
        .map(|card| {
            (
                AgentIdentity::new(card.namespace.clone(), card.id.clone()),
                card.kind.as_str().to_owned(),
            )
        })
        .collect();
    let groups = state.groups.list().unwrap_or_default();
    let telemetry = state.telemetry.clone();
    let result = tokio::task::spawn_blocking(move || telemetry.usage(window, &groups)).await;
    let report = match result {
        Ok(Ok(report)) => report,
        Ok(Err(e)) => {
            tracing::warn!("telemetry usage failed: {e}");
            return error(StatusCode::SERVICE_UNAVAILABLE, "could not read events");
        }
        Err(e) => {
            tracing::warn!("telemetry usage failed: {e}");
            return error(StatusCode::SERVICE_UNAVAILABLE, "could not read events");
        }
    };
    let u = &report.usage;
    let quota: Vec<_> = u
        .quota
        .iter()
        .map(|q| {
            let client = q.agents.iter().find_map(|a| clients.get(a));
            let mut row = serde_json::to_value(q).unwrap_or_default();
            row["client"] = json!(client);
            row
        })
        .collect();
    let pairs: Vec<_> = u
        .pairs
        .iter()
        .zip(&report.pair_groups)
        .map(|(pair, groups)| {
            json!({
                "from": pair.from.to_string(),
                "to": pair.to.as_ref().map(ToString::to_string),
                "allowed": pair.allowed, "denied": pair.denied,
                "groups": groups.iter().map(|g| g.as_str()).collect::<Vec<_>>(),
            })
        })
        .collect();
    Json(json!({
        "window": report.window.as_str(), "since": report.since, "until": report.until,
        "quota": quota, "pauses": u.pauses, "agents": u.agents, "pairs": pairs,
        "failures_by_hour": u.failures_by_hour,
    }))
    .into_response()
}
