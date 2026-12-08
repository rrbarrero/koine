//! `POST /api/v1/enroll`: redeem a machine invitation for a machine token.
//! `POST /api/v1/machine/agents`: a machine creates one of its agents.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Json;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;

use super::PublicState;
use super::rate_limit::Endpoint;
use crate::app::enroll::{EnrollError, ProvisionError};
use crate::domain::invite::InviteError;
use crate::ports::StoreError;

/// Stable code of an invitation error, so clients can react to it.
pub fn invite_code(e: &InviteError) -> &'static str {
    match e {
        InviteError::AlreadyUsed => "already_used",
        InviteError::Expired => "expired",
        InviteError::Unknown => "unknown_invite",
        InviteError::NameMismatch(_) => "name_mismatch",
        InviteError::MissingName => "name_required",
        InviteError::BadTtl => "bad_ttl",
        InviteError::NameTooLong => "name_too_long",
    }
}

/// Request body.
#[derive(Debug, Deserialize)]
pub struct EnrollRequest {
    invite_token: String,
    /// Machine name (default: the one the invitation fixes).
    #[serde(default)]
    name: Option<String>,
    /// Sent by clients that understand machine invitations. Older clients,
    /// which enroll single agents, are told to upgrade.
    #[serde(default)]
    machine: bool,
}

/// `POST /api/v1/machine/agents` body.
#[derive(Debug, Deserialize)]
pub struct ProvisionRequest {
    agent_id: String,
    public_key: String,
}

/// `429` with `Retry-After`.
pub fn too_many(retry_after: u64) -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        [("retry-after", retry_after.to_string())],
        Json(json!({ "error": "too many requests" })),
    )
        .into_response()
}

fn error(status: StatusCode, msg: impl std::fmt::Display) -> Response {
    (status, Json(json!({ "error": msg.to_string() }))).into_response()
}

/// Handler.
pub async fn enroll(
    State(state): State<Arc<PublicState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<EnrollRequest>,
) -> Response {
    if let Err(retry) = state.limits.take(Endpoint::Enroll, peer, &headers) {
        return too_many(retry);
    }
    if !req.machine {
        return coded(
            StatusCode::BAD_REQUEST,
            "koine now enrolls whole machines: update koine and run `koine init`",
            "upgrade_client",
        );
    }
    match state
        .enrollment
        .enroll_machine(&req.invite_token, req.name.as_deref())
        .await
    {
        Ok(created) => {
            super::api_groups::publish(&state).await;
            (StatusCode::CREATED, Json(created)).into_response()
        }
        Err(EnrollError::Invalid(m)) => error(StatusCode::BAD_REQUEST, m),
        Err(EnrollError::Store(StoreError::Invite(e))) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string(), "code": invite_code(&e) })),
        )
            .into_response(),
        Err(EnrollError::Store(e @ StoreError::Conflict(_))) => {
            coded(StatusCode::CONFLICT, e, "machine_exists")
        }
        Err(EnrollError::Store(e)) => {
            tracing::error!("enrollment failed: {e}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        }
    }
}

fn coded(status: StatusCode, msg: impl std::fmt::Display, code: &str) -> Response {
    (
        status,
        Json(json!({ "error": msg.to_string(), "code": code })),
    )
        .into_response()
}

/// Handler of `GET /api/v1/machine/agents/{id}`, authenticated with the
/// machine token: `200 {"agent_id", "enabled"}`, or `404 agent_not_found`
/// once an administrator deleted the agent.
pub async fn machine_agent(
    State(state): State<Arc<PublicState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(retry) = state.limits.take(Endpoint::Enroll, peer, &headers) {
        return too_many(retry);
    }
    match state.enrollment.machine_agent(bearer(&headers), &id) {
        Ok(Some(enabled)) => Json(json!({ "agent_id": id, "enabled": enabled })).into_response(),
        Ok(None) => coded(
            StatusCode::NOT_FOUND,
            format!("agent {id} does not exist"),
            "agent_not_found",
        ),
        Err(e) => provision_error(e),
    }
}

/// The bearer token of the request, or an empty string.
fn bearer(headers: &HeaderMap) -> &str {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .unwrap_or_default()
}

fn provision_error(e: ProvisionError) -> Response {
    match e {
        e @ ProvisionError::Unauthorized => coded(StatusCode::UNAUTHORIZED, e, "unauthorized"),
        ProvisionError::Invalid(m) => coded(StatusCode::BAD_REQUEST, m, "invalid"),
        e @ ProvisionError::Taken(_) => coded(StatusCode::CONFLICT, e, "agent_exists"),
        e @ ProvisionError::Disabled(_) => coded(StatusCode::FORBIDDEN, e, "agent_disabled"),
        ProvisionError::Store(e) => {
            tracing::error!("provisioning failed: {e}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        }
    }
}

/// Handler of `POST /api/v1/machine/agents`, authenticated with the
/// machine token as a bearer token.
pub async fn provision(
    State(state): State<Arc<PublicState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<ProvisionRequest>,
) -> Response {
    if let Err(retry) = state.limits.take(Endpoint::Enroll, peer, &headers) {
        return too_many(retry);
    }
    match state
        .enrollment
        .provision(bearer(&headers), &req.agent_id, &req.public_key)
        .await
    {
        Ok(enrolled) => {
            super::api_groups::publish(&state).await;
            (StatusCode::CREATED, Json(enrolled)).into_response()
        }
        Err(e) => provision_error(e),
    }
}
