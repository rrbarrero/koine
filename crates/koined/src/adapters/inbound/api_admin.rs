//! Admin API: login sessions (cookie + CSRF header) and the operations
//! needed to run the bus: namespaces, invitations, token rotation,
//! disabling agents and machines, forgetting cards, the audit trail and a live feed of
//! agent cards and host labels (SSE).

use std::collections::VecDeque;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::Json;
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use chrono::Duration;
use futures_util::Stream;
use koine_protocol::{AgentId, Namespace};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;

use super::PublicState;
use super::api_enroll::too_many;
use super::rate_limit::Endpoint;
use crate::app::admin::{Admin, AdminError, AdminSession, LoginStep, SignedIn};
use crate::app::favorites::Favorites;
use crate::app::host_labels::HostLabels;
use crate::app::live::{CardChange, LiveCards};
use crate::app::operator::Operator;
use crate::domain::flood::Pair;
use crate::domain::operator::OperatorMessage;
use crate::ports::StoreError;

/// Session cookie name.
pub const SESSION_COOKIE: &str = "koine_session";
/// CSRF header name.
pub const CSRF_HEADER: &str = "x-koine-csrf";

/// The response for an admin error.
pub(super) fn admin_error(e: &AdminError) -> Response {
    error(e)
}

fn error(e: &AdminError) -> Response {
    let (status, msg) = match e {
        AdminError::Unauthorized => (StatusCode::UNAUTHORIZED, e.to_string()),
        AdminError::Csrf | AdminError::Forbidden(_) => (StatusCode::FORBIDDEN, e.to_string()),
        AdminError::RateLimited(retry) => return too_many(*retry),
        AdminError::Busy(_) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                [("retry-after", "1")],
                Json(json!({ "error": e.to_string() })),
            )
                .into_response();
        }
        AdminError::Invalid(_) | AdminError::Store(StoreError::Invite(_)) => {
            (StatusCode::BAD_REQUEST, e.to_string())
        }
        AdminError::Store(StoreError::Conflict(_)) | AdminError::Online => {
            (StatusCode::CONFLICT, e.to_string())
        }
        AdminError::AgentsOnline(online) => {
            return (
                StatusCode::CONFLICT,
                Json(json!({ "error": e.to_string(), "online": online })),
            )
                .into_response();
        }
        AdminError::Broker(_) => {
            tracing::warn!("admin operation failed: {e}");
            (StatusCode::BAD_GATEWAY, "broker unavailable".to_owned())
        }
        AdminError::Store(StoreError::NotFound(_)) => (StatusCode::NOT_FOUND, e.to_string()),
        AdminError::Store(StoreError::Backend(_)) => {
            tracing::error!("admin operation failed: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error".to_owned(),
            )
        }
    };
    (status, Json(json!({ "error": msg }))).into_response()
}

pub(super) fn cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all("cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| {
            let (k, v) = kv.trim().split_once('=')?;
            (k == SESSION_COOKIE).then(|| v.to_owned())
        })
}

/// The caller's session; mutations must carry the CSRF header.
pub(super) async fn session(
    state: &PublicState,
    headers: &HeaderMap,
    mutation: bool,
) -> Result<AdminSession, AdminError> {
    let csrf = headers.get(CSRF_HEADER).and_then(|v| v.to_str().ok());
    state
        .admin
        .authorize(cookie(headers).as_deref(), csrf, mutation)
        .await
}

/// `POST /api/v1/auth/login` body.
#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    username: String,
    password: String,
}

