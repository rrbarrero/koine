//! Norms over HTTP. Agents read them with their token; only an
//! administrator's session, with CSRF, writes them.

use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;

use super::PublicState;
use super::api_admin::{admin_error, session};
use super::api_attachments::{caller, unauthorized};
use super::api_proposals::{Body, body, failed};
use crate::app::proposals::ProposalsError;
use crate::domain::norm::Origin;

/// Largest request body: every norm of many groups.
const MAX_BODY: usize = 256 * 1024;

/// The routes, for the operator and for agents.
pub fn routes() -> Router<Arc<PublicState>> {
    Router::new()
        .route("/api/v1/norms", get(of_agent))
        .route("/api/v1/admin/norms", get(overview).post(add))
        .route("/api/v1/admin/norms/confirm", post(confirm))
        .route("/api/v1/admin/norms/{id}", put(reword).delete(remove))
        .layer(DefaultBodyLimit::max(MAX_BODY))
}

async fn of_agent(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    let Some(agent) = caller(&state, &headers) else {
        return unauthorized();
    };
    match state.norms.of(agent.namespace()) {
        Ok(v) => Json(v).into_response(),
        Err(e) => failed(&e),
    }
}

async fn overview(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    match state.norms.overview() {
        Ok(v) => Json(v).into_response(),
        Err(e) => failed(&e),
    }
}

/// Has the bridges hear of a change, and answers it.
async fn done(state: &PublicState, result: Result<Response, ProposalsError>) -> Response {
    match result {
        Ok(response) => {
            super::api_groups::publish(state).await;
            response
        }
        Err(e) => failed(&e),
    }
}

/// `POST /api/v1/admin/norms` body.
#[derive(Deserialize)]
pub struct Add {
    /// `<namespace>:<name>`.
    group: String,
    text: String,
    /// Id of the norm of the group whose place it takes.
    #[serde(default)]
    replaces: Option<String>,
    /// The message it comes from.
    #[serde(default)]
    source: Option<String>,
    /// The agent whose words they are.
    #[serde(default)]
    from_agent: Option<String>,
}

async fn add(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    input: Body<Add>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(by) => by,
        Err(e) => return admin_error(&e),
    };
    let input = match body(input) {
        Ok(i) => i,
        Err(r) => return *r,
    };
    let origin = Origin {
        source: input.source,
        agent: input.from_agent,
    };
    let replaces = input.replaces.as_deref();
    let new = state
        .norms
        .add(&by.username, &input.group, &input.text, replaces, &origin)
        .map(|v| (StatusCode::CREATED, Json(v)).into_response());
    done(&state, new).await
}

/// `PUT /api/v1/admin/norms/{id}` body.
#[derive(Deserialize)]
pub struct Reword {
    text: String,
}

async fn reword(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    input: Body<Reword>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(by) => by,
        Err(e) => return admin_error(&e),
    };
    let input = match body(input) {
        Ok(i) => i,
        Err(r) => return *r,
    };
    let result = state
        .norms
        .reword(&by.username, &id, &input.text)
        .map(|()| StatusCode::NO_CONTENT.into_response());
    done(&state, result).await
}

async fn remove(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(by) => by,
        Err(e) => return admin_error(&e),
    };
    let result = state
        .norms
        .remove(&by.username, &id)
        .map(|()| StatusCode::NO_CONTENT.into_response());
    done(&state, result).await
}

/// `POST /api/v1/admin/norms/confirm` body.
#[derive(Deserialize)]
pub struct Confirm {
    norms: Vec<Seen>,
}

/// A norm as the operator read it.
#[derive(Deserialize)]
struct Seen {
    id: String,
    text: String,
}

async fn confirm(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    input: Body<Confirm>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(by) => by,
        Err(e) => return admin_error(&e),
    };
    let input = match body(input) {
        Ok(i) => i,
        Err(r) => return *r,
    };
    let seen: Vec<(String, String)> = input.norms.into_iter().map(|n| (n.id, n.text)).collect();
    // Agents have them already: nothing to publish.
    match state.norms.confirm(&by.username, &seen) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => failed(&e),
    }
}
