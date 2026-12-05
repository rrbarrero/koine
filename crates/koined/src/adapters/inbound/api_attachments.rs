//! `PUT /api/v1/attachments` and `GET /api/v1/attachments/{*key}`, both
//! authenticated with the agent's bearer token.

use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::TryStreamExt;
use koine_protocol::AgentIdentity;
use serde_json::json;

use super::PublicState;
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