/// `POST /api/v1/auth/login`: checks the password. No session yet: the
/// answer says whether to enter a code (`step: "code"`) or to set up the
/// second factor first (`step: "enroll"`, with the secret, its `otpauth://`
/// URI and a QR code of it).
pub async fn login(
    State(state): State<Arc<PublicState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> Response {
    if let Err(retry) = state.limits.take(Endpoint::Login, peer, &headers) {
        return too_many(retry);
    }
    let from = state.limits.client_ip(peer, &headers).to_string();
    match state.admin.login(&req.username, &req.password, &from).await {
        Ok(LoginStep::Code { ticket }) => {
            no_store(Json(json!({ "step": "code", "ticket": ticket })))
        }
        Ok(LoginStep::Enroll {
            ticket,
            username,
            secret,
        }) => {
            let uri = secret.uri(&state.public_host, &username);
            no_store(Json(json!({
                "step": "enroll", "ticket": ticket, "secret": secret.to_base32(),
                "uri": uri, "qr": qr_data_url(&uri),
            })))
        }
        Err(e) => error(&e),
    }
}

/// `POST /api/v1/auth/totp` body.
#[derive(Debug, Deserialize)]
pub struct CodeRequest {
    ticket: String,
    code: String,
}

/// `POST /api/v1/auth/totp`: completes a sign-in with a code from the
/// authenticator app or a recovery code, and opens the session. Right
/// after setting up the second factor the answer carries the recovery
/// codes, once.
pub async fn second_factor(
    State(state): State<Arc<PublicState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<CodeRequest>,
) -> Response {
    if let Err(retry) = state.limits.take(Endpoint::Login, peer, &headers) {
        return too_many(retry);
    }
    let from = state.limits.client_ip(peer, &headers).to_string();
    match state
        .admin
        .second_factor(&req.ticket, &req.code, &from)
        .await
    {
        Ok(signed) => signed_in(&signed),
        Err(e) => error(&e),
    }
}

/// The answer to a completed sign-in: the session cookie, and the CSRF
/// token in the body.
pub(super) fn signed_in(signed: &SignedIn) -> Response {
    let s = &signed.session;
    let max_age = (s.expires_at - chrono::Utc::now()).num_seconds().max(0);
    let cookie = format!(
        "{SESSION_COOKIE}={}; HttpOnly; SameSite=Strict; Secure; Path=/; Max-Age={max_age}",
        signed.id
    );
    (
        [
            ("set-cookie", cookie),
            ("cache-control", "no-store".to_owned()),
        ],
        Json(json!({
            "username": s.username, "csrf": s.csrf, "expires_at": s.expires_at,
            "recovery_codes": signed.recovery_codes,
            "recovery_left": signed.recovery_left,
        })),
    )
        .into_response()
}

/// A response that must not be cached (it carries secrets).
fn no_store(body: impl IntoResponse) -> Response {
    ([("cache-control", "no-store")], body).into_response()
}

/// `uri` as a QR code, in a `data:` URL the panel can show (its Content
/// Security Policy allows `data:` images).
fn qr_data_url(uri: &str) -> Option<String> {
    use base64::Engine;
    let code = qrcode::QrCode::with_error_correction_level(uri, qrcode::EcLevel::M).ok()?;
    let svg = code
        .render::<qrcode::render::svg::Color<'_>>()
        .min_dimensions(200, 200)
        .quiet_zone(true)
        .build();
    Some(format!(
        "data:image/svg+xml;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(svg)
    ))
}

/// `GET /api/v1/auth/session`: the current session, so a reloaded page
/// can recover its CSRF token (same-origin only: no CORS is served).
pub async fn current_session(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
) -> Response {
    match session(&state, &headers, false).await {
        Ok(s) => Json(json!({
            "username": s.username, "csrf": s.csrf, "expires_at": s.expires_at,
        }))
        .into_response(),
        Err(e) => error(&e),
    }
}

/// `POST /api/v1/auth/logout`.
pub async fn logout(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return error(&e),
    };
    if let Some(id) = cookie(&headers) {
        state.admin.logout(&by, &id).await;
    }
    StatusCode::NO_CONTENT.into_response()
}

/// `POST /api/v1/admin/namespaces` body.
#[derive(Debug, Deserialize)]
pub struct NamespaceRequest {
    name: String,
    #[serde(default)]
    description: String,
}

/// `POST /api/v1/admin/namespaces`.
pub async fn create_namespace(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    Json(req): Json<NamespaceRequest>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return error(&e),
    };
    match state
        .admin
        .create_namespace(&by, &req.name, &req.description)
    {
        Ok(ns) => {
            super::api_groups::publish(&state).await;
            (StatusCode::CREATED, Json(json!({ "name": ns }))).into_response()
        }
        Err(e) => error(&e),
    }
}

/// `POST /api/v1/admin/invites` body.
#[derive(Debug, Deserialize)]
pub struct InviteRequest {
    namespace: String,
    /// Machine name to fix (default: the machine chooses, its hostname).
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    ttl_secs: Option<i64>,
}

/// `POST /api/v1/admin/invites`: a machine invitation; the token is in this
/// response only.
pub async fn create_invite(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    Json(req): Json<InviteRequest>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return error(&e),
    };
    let ttl = req.ttl_secs.map_or(state.invite_ttl, Duration::seconds);
    match state
        .admin
        .create_invite(&by, &req.namespace, req.name.as_deref(), ttl)
    {
        Ok(c) => (
            StatusCode::CREATED,
            Json(json!({
                "id": c.invite.id,
                "token": c.token,
                "namespace": c.invite.namespace,
                "name": c.invite.name,
                "expires_at": c.invite.expires_at,
            })),
        )
            .into_response(),
        Err(e) => error(&e),
    }
}

