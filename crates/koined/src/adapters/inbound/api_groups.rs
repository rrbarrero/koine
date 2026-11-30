//! Admin API for working groups: list, create, describe, delete, add and
//! remove members, and write to every connected member. Same session and
//! CSRF rules as the rest of the Admin API.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Multipart, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;

use super::PublicState;
use super::api_admin::{admin_error, session};
use super::api_operator::{message_json, operator_error, read_form};
use crate::app::admin::AdminSession;
use crate::app::groups::GroupError;
use crate::ports::StoreError;

fn error(status: StatusCode, msg: impl std::fmt::Display) -> Response {
    (status, Json(json!({ "error": msg.to_string() }))).into_response()
}

fn group_error(e: &GroupError) -> Response {
    match e {
        GroupError::Invalid(_) => error(StatusCode::BAD_REQUEST, e),
        GroupError::Store(StoreError::NotFound(_)) => error(StatusCode::NOT_FOUND, e),
        GroupError::Store(StoreError::Conflict(m)) => {
            error(StatusCode::CONFLICT, format!("{m} already exists"))
        }
        GroupError::Store(_) => {
            tracing::error!("group operation failed: {e}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        }
    }
}

/// Runs a change as the session's administrator, then publishes the
/// groups to the bridges (a failed publish is retried by the sweeper).
async fn change(
    state: &PublicState,
    headers: &HeaderMap,
    ok: StatusCode,
    f: impl FnOnce(&AdminSession) -> Result<(), GroupError>,
) -> Response {
    let by = match session(state, headers, true).await {
        Ok(s) => s,
        Err(e) => return admin_error(&e),
    };
    if let Err(e) = f(&by) {
        return group_error(&e);
    }
    publish(state).await;
    ok.into_response()
}

/// Publishes the groups now; the periodic sync retries a failure.
pub(super) async fn publish(state: &PublicState) {
    if let Err(e) = state.groups.sync().await {
        tracing::warn!("could not publish the working groups: {e:#}");
    }
}

/// `GET /api/v1/admin/groups`: every group with its members.
pub async fn list(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    match state.groups.list() {
        Ok(list) => Json(
            list.iter()
                .map(|(ns, g)| {
                    json!({
                        "id": format!("{ns}:{}", g.name), "namespace": ns, "name": g.name,
                        "description": g.description, "members": g.members,
                    })
                })
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => group_error(&e),
    }
}

/// `POST /api/v1/admin/groups` body.
#[derive(Debug, Deserialize)]
pub struct CreateRequest {
    namespace: String,
    name: String,
    #[serde(default)]
    description: String,
}

/// `POST /api/v1/admin/groups`.
pub async fn create(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    Json(req): Json<CreateRequest>,
) -> Response {
    change(&state, &headers, StatusCode::CREATED, |by| {
        state
            .groups
            .create(&by.username, &req.namespace, &req.name, &req.description)
            .map(|_| ())
    })
    .await
}

/// `PUT /api/v1/admin/groups/{id}` body.
#[derive(Debug, Deserialize)]
pub struct UpdateRequest {
    description: String,
}

/// `PUT /api/v1/admin/groups/{id}`: replaces the description.
pub async fn update(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<UpdateRequest>,
) -> Response {
    change(&state, &headers, StatusCode::NO_CONTENT, |by| {
        state.groups.update(&by.username, &id, &req.description)
    })
    .await
}

/// `DELETE /api/v1/admin/groups/{id}`.
pub async fn delete(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    change(&state, &headers, StatusCode::NO_CONTENT, |by| {
        state.groups.delete(&by.username, &id)
    })
    .await
}

/// `PUT /api/v1/admin/groups/{id}/members/{agent_id}`.
pub async fn add_member(
    State(state): State<Arc<PublicState>>,
    Path((id, agent)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    change(&state, &headers, StatusCode::NO_CONTENT, |by| {
        state.groups.add_member(&by.username, &id, &agent)
    })
    .await
}

/// `DELETE /api/v1/admin/groups/{id}/members/{agent_id}`.
pub async fn remove_member(
    State(state): State<Arc<PublicState>>,
    Path((id, agent)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    change(&state, &headers, StatusCode::NO_CONTENT, |by| {
        state.groups.remove_member(&by.username, &id, &agent)
    })
    .await
}

/// `POST /api/v1/admin/groups/{id}/messages`: writes to every connected
/// member (multipart `text` and `file` fields, like a conversation). The
/// answer lists the copies sent and the members left out.
pub async fn send(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    form: Multipart,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return admin_error(&e),
    };
    let (ns, group) = match state.groups.get(&id) {
        Ok(g) => g,
        Err(e) => return group_error(&e),
    };
    let form = match read_form(form, state.operator.max_file_bytes()).await {
        Ok(read) => read,
        Err((status, message)) => return error(status, message),
    };
    match state
        .operator
        .send_group(&by.username, &ns, &group, form.text, form.files)
        .await
    {
        Ok(s) => (
            StatusCode::CREATED,
            Json(json!({
                "message_id": s.message_id,
                "sent": s.sent.iter().map(message_json).collect::<Vec<_>>(),
                "offline": s.offline,
            })),
        )
            .into_response(),
        Err(e) => operator_error(&e),
    }
}
