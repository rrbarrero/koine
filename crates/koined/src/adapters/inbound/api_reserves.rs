//! Quota reserves: bridges read them with the agent's token, administrators
//! read and change them.

use std::sync::Arc;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use koine_protocol::{AgentIdentity, QuotaReserve};
use serde_json::json;

use super::PublicState;
use super::api_admin::{admin_error, session};
use super::api_attachments::{caller, unauthorized};
use super::api_operator::error;
use crate::app::reserves::ReserveError;

fn all(state: &PublicState) -> Response {
    match state.reserves.all() {
        Ok(reserves) => Json(reserves).into_response(),
        Err(e) => {
            tracing::warn!("could not read the quota reserves: {e}");
            error(
                StatusCode::SERVICE_UNAVAILABLE,
                "could not read the reserves",
            )
        }
    }
}

/// `GET /api/v1/quota/reserves`: every client's reserve for a bridge, and
/// until when its own agent ignores the reserve, if it does.
pub async fn for_agent(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    let Some(agent) = caller(&state, &headers) else {
        return unauthorized();
    };
    match state.reserves.for_agent(&agent) {
        Ok(reserves) => Json(reserves).into_response(),
        Err(e) => {
            tracing::warn!("could not read the quota reserves: {e}");
            error(
                StatusCode::SERVICE_UNAVAILABLE,
                "could not read the reserves",
            )
        }
    }
}

/// `PUT /api/v1/admin/agents/{id}/quota-override`: the agent ignores the
/// reserve until its current pause ends, or for 24 hours. Answers
/// `{"until": ...}`.
pub async fn ignore(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(by) => by,
        Err(e) => return admin_error(&e),
    };
    let agent = match AgentIdentity::parse(&id) {
        Ok(agent) => agent,
        Err(e) => return error(StatusCode::BAD_REQUEST, e),
    };
    let pause_until = state
        .live
        .get(&agent)
        .filter(|card| card.online)
        .and_then(|card| card.quota_pause)
        .and_then(|pause| pause.until);
    match state.reserves.ignore(&by.username, &agent, pause_until) {
        Ok(until) => Json(json!({ "until": until })).into_response(),
        Err(e) => {
            tracing::warn!("could not store a quota override: {e}");
            error(
                StatusCode::SERVICE_UNAVAILABLE,
                "could not store the override",
            )
        }
    }
}

/// `DELETE /api/v1/admin/agents/{id}/quota-override`: back to the reserve.
pub async fn stop_ignoring(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(by) => by,
        Err(e) => return admin_error(&e),
    };
    let agent = match AgentIdentity::parse(&id) {
        Ok(agent) => agent,
        Err(e) => return error(StatusCode::BAD_REQUEST, e),
    };
    match state.reserves.stop_ignoring(&by.username, &agent) {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => error(
            StatusCode::NOT_FOUND,
            "this agent does not ignore the reserve",
        ),
        Err(e) => {
            tracing::warn!("could not remove a quota override: {e}");
            error(
                StatusCode::SERVICE_UNAVAILABLE,
                "could not remove the override",
            )
        }
    }
}

/// `GET /api/v1/admin/quota-reserves`.
pub async fn list(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    all(&state)
}

/// `PUT /api/v1/admin/quota-reserves/{client}` with `{"short": 0.15, "long": 0.05}`.
pub async fn set(
    State(state): State<Arc<PublicState>>,
    Path(client): Path<String>,
    headers: HeaderMap,
    body: Result<Json<QuotaReserve>, JsonRejection>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(by) => by,
        Err(e) => return admin_error(&e),
    };
    let Json(reserve) = match body {
        Ok(body) => body,
        Err(e) => return error(StatusCode::BAD_REQUEST, e.body_text()),
    };
    match state.reserves.set(&by.username, &client, reserve) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e @ ReserveError::UnknownClient(_)) => error(StatusCode::NOT_FOUND, e),
        Err(e @ ReserveError::Invalid) => error(StatusCode::BAD_REQUEST, e),
        Err(ReserveError::Store(e)) => {
            tracing::warn!("could not store a quota reserve: {e}");
            error(
                StatusCode::SERVICE_UNAVAILABLE,
                "could not store the reserve",
            )
        }
    }
}