/// `GET /api/v1/admin/invites`.
pub async fn list_invites(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return error(&e);
    }
    match state.admin.list_invites() {
        Ok(list) => Json(
            list.iter()
                .map(|i| {
                    json!({
                        "id": i.id, "namespace": i.namespace, "name": i.name,
                        "expires_at": i.expires_at, "used_at": i.used_at,
                        "created_at": i.created_at,
                    })
                })
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => error(&e),
    }
}

/// `GET /api/v1/admin/agents`.
pub async fn list_agents(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return error(&e);
    }
    // Shown in the agent's row; the list still loads if they cannot be read.
    let overrides: std::collections::HashMap<_, _> = state
        .reserves
        .overrides()
        .unwrap_or_default()
        .into_iter()
        .collect();
    match state.admin.list_agents() {
        Ok(list) => Json(
            list.iter()
                .map(|a| {
                    json!({
                        "id": a.identity.to_string(), "namespace": a.identity.namespace(),
                        "agent_id": a.identity.agent_id(), "enabled": a.enabled,
                        "generation": a.generation, "public_key": a.public_key,
                        "created_at": a.created_at, "machine": a.machine,
                        "quota_override_until": overrides.get(&a.identity),
                    })
                })
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => error(&e),
    }
}

/// `GET /api/v1/admin/flood`: pairs the storm guard cut and agents it
/// refused for their rate in the last minutes.
pub async fn flood(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return error(&e);
    }
    let cut: Vec<_> = state
        .access
        .cut_pairs()
        .into_iter()
        .map(|c| {
            json!({
                "namespace": c.pair.namespace, "a": c.pair.a, "b": c.pair.b, "until": c.until,
            })
        })
        .collect();
    let limited: Vec<_> = state
        .access
        .limited_senders()
        .into_iter()
        .map(|l| json!({ "id": l.identity.to_string(), "at": l.at }))
        .collect();
    Json(json!({ "cut_pairs": cut, "limited_senders": limited })).into_response()
}

/// `POST /api/v1/admin/flood/restore` body.
#[derive(Deserialize)]
pub struct RestorePairRequest {
    namespace: String,
    a: String,
    b: String,
}

/// `POST /api/v1/admin/flood/restore`: lifts the cut of a pair.
pub async fn restore_pair(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    Json(req): Json<RestorePairRequest>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return error(&e),
    };
    let (Ok(ns), Ok(a), Ok(b)) = (
        Namespace::parse(&req.namespace),
        AgentId::parse(&req.a),
        AgentId::parse(&req.b),
    ) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid pair"})),
        )
            .into_response();
    };
    let pair = Pair::new(ns, a, b);
    if !state.access.restore_pair(&pair) {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "that pair is not cut"})),
        )
            .into_response();
    }
    state
        .admin
        .audit_pair_restored(&by, format!("{}:{} {}", pair.namespace, pair.a, pair.b));
    StatusCode::NO_CONTENT.into_response()
}

/// `GET /api/v1/admin/machines`.
pub async fn list_machines(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return error(&e);
    }
    match state.admin.list_machines() {
        Ok(list) => Json(
            list.iter()
                .map(|m| {
                    json!({
                        "id": m.identity().to_string(), "namespace": m.namespace,
                        "name": m.name, "enabled": m.enabled, "created_at": m.created_at,
                    })
                })
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => error(&e),
    }
}

/// Body of the machine actions that cut agents: the connected ones the
/// administrator saw and agreed to cut. Optional.
#[derive(Debug, Default, Deserialize)]
pub struct Disconnect {
    #[serde(default)]
    disconnect: Vec<String>,
}

/// `POST /api/v1/admin/machines/{id}/disable`: also disables every agent
/// the machine created. `409` with `online` while any of them is connected
/// and not named in `disconnect`.
pub async fn disable_machine(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Option<Json<Option<Disconnect>>>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return error(&e),
    };
    let body = body.and_then(|Json(b)| b).unwrap_or_default();
    match state
        .admin
        .disable_machine(&by, &id, &body.disconnect)
        .await
    {
        Ok(()) => {
            super::api_groups::publish(&state).await;
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => error(&e),
    }
}

