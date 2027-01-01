//! `PUT /api/v1/attachments` and `GET /api/v1/attachments/{*key}`, both
//! authenticated with the agent's bearer token, and the administrator's list
//! of every file, to delete them before they expire.

use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::TryStreamExt;
use koine_protocol::AgentIdentity;
use serde::Deserialize;
use serde_json::json;

use super::PublicState;
use super::api_admin::{admin_error, session};
use crate::app::attachments::{DownloadError, UploadError, UploadRequest};

fn error(status: StatusCode, msg: impl std::fmt::Display) -> Response {
    (status, Json(json!({ "error": msg.to_string() }))).into_response()
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
}

pub(super) fn caller(state: &PublicState, headers: &HeaderMap) -> Option<AgentIdentity> {
    header(headers, "authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .and_then(|token| state.access.authenticate_bearer(token.trim()))
}

pub(super) fn unauthorized() -> Response {
    error(StatusCode::UNAUTHORIZED, "invalid or revoked token")
}

/// Reads the upload headers; `Err` names the bad or missing one.
fn upload_request(headers: &HeaderMap) -> Result<UploadRequest, String> {
    let required = |name: &str| {
        header(headers, name)
            .map(str::to_owned)
            .ok_or_else(|| format!("missing {name}"))
    };
    Ok(UploadRequest {
        message_id: required("x-koine-message-id")?,
        // Percent-encoded UTF-8: headers only carry ASCII.
        filename: koine_protocol::FileName::from_header_value(&required("x-koine-filename")?)
            .map_err(|e| format!("invalid x-koine-filename: {e}"))?
            .as_str()
            .to_owned(),
        sha256: required("x-koine-sha256")?,
        declared_size: required("x-koine-declared-size")?
            .parse()
            .map_err(|_| "invalid x-koine-declared-size".to_owned())?,
        recipient: header(headers, "x-koine-recipient").map(str::to_owned),
        group: header(headers, "x-koine-group").map(str::to_owned),
    })
}

/// `PUT /api/v1/attachments`.
pub async fn upload(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let Some(who) = caller(&state, &headers) else {
        return unauthorized();
    };
    let Some(attachments) = &state.attachments else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "attachments are disabled");
    };
    let req = match upload_request(&headers) {
        Ok(r) => r,
        Err(m) => return error(StatusCode::BAD_REQUEST, m),
    };
    let stream = Box::pin(body.into_data_stream().map_err(std::io::Error::other));
    match attachments.upload(&who, req, stream).await {
        Ok(att) => (StatusCode::CREATED, Json(att)).into_response(),
        Err(e @ UploadError::Invalid(_)) => error(StatusCode::BAD_REQUEST, e),
        Err(e @ UploadError::TooLarge) => error(StatusCode::PAYLOAD_TOO_LARGE, e),
        Err(e @ UploadError::Mismatch) => error(StatusCode::UNPROCESSABLE_ENTITY, e),
        Err(e @ UploadError::Exists) => error(StatusCode::CONFLICT, e),
        Err(e @ UploadError::Backend(_)) => {
            tracing::error!("attachment upload failed: {e}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        }
    }
}

/// `GET /api/v1/attachments/{*key}`.
pub async fn download(
    State(state): State<Arc<PublicState>>,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(who) = caller(&state, &headers) else {
        return unauthorized();
    };
    let Some(attachments) = &state.attachments else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "attachments are disabled");
    };
    match attachments.download(&who, &key).await {
        Ok((stored, body)) => (
            [
                ("content-type", "application/octet-stream".to_owned()),
                ("content-length", stored.size.to_string()),
                ("x-koine-sha256", stored.sha256.to_string()),
            ],
            Body::from_stream(body),
        )
            .into_response(),
        Err(e @ DownloadError::NotFound) => error(StatusCode::NOT_FOUND, e),
        Err(e @ DownloadError::Forbidden) => error(StatusCode::FORBIDDEN, e),
        Err(e @ DownloadError::Backend(_)) => {
            tracing::error!("attachment download failed: {e}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        }
    }
}

/// `GET /api/v1/admin/attachments`: every file the bus keeps, whoever sent
/// it and to whom, the latest first. Their names and sizes, not their
/// content: `in_task`, the work of a task that is not over.
pub async fn list(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    let Some(attachments) = &state.attachments else {
        return Json(json!({ "files": [] })).into_response();
    };
    let in_tasks = state.tasks.bundles_in_use().map_err(|e| e.to_string());
    match (attachments.list().map_err(|e| e.to_string()), in_tasks) {
        (Ok(files), Ok(in_tasks)) => {
            let files: Vec<_> = files
                .iter()
                .map(|a| {
                    let key = a.key.to_string();
                    json!({
                        "in_task": in_tasks.contains(&key),
                        "key": key,
                        "name": a.name(),
                        "namespace": a.key.namespace(),
                        "from": a.key.owner(),
                        "to": a.recipient,
                        "group": a.group,
                        "message_id": a.key.message_id(),
                        "size": a.size,
                        "sent_at": a.created_at,
                        "expires_at": a.expires_at,
                    })
                })
                .collect();
            Json(json!({ "files": files })).into_response()
        }
        (Err(e), _) | (_, Err(e)) => {
            tracing::error!("cannot list the attachments: {e}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        }
    }
}

/// Body of `POST /api/v1/admin/attachments/delete`.
#[derive(Deserialize)]
pub struct DeleteFiles {
    keys: Vec<String>,
}

/// `POST /api/v1/admin/attachments/delete`: deletes those files now.
/// `deleted`: how many; `failed`: the keys still there.
pub async fn delete(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    Json(body): Json<DeleteFiles>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return admin_error(&e),
    };
    let Some(attachments) = &state.attachments else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "attachments are disabled");
    };
    let mut deleted = 0;
    let mut failed = Vec::new();
    for key in body.keys {
        match attachments.delete(&key, &by.username).await {
            Ok(true) => deleted += 1,
            Ok(false) => {}
            Err(e) => {
                tracing::error!("cannot delete an attachment: {e}");
                failed.push(key);
            }
        }
    }
    Json(json!({ "deleted": deleted, "failed": failed })).into_response()
}
