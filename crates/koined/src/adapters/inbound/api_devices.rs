//! Admin API for the administrators' devices: adding one, signing in with
//! its secret, where it gets notifications, and revoking it. Same session
//! and CSRF rules as the rest of the Admin API.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Json;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;

use super::PublicState;
use super::api_admin::{admin_error, session, signed_in};
use super::api_enroll::too_many;
use super::rate_limit::Endpoint;

/// `POST /api/v1/auth/device` body.
#[derive(Deserialize)]
pub struct DeviceLogin {
    device_id: String,
    secret: String,
}

/// `POST /api/v1/auth/device`: opens a session with a device's secret. The
/// answer is the same as `POST /api/v1/auth/totp`'s.
pub async fn login(
    State(state): State<Arc<PublicState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<DeviceLogin>,
) -> Response {
    if let Err(retry) = state.limits.take(Endpoint::Device, peer, &headers) {
        return too_many(retry);
    }
    let from = state.limits.client_ip(peer, &headers).to_string();
    match state
        .admin
        .device_login(&req.device_id, &req.secret, &from)
        .await
    {
        Ok(signed) => signed_in(&signed),
        Err(e) => admin_error(&e),
    }
}

/// `POST /api/v1/admin/devices` body.
#[derive(Deserialize)]
pub struct AddDevice {
    name: String,
}

/// `POST /api/v1/admin/devices`: adds a device; the secret is in this
/// response only. `403` from a session a device opened.
pub async fn add(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    Json(req): Json<AddDevice>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return admin_error(&e),
    };
    match state.admin.add_device(&by, &req.name) {
        Ok((device, secret)) => (
            StatusCode::CREATED,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({
                "id": device.id, "name": device.name, "secret": secret.reveal(),
                "push_available": state.push,
            })),
        )
            .into_response(),
        Err(e) => admin_error(&e),
    }
}

/// `GET /api/v1/admin/devices`: every device, never its secret or push
/// token. `current` marks the one this session belongs to.
pub async fn list(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    let by = match session(&state, &headers, false).await {
        Ok(s) => s,
        Err(e) => return admin_error(&e),
    };
    match state.admin.list_devices() {
        Ok(devices) => Json(json!({
            "push_available": state.push,
            "devices": devices.iter().map(|d| json!({
                "id": d.id, "name": d.name, "username": d.username,
                "created_at": d.created_at, "last_used_at": d.last_used_at,
                "push": d.push_token.is_some(),
                "current": by.device.as_deref() == Some(d.id.as_str()),
            })).collect::<Vec<_>>(),
        }))
        .into_response(),
        Err(e) => admin_error(&e),
    }
}

/// `DELETE /api/v1/admin/devices/{id}`: revokes it and ends its sessions.
pub async fn revoke(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return admin_error(&e),
    };
    match state.admin.revoke_device(&by, &id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => admin_error(&e),
    }
}

/// `PUT /api/v1/admin/devices/{id}/push` body.
#[derive(Deserialize)]
pub struct PushToken {
    fcm_token: String,
}

/// `PUT /api/v1/admin/devices/{id}/push`: where the device gets its
/// notifications. Kept even while koined sends none.
pub async fn set_push(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<PushToken>,
) -> Response {
    change_push(&state, &id, &headers, Some(&req.fcm_token)).await
}

/// `DELETE /api/v1/admin/devices/{id}/push`: no more notifications.
pub async fn clear_push(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    change_push(&state, &id, &headers, None).await
}

async fn change_push(
    state: &PublicState,
    id: &str,
    headers: &HeaderMap,
    token: Option<&str>,
) -> Response {
    let by = match session(state, headers, true).await {
        Ok(s) => s,
        Err(e) => return admin_error(&e),
    };
    match state.admin.set_push_token(&by, id, token) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => admin_error(&e),
    }
}
