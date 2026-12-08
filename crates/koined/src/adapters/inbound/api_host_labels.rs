//! Admin API for host labels: the names the panel shows for hosts. Same
//! session and CSRF rules as the rest of the Admin API.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use super::PublicState;
use super::api_admin::{admin_error, session};
use crate::app::host_labels::{HostLabelError, HostLabels};
use crate::domain::host_label::LabelError;

fn error(e: &HostLabelError) -> Response {
    let status = match e {
        HostLabelError::Label(LabelError::Invalid(_)) => StatusCode::BAD_REQUEST,
        HostLabelError::Label(LabelError::Taken(_)) => StatusCode::CONFLICT,
        HostLabelError::Store(_) => {
            tracing::error!("host label operation failed: {e}");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "internal error" })),
            )
                .into_response();
        }
    };
    (status, Json(json!({ "error": e.to_string() }))).into_response()
}

/// Every label as the panel reads it.
pub(super) fn listing(labels: &HostLabels) -> Result<Value, HostLabelError> {
    Ok(labels
        .list()?
        .iter()
        .map(|l| json!({ "host": l.host, "label": l.label, "updated_at": l.updated_at }))
        .collect())
}

/// `GET /api/v1/admin/host-labels`: `[{host, label, updated_at}]`.
pub async fn list(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    match listing(&state.host_labels) {
        Ok(list) => Json(list).into_response(),
        Err(e) => error(&e),
    }
}

/// `PUT /api/v1/admin/host-labels/{host}` body.
#[derive(Debug, Deserialize)]
pub struct SetRequest {
    label: String,
}

async fn change(state: &PublicState, headers: &HeaderMap, host: &str, label: &str) -> Response {
    let by = match session(state, headers, true).await {
        Ok(s) => s,
        Err(e) => return admin_error(&e),
    };
    match state.host_labels.set(&by.username, host, label) {
        Ok(label) => Json(json!({ "host": host, "label": label })).into_response(),
        Err(e) => error(&e),
    }
}

/// `PUT /api/v1/admin/host-labels/{host}`: sets the label of the host
/// whose detected name is `host`; an empty label removes it. `409` when
/// another host already shows that name.
pub async fn set(
    State(state): State<Arc<PublicState>>,
    Path(host): Path<String>,
    headers: HeaderMap,
    Json(req): Json<SetRequest>,
) -> Response {
    change(&state, &headers, &host, &req.label).await
}

/// `DELETE /api/v1/admin/host-labels/{host}`: the host shows its detected
/// name again. `409` when another host's label already shows that name.
pub async fn clear(
    State(state): State<Arc<PublicState>>,
    Path(host): Path<String>,
    headers: HeaderMap,
) -> Response {
    change(&state, &headers, &host, "").await
}
