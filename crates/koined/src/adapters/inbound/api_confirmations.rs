//! The record of confirmations: bridges report with their agent's token,
//! administrators read. Commands may be private, so nothing is cached.

use std::sync::Arc;

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use koine_protocol::AgentIdentity;
use koine_protocol::confirmation::ConfirmationReport;
use serde::Deserialize;

use super::PublicState;
use super::api_admin::{admin_error, session};
use super::api_attachments::{caller, unauthorized};
use super::api_operator::error;
use crate::app::confirmations::{ConfirmationError, Filter};
use crate::ports::StoreError;

const MAX_BODY: usize = 16 * 1024;

/// The routes, for bridges and for the operator.
pub fn routes() -> Router<Arc<PublicState>> {
    Router::new()
        .route("/api/v1/confirmations", post(report))
        .route("/api/v1/admin/confirmations", get(list))
        .route("/api/v1/admin/confirmations/summary", get(summary))
        .route("/api/v1/admin/confirmations/unseen", get(unseen))
        .route(
            "/api/v1/admin/confirmations/unseen/{agent}/hide",
            post(hide),
        )
        .layer(DefaultBodyLimit::max(MAX_BODY))
}

fn no_store(body: impl IntoResponse) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], body).into_response()
}

fn failed(e: &StoreError) -> Response {
    tracing::error!("confirmation record failed: {e}");
    error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
}

async fn report(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    input: Result<Json<ConfirmationReport>, JsonRejection>,
) -> Response {
    let Some(agent) = caller(&state, &headers) else {
        return unauthorized();
    };
    if let Err(retry) = state.limits.take_confirmation(&agent) {
        return no_store((
            [(header::RETRY_AFTER, retry.to_string())],
            error(
                StatusCode::TOO_MANY_REQUESTS,
                "confirmation report rate limit",
            ),
        ));
    }
    let Json(input) = match input {
        Ok(i) => i,
        Err(e) => return error(e.status(), e.body_text()),
    };
    match state.confirmations.report(&agent, &input) {
        Ok(()) => no_store(StatusCode::NO_CONTENT),
        Err(e @ ConfirmationError::Invalid(_)) => error(StatusCode::BAD_REQUEST, e),
        Err(ConfirmationError::Store(e)) => failed(&e),
    }
}

/// What to look at.
#[derive(Debug, Deserialize)]
pub struct Asked {
    days: Option<i64>,
    agent: Option<String>,
    client: Option<String>,
    #[serde(default)]
    tool: String,
    #[serde(default)]
    group: String,
}

impl Asked {
    fn filter(&self) -> Filter {
        let some = |s: &Option<String>| s.clone().filter(|s| !s.is_empty());
        Filter {
            days: self.days,
            agent: some(&self.agent),
            client: some(&self.client),
        }
    }
}

type Params = Result<Query<Asked>, QueryRejection>;

async fn summary(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    query: Params,
) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    let Query(q) = match query {
        Ok(q) => q,
        Err(e) => return error(StatusCode::BAD_REQUEST, e.body_text()),
    };
    match state.confirmations.summary(&q.filter()) {
        Ok(v) => no_store(Json(v)),
        Err(e) => failed(&e),
    }
}

async fn list(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    query: Params,
) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    let Query(q) = match query {
        Ok(q) => q,
        Err(e) => return error(StatusCode::BAD_REQUEST, e.body_text()),
    };
    match state.confirmations.of_group(&q.filter(), &q.tool, &q.group) {
        Ok(v) => no_store(Json(v)),
        Err(e) => failed(&e),
    }
}

async fn unseen(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    match state.confirmations.unseen() {
        Ok(v) => no_store(Json(v)),
        Err(e) => failed(&e),
    }
}

async fn hide(
    State(state): State<Arc<PublicState>>,
    Path(agent): Path<AgentIdentity>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, true).await {
        return admin_error(&e);
    }
    state.confirmations.hide(&agent);
    no_store(StatusCode::NO_CONTENT)
}
