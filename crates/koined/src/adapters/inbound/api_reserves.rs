//! Quota reserves: bridges read them with the agent's token, administrators
//! read and change them.

use std::sync::Arc;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use koine_protocol::QuotaReserve;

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

/// `GET /api/v1/quota/reserves`: every client's reserve, for a bridge.
pub async fn for_agent(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if caller(&state, &headers).is_none() {
        return unauthorized();
    }
    all(&state)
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
