//! Admin API for the operator's starred messages, and for a message among
//! those around it. Same session and CSRF rules as the rest of the Admin
//! API.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::Event;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use super::PublicState;
use super::api_admin::{admin_error, session};
use super::api_operator::{error, message_json};
use crate::app::starred::Starred;
use crate::domain::favorite::Favorite;
use crate::domain::operator::ChatEntry;
use crate::domain::starred::{LISTED_CHARS, MAX_STARRED, MessageRef, StarChange, cut};
use crate::ports::StoreError;

/// A kept message: as it is sent live, with its star, whether something is
/// missing before it and whether each file is still there. `peers` only in
/// a group's conversation.
fn entry_json(state: &PublicState, e: &ChatEntry, group: bool) -> Value {
    let mut m = message_json(&e.message);
    m["starred_at"] = json!(e.starred_at);
    m["gap_before"] = json!(e.gap_before);
    // As it stands now: answered or put away, it no longer waits.
    m["question"] = json!(e.question);
    if group {
        m["peers"] = json!(e.peers);
    }
    for (file, a) in m["attachments"]
        .as_array_mut()
        .into_iter()
        .flatten()
        .zip(&e.message.envelope.attachments)
    {
        // When it cannot be known, the download says it.
        let available = state.operator.attachments_enabled()
            && state.starred.file_available(&a.key).unwrap_or(true);
        file["available"] = json!(available);
    }
    m
}

pub(super) fn entries_json(state: &PublicState, list: &[ChatEntry], group: bool) -> Vec<Value> {
    list.iter().map(|e| entry_json(state, e, group)).collect()
}

/// The `starred` event of the live feed; `None`: some were missed.
pub(super) fn event(change: Option<&StarChange>) -> Event {
    let data = match change {
        Some(c) => json!({
            "peer": c.message.peer.to_string(), "direction": c.message.direction.as_str(),
            "id": c.message.id, "group": c.group, "starred_at": c.starred_at,
        }),
        None => json!({ "reload": true }),
    };
    Event::default()
        .event("starred")
        .json_data(data)
        .expect("stars serialize")
}

fn store_error(e: &StoreError) -> Response {
    match e {
        StoreError::NotFound(_) => error(StatusCode::NOT_FOUND, "the message is not kept"),
        StoreError::Conflict(_) => error(
            StatusCode::CONFLICT,
            format!("at most {MAX_STARRED} starred messages; remove a star first"),
        ),
        StoreError::Invite(_) | StoreError::Backend(_) => {
            tracing::error!("starred message operation failed: {e}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        }
    }
}

/// Query of `GET /api/v1/admin/starred`: a chat, like a favorite.
#[derive(Deserialize)]
pub struct Chat {
    kind: Option<String>,
    id: Option<String>,
}

/// `GET /api/v1/admin/starred[?kind=agent|group&id=<ns>:<name>]`: the
/// starred messages, all or of one chat, the latest message first. Their
/// text comes cut (`truncated`).
pub async fn list(
    State(state): State<Arc<PublicState>>,
    Query(chat): Query<Chat>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    let chat = match (chat.kind, chat.id) {
        (None, None) => None,
        (Some(kind), Some(id)) => match Favorite::parse(&kind, &id) {
            Ok(chat) => Some(chat),
            Err(e) => return error(StatusCode::BAD_REQUEST, e),
        },
        _ => return error(StatusCode::BAD_REQUEST, "give both `kind` and `id`"),
    };
    let list = match state.starred.list(chat.as_ref()) {
        Ok(list) => list,
        Err(e) => return store_error(&e),
    };
    let messages: Vec<_> = list
        .iter()
        .map(|e| {
            let mut m = entry_json(&state, e, e.message.group.is_some());
            let (text, truncated) = cut(&e.message.envelope.text, LISTED_CHARS);
            m["text"] = json!(text);
            m["truncated"] = json!(truncated);
            m
        })
        .collect();
    Json(json!({ "limit": MAX_STARRED, "messages": messages })).into_response()
}

/// `PUT /api/v1/admin/messages/{peer}/{direction}/{id}/star`.
pub async fn add(
    State(state): State<Arc<PublicState>>,
    Path(message): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    change(&state, &headers, &message, Starred::add).await
}

/// `DELETE /api/v1/admin/messages/{peer}/{direction}/{id}/star`.
pub async fn remove(
    State(state): State<Arc<PublicState>>,
    Path(message): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    change(&state, &headers, &message, Starred::remove).await
}

async fn change(
    state: &PublicState,
    headers: &HeaderMap,
    (peer, direction, id): &(String, String, String),
    f: impl FnOnce(&Starred, &MessageRef) -> Result<(), StoreError>,
) -> Response {
    if let Err(e) = session(state, headers, true).await {
        return admin_error(&e);
    }
    let message = match MessageRef::parse(peer, direction, id) {
        Ok(message) => message,
        Err(e) => return error(StatusCode::BAD_REQUEST, e),
    };
    match f(&state.starred, &message) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => store_error(&e),
    }
}

/// `GET /api/v1/admin/messages/{peer}/{direction}/{id}/context`: the message
/// with those around it, oldest first, also when its agent or group is gone.
/// It marks nothing as read.
pub async fn context(
    State(state): State<Arc<PublicState>>,
    Path((peer, direction, id)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    let message = match MessageRef::parse(&peer, &direction, &id) {
        Ok(message) => message,
        Err(e) => return error(StatusCode::BAD_REQUEST, e),
    };
    match state.starred.context(&message) {
        Ok(c) => {
            let group = c.entries.first().is_some_and(|e| e.message.group.is_some());
            Json(json!({
                "attachments": state.operator.attachments_enabled(),
                "messages": entries_json(&state, &c.entries, group),
                "more_before": c.more_before, "more_after": c.more_after,
            }))
            .into_response()
        }
        Err(e) => store_error(&e),
    }
}
