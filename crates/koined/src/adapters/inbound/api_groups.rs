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
use super::api_starred::entries_json;
use crate::app::admin::AdminSession;
use crate::app::groups::GroupError;
use crate::app::operator::GroupChange;
use crate::ports::StoreError;
use koine_protocol::{AgentId, Group, GroupMode, Namespace};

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
/// Returns who made it.
async fn change(
    state: &PublicState,
    headers: &HeaderMap,
    f: impl FnOnce(&AdminSession) -> Result<(), GroupError>,
) -> Result<AdminSession, Box<Response>> {
    let by = session(state, headers, true)
        .await
        .map_err(|e| Box::new(admin_error(&e)))?;
    f(&by).map_err(|e| Box::new(group_error(&e)))?;
    publish(state).await;
    Ok(by)
}

/// Tells the agents a change concerns, once it is published. `group` is
/// the group as it is now (or was, when deleted).
async fn tell(
    state: &PublicState,
    by: &AdminSession,
    ns: &Namespace,
    group: &Group,
    what: GroupChange<'_>,
) {
    state
        .operator
        .notify_group(&by.username, ns, group, what)
        .await;
}

/// Publishes the groups and the rosters now; the periodic sync retries a
/// failure.
pub(super) async fn publish(state: &PublicState) {
    if let Err(e) = state.groups.sync().await {
        tracing::warn!("could not publish the working groups: {e:#}");
    }
    if let Err(e) = state.rosters.sync().await {
        tracing::warn!("could not publish the rosters: {e:#}");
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
                        "alias": g.alias, "description": g.description, "members": g.members, "mode": g.mode,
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
    match change(&state, &headers, |by| {
        state
            .groups
            .create(&by.username, &req.namespace, &req.name, &req.description)
            .map(|_| ())
    })
    .await
    {
        Ok(_) => StatusCode::CREATED.into_response(),
        Err(r) => *r,
    }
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
    let before = state.groups.get(&id).ok();
    let by = match change(&state, &headers, |by| {
        state.groups.update(&by.username, &id, &req.description)
    })
    .await
    {
        Ok(by) => by,
        Err(r) => return *r,
    };
    if let Ok((ns, group)) = state.groups.get(&id)
        && before.is_none_or(|(_, b)| b.description != group.description)
    {
        tell(&state, &by, &ns, &group, GroupChange::Described).await;
    }
    StatusCode::NO_CONTENT.into_response()
}

/// `PUT /api/v1/admin/groups/{id}/alias` body.
#[derive(Debug, Deserialize)]
pub struct AliasRequest {
    alias: String,
    /// Also tell the connected members, with one message each.
    #[serde(default)]
    notify: bool,
}

/// `PUT /api/v1/admin/groups/{id}/alias`: sets the name the panel shows
/// for the group (empty: its name again). The group keeps its name.
pub async fn set_alias(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<AliasRequest>,
) -> Response {
    let mut changed = false;
    let by = match change(&state, &headers, |by| {
        changed = state.groups.set_alias(&by.username, &id, &req.alias)?;
        Ok(())
    })
    .await
    {
        Ok(by) => by,
        Err(r) => return *r,
    };
    if changed
        && req.notify
        && let Ok((ns, group)) = state.groups.get(&id)
    {
        tell(&state, &by, &ns, &group, GroupChange::Aliased).await;
    }
    StatusCode::NO_CONTENT.into_response()
}

/// `PUT /api/v1/admin/groups/{id}/mode`: replaces how messages flow in
/// the group (`mentions_only`, `replies_to_group`, `panel_sees_agents`).
pub async fn set_mode(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(mode): Json<GroupMode>,
) -> Response {
    match change(&state, &headers, |by| {
        state.groups.set_mode(&by.username, &id, mode).map(|_| ())
    })
    .await
    {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(r) => *r,
    }
}

/// `DELETE /api/v1/admin/groups/{id}`.
pub async fn delete(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let before = state.groups.get(&id).ok();
    let by = match change(&state, &headers, |by| {
        state.groups.delete(&by.username, &id)
    })
    .await
    {
        Ok(by) => by,
        Err(r) => return *r,
    };
    // It went with the group, if it was one.
    state.favorites.changed();
    if let Some((ns, group)) = before {
        tell(&state, &by, &ns, &group, GroupChange::Deleted).await;
    }
    StatusCode::NO_CONTENT.into_response()
}

/// `PUT /api/v1/admin/groups/{id}/members/{agent_id}`.
pub async fn add_member(
    State(state): State<Arc<PublicState>>,
    Path((id, agent)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let was = state.groups.get(&id).ok();
    let by = match change(&state, &headers, |by| {
        state.groups.add_member(&by.username, &id, &agent)
    })
    .await
    {
        Ok(by) => by,
        Err(r) => return *r,
    };
    if let (Ok(agent), Ok((ns, group))) = (AgentId::parse(&agent), state.groups.get(&id))
        && !was.is_some_and(|(_, g)| g.members.contains(&agent))
    {
        tell(&state, &by, &ns, &group, GroupChange::Added(&agent)).await;
    }
    StatusCode::NO_CONTENT.into_response()
}

/// `DELETE /api/v1/admin/groups/{id}/members/{agent_id}`.
pub async fn remove_member(
    State(state): State<Arc<PublicState>>,
    Path((id, agent)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let was = state.groups.get(&id).ok();
    let by = match change(&state, &headers, |by| {
        state.groups.remove_member(&by.username, &id, &agent)
    })
    .await
    {
        Ok(by) => by,
        Err(r) => return *r,
    };
    if let (Ok(agent), Some((ns, group))) = (AgentId::parse(&agent), was)
        && group.members.contains(&agent)
    {
        tell(&state, &by, &ns, &group, GroupChange::Removed(&agent)).await;
    }
    StatusCode::NO_CONTENT.into_response()
}

/// `GET /api/v1/admin/groups/{id}/conversation`: the latest messages of
/// the group, oldest first. A message sent to the group comes once, with
/// the members it went to in `peers`.
pub async fn conversation(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    let (ns, group) = match state.groups.get(&id) {
        Ok(g) => g,
        Err(e) => return group_error(&e),
    };
    match state.operator.group_conversation(&ns, &group.name) {
        Ok(list) => Json(json!({
            "attachments": state.operator.attachments_enabled(),
            "messages": entries_json(&state, &list, true),
        }))
        .into_response(),
        Err(e) => operator_error(&e),
    }
}

/// `GET /api/v1/admin/groups/{id}/sessions`: the members that are not
/// connected, and whether the session of each can be opened from here.
pub async fn sessions(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    let (ns, group) = match state.groups.get(&id) {
        Ok(g) => g,
        Err(e) => return group_error(&e),
    };
    match state.operator.group_sessions(&ns, &group) {
        Ok(v) => Json(v).into_response(),
        Err(e) => operator_error(&e.into()),
    }
}

/// Body of `POST /api/v1/admin/groups/{id}/sessions`.
#[derive(Deserialize)]
pub struct OpenSessions {
    /// Agent ids, as the group has them.
    agents: Vec<AgentId>,
    #[serde(default)]
    first_message: Option<String>,
}

/// `POST /api/v1/admin/groups/{id}/sessions`: opens the sessions of those
/// members, counted as one opening.
pub async fn open_sessions(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<OpenSessions>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return admin_error(&e),
    };
    let (ns, group) = match state.groups.get(&id) {
        Ok(g) => g,
        Err(e) => return group_error(&e),
    };
    if let Err(retry) = state.limits.check_launch(&by.username) {
        return (
            [(axum::http::header::RETRY_AFTER, retry.to_string())],
            error(
                StatusCode::TOO_MANY_REQUESTS,
                "too many sessions opened; wait a moment",
            ),
        )
            .into_response();
    }
    let first = body.first_message.as_deref();
    let done = state
        .operator
        .open_group_sessions(&by.username, &ns, &group, &body.agents, first)
        .await;
    match done {
        Ok(v) => {
            state.limits.record_launch(&by.username);
            Json(v).into_response()
        }
        Err(e) => operator_error(&e),
    }
}

/// `POST /api/v1/admin/groups/{id}/conversation/read`: the operator has
/// read the group's conversation up to its latest message.
pub async fn mark_read(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, true).await {
        return admin_error(&e);
    }
    let (ns, group) = match state.groups.get(&id) {
        Ok(g) => g,
        Err(e) => return group_error(&e),
    };
    match state.operator.mark_group_read(&ns, &group.name) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => operator_error(&e),
    }
}

/// `POST /api/v1/admin/groups/{id}/messages`: writes to every connected
/// member (multipart `text` and `file` fields, like a conversation), or,
/// with `to` fields (agent ids), only to those members. The answer lists
/// the copies sent and the members left out.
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
    let only = match form
        .to
        .iter()
        .map(AgentId::parse)
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(only) => only,
        Err(e) => return error(StatusCode::BAD_REQUEST, e),
    };
    match state
        .operator
        .send_group(&by.username, &ns, &group, &only, form.text, form.files)
        .await
    {
        Ok(s) => {
            state.operator.answered(&s.sent);
            (
                StatusCode::CREATED,
                Json(json!({
                    "message_id": s.message_id,
                    "sent": s.sent.iter().map(message_json).collect::<Vec<_>>(),
                    "offline": s.offline,
                })),
            )
                .into_response()
        }
        Err(e) => operator_error(&e),
    }
}
