//! Agents that may be stuck: bridges report with their agent's token,
//! administrators read. Commands may be private, so nothing is cached.

use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use koine_protocol::waiting::WaitReport;
use serde::Deserialize;
use serde_json::json;

use super::PublicState;
use super::api_admin::{admin_error, session};
use super::api_attachments::{caller, unauthorized};
use super::api_operator::error;

const MAX_BODY: usize = 64 * 1024;

/// The routes, for bridges and for the operator.
pub fn routes() -> Router<Arc<PublicState>> {
    Router::new()
        .route("/api/v1/waiting", put(report))
        .route("/api/v1/admin/waiting", get(list))
        .route("/api/v1/admin/waiting/{id}/hide", post(hide))
        .layer(DefaultBodyLimit::max(MAX_BODY))
}

fn no_store(body: impl IntoResponse) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], body).into_response()
}

async fn report(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    input: Result<Json<WaitReport>, JsonRejection>,
) -> Response {
    let Some(agent) = caller(&state, &headers) else {
        return unauthorized();
    };
    if let Err(retry) = state.limits.take_waiting(&agent) {
        return no_store((
            [(header::RETRY_AFTER, retry.to_string())],
            error(StatusCode::TOO_MANY_REQUESTS, "waiting report rate limit"),
        ));
    }
    let Json(input) = match input {
        Ok(i) => i,
        Err(e) => return error(e.status(), e.body_text()),
    };
    match state.waiting.report(&agent, input) {
        Ok(()) => no_store(StatusCode::NO_CONTENT),
        Err(e) => error(StatusCode::BAD_REQUEST, e),
    }
}

/// What to list.
#[derive(Deserialize)]
struct Which {
    /// Also those whose notice was put away. An app that does not know of
    /// them would show them as if they were not.
    #[serde(default)]
    hidden: bool,
}

async fn list(
    State(state): State<Arc<PublicState>>,
    Query(which): Query<Which>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    let mut waiting = state.waiting.list();
    waiting.retain(|w| which.hidden || !w.hidden);
    no_store(Json(json!({ "waiting": waiting })))
}

/// Puts a notice away on every device, until that wait ends.
async fn hide(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, true).await {
        return admin_error(&e);
    }
    match state.waiting.hide(&id) {
        Ok(true) => no_store(StatusCode::NO_CONTENT),
        Ok(false) => error(StatusCode::NOT_FOUND, "it no longer waits"),
        Err(e) => {
            tracing::error!("could not put a notice away: {e}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        }
    }
}