/// `DELETE /api/v1/admin/machines/{id}`: deletes a disabled machine and
/// every agent it created. `409`, deleting nothing, if one of them was
/// reactivated since.
pub async fn delete_machine(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return error(&e),
    };
    match state.admin.delete_machine(&by, &id).await {
        Ok(()) => {
            // The memberships of its agents went with them.
            super::api_groups::publish(&state).await;
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => error(&e),
    }
}

/// `POST /api/v1/admin/agents/{id}/rotate-token`: the new token is in this
/// response only.
pub async fn rotate_token(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return error(&e),
    };
    match state.admin.rotate_token(&by, &id).await {
        Ok(token) => Json(json!({ "token": token })).into_response(),
        Err(e) => error(&e),
    }
}

/// `POST /api/v1/admin/agents/{id}/disable`.
pub async fn disable(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return error(&e),
    };
    match state.admin.disable(&by, &id).await {
        Ok(()) => {
            super::api_groups::publish(&state).await;
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => error(&e),
    }
}

/// `DELETE /api/v1/admin/agents/{id}`: deletes a disabled agent.
pub async fn delete_agent(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return error(&e),
    };
    match state.admin.delete_agent(&by, &id).await {
        Ok(()) => {
            // Its memberships and favorite went with it.
            super::api_groups::publish(&state).await;
            state.favorites.changed();
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => error(&e),
    }
}

/// `GET /api/v1/admin/namespaces`.
pub async fn list_namespaces(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return error(&e);
    }
    match state.admin.list_namespaces() {
        Ok(list) => Json(
            list.iter()
                .map(|n| {
                    json!({
                        "name": n.name, "description": n.description,
                        "created_at": n.created_at, "enabled_agents": n.enabled_agents,
                    })
                })
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => error(&e),
    }
}

/// `DELETE /api/v1/admin/namespaces/{name}`: `409` while it holds an
/// enabled agent.
pub async fn delete_namespace(
    State(state): State<Arc<PublicState>>,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return error(&e),
    };
    match state.admin.delete_namespace(&by, &name) {
        Ok(()) => {
            super::api_groups::publish(&state).await;
            state.favorites.changed();
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => error(&e),
    }
}

/// `DELETE /api/v1/admin/invites/{id}`: withdraws an unused invitation.
pub async fn delete_invite(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return error(&e),
    };
    match state.admin.delete_invite(&by, &id) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => error(&e),
    }
}

/// `POST /api/v1/admin/agents/{id}/forget-card`: `409` if the agent answers
/// a liveness probe.
pub async fn forget_card(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return error(&e),
    };
    match state.admin.forget_card(&by, &id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => error(&e),
    }
}

/// Largest page of the audit trail.
pub const MAX_AUDIT_LIMIT: u32 = 1000;

/// `GET /api/v1/admin/audit` query.
#[derive(Debug, Deserialize)]
pub struct AuditQuery {
    #[serde(default)]
    limit: Option<u32>,
}

/// `GET /api/v1/admin/audit?limit=N`: newest first (default 100).
pub async fn audit(
    State(state): State<Arc<PublicState>>,
    Query(q): Query<AuditQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return error(&e);
    }
    let limit = q.limit.unwrap_or(100).min(MAX_AUDIT_LIMIT);
    match state.admin.audit_trail(limit) {
        Ok(list) => Json(
            list.iter()
                .map(|e| {
                    json!({
                        "at": e.at, "action": e.action.as_str(),
                        "subject": e.subject, "actor": e.actor,
                    })
                })
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => error(&e),
    }
}

/// How often an open card feed checks that its session is still valid.
const FEED_RECHECK: std::time::Duration = std::time::Duration::from_secs(15);

struct Feed {
    pending: VecDeque<Event>,
    changes: tokio::sync::broadcast::Receiver<CardChange>,
    messages: tokio::sync::broadcast::Receiver<OperatorMessage>,
    approvals: tokio::sync::broadcast::Receiver<()>,
    label_changes: tokio::sync::broadcast::Receiver<()>,
    host_labels: Arc<HostLabels>,
    favorite_changes: tokio::sync::broadcast::Receiver<()>,
    favorites: Arc<Favorites>,
    /// Last favorites sent, so an unchanged list is not sent again.
    sent_favorites: Option<String>,
    star_changes: tokio::sync::broadcast::Receiver<crate::domain::starred::StarChange>,
    task_changes: tokio::sync::broadcast::Receiver<()>,
    proposal_changes: tokio::sync::broadcast::Receiver<()>,
    norm_changes: tokio::sync::broadcast::Receiver<()>,
    question_changes: tokio::sync::broadcast::Receiver<()>,
    confirmation_changes: tokio::sync::broadcast::Receiver<()>,
    waiting_changes: tokio::sync::broadcast::Receiver<()>,
    /// Last pending list sent, so an unchanged list is not sent again.
    sent_approvals: Option<String>,
    operator: Arc<Operator>,
    live: Arc<LiveCards>,
    admin: Arc<Admin>,
    session_id: String,
    recheck: tokio::time::Interval,
}

