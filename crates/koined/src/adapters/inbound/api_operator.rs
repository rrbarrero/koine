//! Admin API for writing to agents from the panel: the conversation with
//! one agent, sending a message (multipart, with files), and downloading
//! the files of those messages. Same session and CSRF rules as the rest of
//! the Admin API.

use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::extract::{Multipart, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::PublicState;
use super::api_admin::{admin_error, session};
use super::api_starred::entries_json;
use crate::app::attachments::{DownloadError, UploadError};
use crate::app::operator::{MAX_FILES, MAX_RECIPIENTS, OperatorError, OutgoingFile};
use crate::domain::operator::{LastMessage, OperatorMessage};
use crate::domain::starred::MessageRef;
use crate::ports::StoreError;

pub(super) fn error(status: StatusCode, msg: impl std::fmt::Display) -> Response {
    (status, Json(json!({ "error": msg.to_string() }))).into_response()
}

pub(super) fn operator_error(e: &OperatorError) -> Response {
    match e {
        OperatorError::Invalid(_) | OperatorError::Upload(UploadError::Invalid(_)) => {
            error(StatusCode::BAD_REQUEST, e)
        }
        OperatorError::Offline(_) | OperatorError::Upload(UploadError::Exists) => {
            error(StatusCode::CONFLICT, e)
        }
        OperatorError::Upload(UploadError::TooLarge) => error(StatusCode::PAYLOAD_TOO_LARGE, e),
        OperatorError::Forbidden(_) => error(StatusCode::FORBIDDEN, e),
        OperatorError::Broker(_) => {
            tracing::warn!("operator message failed: {e}");
            error(StatusCode::BAD_GATEWAY, e)
        }
        OperatorError::Store(StoreError::NotFound(_)) => error(StatusCode::NOT_FOUND, e),
        OperatorError::Upload(_) | OperatorError::Store(_) => {
            tracing::error!("operator message failed: {e}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        }
    }
}

/// A message as the panel reads it.
pub(super) fn message_json(m: &OperatorMessage) -> Value {
    let env = &m.envelope;
    json!({
        "id": env.id, "peer": m.peer.to_string(), "direction": m.direction.as_str(),
        "from": env.from, "to": env.to, "text": env.text, "attachments": env.attachments,
        "in_reply_to": env.in_reply_to, "at": m.at, "by": m.by, "verified": m.verified,
        "group": m.group, "fyi": env.fyi, "for_user": env.for_user, "question": m.asks(),
    })
}

/// `GET /api/v1/admin/conversations/{id}`: the latest messages with the
/// agent `<ns>:<agent_id>`, oldest first.
pub async fn conversation(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    match state.operator.conversation(&id) {
        Ok(list) => Json(json!({
            "attachments": state.operator.attachments_enabled(),
            "messages": entries_json(&state, &list, false),
        }))
        .into_response(),
        Err(e) => operator_error(&e),
    }
}

/// The first question that waits in a chat.
fn asked_json(m: Option<&LastMessage>) -> Value {
    m.map_or(
        Value::Null,
        |m| json!({ "at": m.at, "from": m.from, "text": m.text }),
    )
}

/// `GET /api/v1/admin/conversations`: when each chat last had a message,
/// that message's beginning, and how many the operator has not read, for a
/// list of chats. A message of a group counts for the group, not for its
/// agent. `favorites` lists the favorite chats.
pub async fn activity(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    let favorites = match super::api_favorites::listing(&state.favorites) {
        Ok(list) => list,
        Err(e) => return operator_error(&e.into()),
    };
    match state.operator.activity() {
        Ok((chats, groups)) => Json(json!({
            "favorites": favorites,
            "agents": chats.iter().map(|c| json!({
                "peer": c.peer.to_string(), "unread": c.unread, "questions": c.questions, "asked": asked_json(c.asked.as_ref()), "last_at": c.last.at,
                "last_text": c.last.text, "last_direction": c.last.direction.as_str(),
                "last_from": c.last.from, "last_files": c.last.files,
            })).collect::<Vec<_>>(),
            "groups": groups.iter().map(|g| json!({
                "namespace": g.namespace, "name": g.group, "unread": g.unread, "questions": g.questions, "asked": asked_json(g.asked.as_ref()),
                "last_at": g.last.at, "last_text": g.last.text,
                "last_direction": g.last.direction.as_str(), "last_from": g.last.from,
                "last_files": g.last.files,
            })).collect::<Vec<_>>(),
        }))
        .into_response(),
        Err(e) => operator_error(&e),
    }
}

/// `POST /api/v1/admin/conversations/{id}/read`: the operator has read the
/// chat with the agent `<ns>:<agent_id>` up to its latest message.
pub async fn mark_read(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, true).await {
        return admin_error(&e);
    }
    match state.operator.mark_read(&id) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => operator_error(&e),
    }
}

/// `DELETE /api/v1/admin/messages/{peer}/{direction}/{id}/question`: the
/// question needs no answer from the operator.
pub async fn put_question_away(
    State(state): State<Arc<PublicState>>,
    Path((peer, direction, id)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, true).await {
        return admin_error(&e);
    }
    let message = match MessageRef::parse(&peer, &direction, &id) {
        Ok(message) => message,
        Err(e) => return error(StatusCode::BAD_REQUEST, e),
    };
    match state.operator.put_question_away(&message) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => operator_error(&e),
    }
}

