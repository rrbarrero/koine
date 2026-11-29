//! `POST /api/v1/enroll`: redeem an invitation for an agent token.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Json;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;

use super::PublicState;
use super::rate_limit::Endpoint;
use crate::app::enroll::EnrollError;
use crate::domain::invite::InviteError;
use crate::ports::StoreError;

/// Stable code of an invitation error, so clients can react to it.
pub fn invite_code(e: &InviteError) -> &'static str {
    match e {
        InviteError::AlreadyUsed => "already_used",
        InviteError::Expired => "expired",
        InviteError::Unknown => "unknown_invite",
        InviteError::IdMismatch(_) => "agent_id_mismatch",
        InviteError::MissingAgentId => "agent_id_required",
        InviteError::BadTtl => "bad_ttl",
        InviteError::StaleRecovery => "stale_recovery",
        InviteError::RecoveryKeyRequired => "recovery_key_required",
    }
}

/// Request body.
#[derive(Debug, Deserialize)]
pub struct EnrollRequest {
    invite_token: String,
    #[serde(default)]
    agent_id: Option<String>,
    #[serde(default)]
    public_key: Option<String>,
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
    match state
        .enrollment
        .enroll(
            &req.invite_token,
            req.agent_id.as_deref(),
            req.public_key.as_deref(),
        )
        .await
    {
        Ok(enrolled) => (StatusCode::CREATED, Json(enrolled)).into_response(),
        Err(EnrollError::Invalid(m)) => error(StatusCode::BAD_REQUEST, m),
        Err(EnrollError::Store(StoreError::Invite(e))) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string(), "code": invite_code(&e) })),
        )
            .into_response(),
        Err(EnrollError::Store(e @ StoreError::Conflict(_))) => (
            StatusCode::CONFLICT,
            Json(json!({ "error": e.to_string(), "code": "agent_exists" })),
        )
            .into_response(),
        Err(EnrollError::Store(e)) => {
            tracing::error!("enrollment failed: {e}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        }
    }
}
