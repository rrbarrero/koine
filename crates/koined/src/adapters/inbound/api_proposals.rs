//! Proposals and roles over HTTP. Agents propose and read with their token;
//! only an administrator's session, with CSRF, decides or sets a role.

use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use super::PublicState;
use super::api_admin::{admin_error, session};
use super::api_attachments::{caller, unauthorized};
use super::api_operator::error;
use crate::app::proposals::ProposalsError;
use crate::domain::proposal::{Change, ProposalError};
use crate::ports::StoreError;

/// Largest request body: ten descriptions with room for JSON escaping.
const MAX_BODY: usize = 256 * 1024;

/// The routes, for the operator and for agents.
pub fn routes() -> Router<Arc<PublicState>> {
    Router::new()
        .route("/api/v1/proposals", get(mine).post(propose))
        .route("/api/v1/proposals/{id}/withdraw", post(withdraw))
        .route("/api/v1/roles", get(roles))
        .route("/api/v1/admin/proposals", get(overview))
        .route("/api/v1/admin/proposals/{id}/approve", post(approve))
        .route("/api/v1/admin/proposals/{id}/reject", post(reject))
        .route("/api/v1/admin/agents/{id}/role", put(set_role))
        .layer(DefaultBodyLimit::max(MAX_BODY))
}

pub(super) fn failed(e: &ProposalsError) -> Response {
    let status = match e {
        ProposalsError::Rule(ProposalError::Invalid(_)) => StatusCode::BAD_REQUEST,
        ProposalsError::Rule(ProposalError::TooMany(_)) => StatusCode::TOO_MANY_REQUESTS,
        ProposalsError::Rule(ProposalError::NotFound(_) | ProposalError::GoneNorm(_))
        | ProposalsError::Store(StoreError::NotFound(_)) => StatusCode::NOT_FOUND,
        ProposalsError::Rule(ProposalError::Conflict(_))
        | ProposalsError::Store(StoreError::Conflict(_)) => StatusCode::CONFLICT,
        ProposalsError::Store(_) => {
            tracing::error!("proposal operation failed: {e}");
            return error(StatusCode::INTERNAL_SERVER_ERROR, "internal error");
        }
    };
    error(status, e)
}

pub(super) type Body<T> = Result<Json<T>, JsonRejection>;

pub(super) fn body<T>(body: Body<T>) -> Result<T, Box<Response>> {
    body.map(|Json(b)| b)
        .map_err(|e| Box::new(error(e.status(), e.body_text())))
}

/// `POST /api/v1/proposals` body.
#[derive(Deserialize)]
pub struct Propose {
    reason: String,
    changes: Vec<Proposed>,
}

/// A change an agent asks for.
#[derive(Deserialize)]
struct Proposed {
    #[serde(flatten)]
    change: Change,
    /// For norms: the version of the group's it read.
    #[serde(default)]
    norms_version: Option<u64>,
}

async fn propose(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    input: Body<Propose>,
) -> Response {
    let Some(agent) = caller(&state, &headers) else {
        return unauthorized();
    };
    let input = match body(input) {
        Ok(i) => i,
        Err(r) => return *r,
    };
    let (changes, read): (Vec<_>, Vec<_>) = input
        .changes
        .into_iter()
        .map(|c| (c.change, c.norms_version))
        .unzip();
    match state
        .proposals
        .propose(&agent, &input.reason, &changes, &read)
    {
        Ok((p, replaced)) => (
            StatusCode::CREATED,
            Json(json!({
                "id": p.id, "state": p.state, "expires_at": p.expires_at, "replaced": replaced,
            })),
        )
            .into_response(),
        Err(e) => failed(&e),
    }
}

async fn mine(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    let Some(agent) = caller(&state, &headers) else {
        return unauthorized();
    };
    match state.proposals.mine(&agent) {
        Ok(v) => Json(v).into_response(),
        Err(e) => failed(&e),
    }
}

async fn withdraw(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(agent) = caller(&state, &headers) else {
        return unauthorized();
    };
    match state.proposals.withdraw(&agent, &id) {
        Ok(()) => Json(json!({ "id": id, "state": "withdrawn" })).into_response(),
        Err(e) => failed(&e),
    }
}

async fn roles(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    let Some(agent) = caller(&state, &headers) else {
        return unauthorized();
    };
    match state.proposals.roles_of(agent.namespace()) {
        Ok(v) => Json(v).into_response(),
        Err(e) => failed(&e),
    }
}

async fn overview(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    match state.proposals.overview() {
        Ok(v) => Json(v).into_response(),
        Err(e) => failed(&e),
    }
}

/// `POST /api/v1/admin/proposals/{id}/approve` body.
#[derive(Deserialize)]
pub struct Approve {
    /// The proposal's `version` as the operator saw it.
    version: String,
    /// The operator's version of the changes.
    #[serde(default)]
    changes: Option<Vec<Change>>,
}

async fn approve(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    input: Body<Approve>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(by) => by,
        Err(e) => return admin_error(&e),
    };
    let input = match body(input) {
        Ok(i) => i,
        Err(r) => return *r,
    };
    let applied =
        match state
            .proposals
            .approve(&by.username, &id, &input.version, input.changes.as_deref())
        {
            Ok(a) => a,
            Err(e) => return failed(&e),
        };
    super::api_groups::publish(&state).await;
    // A deleted group may have been one.
    state.favorites.changed();
    state.norms.changed();
    state.proposals.tell_approved(&by.username, &applied).await;
    StatusCode::NO_CONTENT.into_response()
}

/// `POST /api/v1/admin/proposals/{id}/reject` body.
#[derive(Deserialize)]
pub struct Reject {
    #[serde(default)]
    reason: String,
}

async fn reject(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    input: Body<Reject>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(by) => by,
        Err(e) => return admin_error(&e),
    };
    let input = match body(input) {
        Ok(i) => i,
        Err(r) => return *r,
    };
    match state
        .proposals
        .reject(&by.username, &id, &input.reason)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => failed(&e),
    }
}

/// `PUT /api/v1/admin/agents/{id}/role` body.
#[derive(Deserialize)]
pub struct SetRole {
    /// Empty for no role.
    role: String,
    /// Also tell the agent, if it is connected: it starts a turn.
    #[serde(default)]
    notify: bool,
}

async fn set_role(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    input: Body<SetRole>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(by) => by,
        Err(e) => return admin_error(&e),
    };
    let input = match body(input) {
        Ok(i) => i,
        Err(r) => return *r,
    };
    match state
        .proposals
        .set_role(&by.username, &id, &input.role, input.notify)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => failed(&e),
    }
}