fn snapshot_event(cards: &[koine_protocol::AgentCard]) -> Event {
    Event::default()
        .event("snapshot")
        .json_data(cards)
        .expect("cards serialize")
}

fn change_event(change: &CardChange) -> Event {
    match change {
        CardChange::Updated(card) => Event::default()
            .event("card")
            .json_data(card)
            .expect("cards serialize"),
        CardChange::Removed(id) => Event::default()
            .event("removed")
            .json_data(json!({ "id": id.to_string() }))
            .expect("ids serialize"),
    }
}

impl Feed {
    /// Queues the pending tool approvals when they differ from the last sent.
    fn queue_approvals(&mut self) {
        let pending = match self.operator.pending_approvals() {
            Ok(pending) => pending,
            Err(e) => {
                // The panel's periodic read catches up.
                tracing::warn!("could not read pending approvals for the feed: {e}");
                return;
            }
        };
        let data = serde_json::to_string(&pending).expect("approvals serialize");
        if self.sent_approvals.as_deref() == Some(data.as_str()) {
            return;
        }
        self.pending
            .push_back(Event::default().event("approvals").data(data.clone()));
        self.sent_approvals = Some(data);
    }

    /// Queues every host label.
    fn queue_host_labels(&mut self) {
        match super::api_host_labels::listing(&self.host_labels) {
            Ok(list) => self.pending.push_back(
                Event::default()
                    .event("host_labels")
                    .json_data(list)
                    .expect("labels serialize"),
            ),
            // The panel's own read catches up.
            Err(e) => tracing::warn!("could not read host labels for the feed: {e}"),
        }
    }

    /// Queues the favorite chats when they differ from the last sent.
    fn queue_favorites(&mut self) {
        let data = match super::api_favorites::listing(&self.favorites) {
            Ok(list) => list.to_string(),
            // The next read of the conversations catches up.
            Err(e) => {
                tracing::warn!("could not read the favorites for the feed: {e}");
                return;
            }
        };
        if self.sent_favorites.as_deref() == Some(data.as_str()) {
            return;
        }
        self.pending
            .push_back(Event::default().event("favorites").data(data.clone()));
        self.sent_favorites = Some(data);
    }
}