/// A message as the panel posts it.
pub(super) struct MessageForm {
    /// `text` field.
    pub text: String,
    /// `file` fields.
    pub files: Vec<OutgoingFile>,
    /// `to` fields (circulars).
    pub to: Vec<String>,
}

/// Reads the `text`, `to` and `file` fields, keeping each file within
/// `max_bytes` (`None`: attachments are disabled).
pub(super) async fn read_form(
    mut form: Multipart,
    max_bytes: Option<u64>,
) -> Result<MessageForm, (StatusCode, String)> {
    let bad = |message| (StatusCode::BAD_REQUEST, message);
    let mut text = String::new();
    let mut files = Vec::new();
    let mut to = Vec::new();
    while let Some(mut field) = form
        .next_field()
        .await
        .map_err(|e| bad(format!("bad form: {e}")))?
    {
        match field.name() {
            Some("text") => {
                text = field
                    .text()
                    .await
                    .map_err(|e| bad(format!("bad text: {e}")))?;
            }
            Some("to") => {
                if to.len() > MAX_RECIPIENTS {
                    return Err(bad(format!("at most {MAX_RECIPIENTS} agents per circular")));
                }
                to.push(
                    field
                        .text()
                        .await
                        .map_err(|e| bad(format!("bad recipient: {e}")))?,
                );
            }
            Some("file") => {
                let Some(max_bytes) = max_bytes else {
                    return Err(bad("attachments are disabled".into()));
                };
                if files.len() == MAX_FILES {
                    return Err(bad(format!("at most {MAX_FILES} files per message")));
                }
                let name = field.file_name().unwrap_or_default().to_owned();
                let mut data = bytes::BytesMut::new();
                while let Some(chunk) = field
                    .chunk()
                    .await
                    .map_err(|e| bad(format!("bad file: {e}")))?
                {
                    if (data.len() + chunk.len()) as u64 > max_bytes {
                        return Err((
                            StatusCode::PAYLOAD_TOO_LARGE,
                            format!("{name} is larger than {max_bytes} bytes"),
                        ));
                    }
                    data.extend_from_slice(&chunk);
                }
                files.push(OutgoingFile {
                    name,
                    data: data.freeze(),
                });
            }
            _ => {}
        }
    }
    Ok(MessageForm { text, files, to })
}

/// `POST /api/v1/admin/conversations/{id}`: sends a message to the
/// connected agent `<ns>:<agent_id>`. Multipart form: `text` and any
/// number of `file` fields (at most [`MAX_FILES`]).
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
    let form = match read_form(form, state.operator.max_file_bytes()).await {
        Ok(read) => read,
        Err((status, message)) => return error(status, message),
    };
    match state
        .operator
        .send(&by.username, &id, form.text, form.files)
        .await
    {
        Ok(m) => {
            state.operator.answered(std::slice::from_ref(&m));
            (StatusCode::CREATED, Json(message_json(&m))).into_response()
        }
        Err(e) => operator_error(&e),
    }
}

/// `GET /api/v1/admin/operator/files/{*key}`: a file the operator
/// sent or received.
pub async fn download(
    State(state): State<Arc<PublicState>>,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    match state.operator.download(&key).await {
        Ok((stored, body)) => {
            let name = stored.name().to_header_value();
            (
                [
                    ("content-type", "application/octet-stream".to_owned()),
                    ("content-length", stored.size.to_string()),
                    (
                        "content-disposition",
                        format!("attachment; filename*=UTF-8''{name}"),
                    ),
                    ("x-content-type-options", "nosniff".to_owned()),
                ],
                Body::from_stream(body),
            )
                .into_response()
        }
        Err(e @ DownloadError::NotFound) => error(StatusCode::NOT_FOUND, e),
        Err(e @ DownloadError::Forbidden) => error(StatusCode::FORBIDDEN, e),
        Err(e @ DownloadError::Backend(_)) => {
            tracing::error!("operator download failed: {e}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        }
    }
}

/// `POST /api/v1/admin/messages`: a circular. Multipart form: `text`, one
/// `to` field per agent (`<ns>:<agent_id>`, any namespace) and `file`
/// fields. Each connected agent gets its own message; the answer lists the
/// messages sent, the agents that were offline and any that failed.
pub async fn send_many(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    form: Multipart,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return admin_error(&e),
    };
    let form = match read_form(form, state.operator.max_file_bytes()).await {
        Ok(read) => read,
        Err((status, message)) => return error(status, message),
    };
    match state
        .operator
        .send_many(&by.username, &form.to, form.text, form.files)
        .await
    {
        Ok(c) => (
            StatusCode::CREATED,
            Json(json!({
                "sent": c.sent.iter().map(message_json).collect::<Vec<_>>(),
                "offline": c.offline.iter().map(ToString::to_string).collect::<Vec<_>>(),
                "failed": c.failed.iter().map(|(id, why)| json!({ "id": id, "error": why })).collect::<Vec<_>>(),
            })),
        )
            .into_response(),
        Err(e) => operator_error(&e),
    }
}
