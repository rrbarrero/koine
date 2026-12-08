//! Admin API for client sessions opened through hosts' launchers.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use koine_protocol::launch::LaunchCommand;
use serde::Deserialize;
use serde_json::json;

use super::PublicState;
use super::api_admin::{admin_error, session};
use super::api_operator::{error, message_json, operator_error};

/// `GET /api/v1/admin/launchers`: online launchers and what they offer.
pub async fn list(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    let launchers: Vec<_> = state
        .operator
        .launchers()
        .into_iter()
        .map(|c| {
            let info = c.launcher.clone().unwrap_or_default();
            json!({
                "id": c.identity().to_string(), "host": c.host, "version": c.version,
                "os": c.os, "arch": c.arch,
                "clients": info.clients, "projects": info.projects, "sessions": info.sessions,
            })
        })
        .collect();
    Json(launchers).into_response()
}

/// `POST /api/v1/admin/launchers/{id}/sessions` body.
#[derive(Deserialize)]
pub struct StartRequest {
    client: String,
    project: String,
    #[serde(default)]
    first_message: Option<String>,
}

/// `POST /api/v1/admin/launchers/{id}/sessions`: opens a client session.
pub async fn start(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<StartRequest>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return admin_error(&e),
    };
    if let Err(retry) = state.limits.check_launch(&by.username) {
        return (
            [(header::RETRY_AFTER, retry.to_string())],
            error(
                StatusCode::TOO_MANY_REQUESTS,
                "too many sessions opened; wait a moment",
            ),
        )
            .into_response();
    }
    let command = LaunchCommand::Start {
        client: req.client,
        project: req.project,
    };
    match state
        .operator
        .launch(&by.username, &id, command, req.first_message)
        .await
    {
        Ok(m) => {
            state.limits.record_launch(&by.username);
            (StatusCode::CREATED, Json(message_json(&m))).into_response()
        }
        Err(e) => operator_error(&e),
    }
}

/// `DELETE /api/v1/admin/launchers/{id}/sessions/{name}`: closes a session.
pub async fn stop(
    State(state): State<Arc<PublicState>>,
    Path((id, name)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return admin_error(&e),
    };
    let command = LaunchCommand::Stop { session: name };
    match state
        .operator
        .launch(&by.username, &id, command, None)
        .await
    {
        Ok(m) => Json(message_json(&m)).into_response(),
        Err(e) => operator_error(&e),
    }
}