fn card_feed(feed: Feed) -> impl Stream<Item = Result<Event, Infallible>> {
    futures_util::stream::unfold(feed, |mut feed| async move {
        loop {
            if let Some(event) = feed.pending.pop_front() {
                return Some((Ok(event), feed));
            }
            tokio::select! {
                change = feed.changes.recv() => match change {
                    Ok(change) => {
                        feed.pending.push_back(change_event(&change));
                        // A disabled agent's requests leave the list.
                        if matches!(change, CardChange::Removed(_)) {
                            feed.queue_approvals();
                        }
                    }
                    // Too slow: start over from a fresh snapshot.
                    Err(RecvError::Lagged(_)) => {
                        let (cards, rx) = feed.live.follow();
                        feed.changes = rx;
                        feed.pending.push_back(snapshot_event(&cards));
                    }
                    Err(RecvError::Closed) => return None,
                },
                message = feed.messages.recv() => match message {
                    Ok(m) => feed.pending.push_back(
                        Event::default()
                            .event("message")
                            .json_data(super::api_operator::message_json(&m))
                            .expect("messages serialize"),
                    ),
                    // The panel reloads a conversation when it opens it.
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return None,
                },
                tick = feed.approvals.recv() => match tick {
                    Ok(()) | Err(RecvError::Lagged(_)) => feed.queue_approvals(),
                    Err(RecvError::Closed) => return None,
                },
                tick = feed.label_changes.recv() => match tick {
                    Ok(()) | Err(RecvError::Lagged(_)) => feed.queue_host_labels(),
                    Err(RecvError::Closed) => return None,
                },
                tick = feed.favorite_changes.recv() => match tick {
                    Ok(()) | Err(RecvError::Lagged(_)) => feed.queue_favorites(),
                    Err(RecvError::Closed) => return None,
                },
                change = feed.star_changes.recv() => match change {
                    Ok(change) => feed.pending.push_back(super::api_starred::event(Some(&change))),
                    Err(RecvError::Lagged(_)) => feed.pending.push_back(super::api_starred::event(None)),
                    Err(RecvError::Closed) => return None,
                },
                // The panel reads the tasks again.
                tick = feed.task_changes.recv() => match tick {
                    Ok(()) | Err(RecvError::Lagged(_)) => feed.pending.push_back(
                        Event::default().event("tasks").data("changed"),
                    ),
                    Err(RecvError::Closed) => return None,
                },
                // And whose confirmations do not reach the operator.
                tick = feed.confirmation_changes.recv() => match tick {
                    Ok(()) | Err(RecvError::Lagged(_)) => feed.pending.push_back(
                        Event::default().event("confirmations").data("changed"),
                    ),
                    Err(RecvError::Closed) => return None,
                },
                // And which agents may be stuck.
                tick = feed.waiting_changes.recv() => match tick {
                    Ok(()) | Err(RecvError::Lagged(_)) => feed.pending.push_back(
                        Event::default().event("waiting").data("changed"),
                    ),
                    Err(RecvError::Closed) => return None,
                },
                // And the questions answered or put away.
                tick = feed.question_changes.recv() => match tick {
                    Ok(()) | Err(RecvError::Lagged(_)) => feed.pending.push_back(
                        Event::default().event("questions").data("changed"),
                    ),
                    Err(RecvError::Closed) => return None,
                },
                // And the norms.
                tick = feed.norm_changes.recv() => match tick {
                    Ok(()) | Err(RecvError::Lagged(_)) => feed.pending.push_back(
                        Event::default().event("norms").data("changed"),
                    ),
                    Err(RecvError::Closed) => return None,
                },
                // And the proposals and roles.
                tick = feed.proposal_changes.recv() => match tick {
                    Ok(()) | Err(RecvError::Lagged(_)) => feed.pending.push_back(
                        Event::default().event("proposals").data("changed"),
                    ),
                    Err(RecvError::Closed) => return None,
                },
                _ = feed.recheck.tick() => {
                    // Logout or expiry ends the feed.
                    if feed.admin.authorize(Some(&feed.session_id), None, false).await.is_err() {
                        return None;
                    }
                }
            }
        }
    })
}

/// `GET /api/v1/admin/events`: server-sent events with every agent card
/// (`snapshot`), then each change (`card`, `removed`) and each message the
/// operator sends or receives (`message`), and the pending tool approvals
/// (`approvals`), the host labels (`host_labels`) and the favorite chats
/// (`favorites`, the whole list) at the start and
/// whenever they change, `starred` for each star put on a message or taken
/// from it, `tasks` whenever the group tasks change and
/// `proposals` whenever proposals or roles do, `norms` when the norms of
/// groups do, `questions` when a question of an agent stops waiting, and `confirmations` when
/// what stays in the agents' clients does, and `waiting` when the agents
/// that may be stuck do.
pub async fn events(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return error(&e);
    }
    let Some(session_id) = cookie(&headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let (cards, changes) = state.live.follow();
    let mut recheck = tokio::time::interval(FEED_RECHECK);
    recheck.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut feed = Feed {
        pending: VecDeque::from([snapshot_event(&cards)]),
        changes,
        messages: state.operator.subscribe(),
        approvals: state.operator.follow_approvals(),
        label_changes: state.host_labels.follow(),
        favorite_changes: state.favorites.follow(),
        favorites: state.favorites.clone(),
        sent_favorites: None,
        star_changes: state.starred.follow(),
        task_changes: state.tasks.follow(),
        proposal_changes: state.proposals.follow(),
        norm_changes: state.norms.follow(),
        question_changes: state.operator.follow_questions(),
        confirmation_changes: state.confirmations.follow(),
        waiting_changes: state.waiting.follow(),
        host_labels: state.host_labels.clone(),
        sent_approvals: None,
        operator: state.operator.clone(),
        live: state.live.clone(),
        admin: state.admin.clone(),
        session_id,
        recheck,
    };
    feed.queue_approvals();
    feed.queue_host_labels();
    feed.queue_favorites();
    Sse::new(card_feed(feed))
        .keep_alive(KeepAlive::default())
        .into_response()
}
