//! Admin API for client sessions opened through hosts' launchers.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures_util::Stream;
use koine_protocol::launch::{Input, LaunchCommand};
use tokio::sync::broadcast::error::RecvError;

use crate::app::admin::Admin;
use crate::app::operator::asked_open::OpenSession;
use crate::app::operator::{Operator, Watch};
use serde::Deserialize;
use serde_json::json;

use super::PublicState;
use super::api_admin::{admin_error, cookie, session};
use super::api_attachments::{caller, unauthorized};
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
                "terminal": info.terminal,
                "features": info.features, "newline_clients": info.newline_clients,
            })
        })
        .collect();
    Json(launchers).into_response()
}

/// `POST /api/v1/sessions`, from an agent: asks the operator to let it open
/// one on a machine. How it goes reaches the agent as a message.
pub async fn ask(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    Json(wanted): Json<OpenSession>,
) -> Response {
    let Some(agent) = caller(&state, &headers) else {
        return unauthorized();
    };
    if let Err(retry) = state.limits.take_approval(&agent) {
        return (
            [(header::RETRY_AFTER, retry.to_string())],
            error(
                StatusCode::TOO_MANY_REQUESTS,
                "too many requests; wait a moment",
            ),
        )
            .into_response();
    }
    match state.operator.ask_to_open(&agent, wanted) {
        Ok(request) => {
            state.confirmations.requested(&request);
            let body = json!({
                "asked": request.summary,
                "expires_at": request.expires_at,
                "note": "The user has to approve it. You get a message when its agent is connected, \
                         or if it does not open: do not wait for it, nor ask again. If nothing comes by \
                         expires_at, nobody answered.",
            });
            (StatusCode::ACCEPTED, Json(body)).into_response()
        }
        Err(e) => operator_error(&e),
    }
}

/// `GET /api/v1/admin/launchers/frequent`: the sessions opened most from
/// the panel, to open again in one tap.
pub async fn frequent(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    match state.operator.frequent_sessions() {
        Ok(v) => ([(header::CACHE_CONTROL, "no-store")], Json(v)).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

/// `PUT /api/v1/admin/launchers/frequent`: pins one, or takes it off the
/// list until it is opened again.
pub async fn change_frequent(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    Json(change): Json<crate::app::operator::frequent::SpotChange>,
) -> Response {
    if let Err(e) = session(&state, &headers, true).await {
        return admin_error(&e);
    }
    match state.operator.change_session_spot(&change) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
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

/// `POST /api/v1/admin/launchers/{id}/sessions/{name}/wake`: has an idle
/// OpenCode session load koine again. Its agent connects by itself.
pub async fn wake(
    State(state): State<Arc<PublicState>>,
    Path((id, name)): Path<(String, String)>,
    headers: HeaderMap,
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
                "too many sessions woken; wait a moment",
            ),
        )
            .into_response();
    }
    let command = LaunchCommand::Wake { session: name };
    match state
        .operator
        .launch(&by.username, &id, command, None)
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

/// How often a watched terminal asks the launcher to keep publishing, and
/// checks the administrator is still signed in.
const WATCH_RENEW: Duration = Duration::from_secs(10);

/// A terminal the panel watches; the audit trail records when it stops.
struct ScreenFeed {
    operator: Arc<Operator>,
    admin: Arc<Admin>,
    session_id: String,
    watch: Watch,
    renew: tokio::time::Interval,
    /// Set once the feed has said why it ends.
    done: bool,
}

impl Drop for ScreenFeed {
    fn drop(&mut self) {
        self.operator.end_watch(&self.watch);
    }
}

fn screen_feed(feed: ScreenFeed) -> impl Stream<Item = Result<Event, Infallible>> {
    futures_util::stream::unfold(feed, |mut feed| async move {
        if feed.done {
            return None;
        }
        loop {
            tokio::select! {
                screen = feed.watch.screens.recv() => match screen {
                    Ok(s) if feed.watch.shows(&s) => {
                        let event = Event::default()
                            .event("screen")
                            .json_data(&s.screen)
                            .expect("screens serialize");
                        return Some((Ok(event), feed));
                    }
                    // Another terminal's, or skipped: the next one is whole.
                    Ok(_) | Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return None,
                },
                _ = feed.renew.tick() => {
                    // Logout or expiry ends the feed.
                    if feed.admin.authorize(Some(&feed.session_id), None, false).await.is_err() {
                        return None;
                    }
                    if let Err(e) = feed.operator.renew_watch(&feed.watch).await {
                        feed.done = true;
                        let event = Event::default().event("closed").data(e.to_string());
                        return Some((Ok(event), feed));
                    }
                }
            }
        }
    })
}

/// `GET .../screen` query: the panel's screen, in columns and rows, to fit
/// the session to.
#[derive(Deserialize)]
pub struct ScreenQuery {
    cols: Option<u16>,
    rows: Option<u16>,
}

/// `GET /api/v1/admin/launchers/{id}/sessions/{name}/screen`: server-sent
/// events with the session's screen (`screen`) each time it changes, while
/// the panel keeps the stream open; `closed` says why it ended. Needs the
/// launcher started with `--terminal view` or `control`. With `?cols=&rows=`,
/// on a launcher with `--terminal control` that fits sessions, the session
/// fits the smallest screen that asks, until 30 s after the last one goes.
pub async fn screen(
    State(state): State<Arc<PublicState>>,
    Path((id, name)): Path<(String, String)>,
    Query(query): Query<ScreenQuery>,
    headers: HeaderMap,
) -> Response {
    let by = match session(&state, &headers, false).await {
        Ok(s) => s,
        Err(e) => return admin_error(&e),
    };
    let Some(session_id) = cookie(&headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let watch = match state
        .operator
        .watch_terminal(&by.username, &id, &name, query.cols.zip(query.rows))
        .await
    {
        Ok(w) => w,
        Err(e) => return operator_error(&e),
    };
    let start = tokio::time::Instant::now() + WATCH_RENEW;
    let mut renew = tokio::time::interval_at(start, WATCH_RENEW);
    renew.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let feed = ScreenFeed {
        operator: state.operator.clone(),
        admin: state.admin.clone(),
        session_id,
        watch,
        renew,
        done: false,
    };
    (
        [(header::CACHE_CONTROL, "no-store")],
        Sse::new(screen_feed(feed)).keep_alive(KeepAlive::default()),
    )
        .into_response()
}

/// `GET .../history` query.
#[derive(Deserialize)]
pub struct HistoryQuery {
    #[serde(default = "default_history_lines")]
    lines: u32,
}

fn default_history_lines() -> u32 {
    500
}

/// `GET /api/v1/admin/launchers/{id}/sessions/{name}/history?lines=N`: the
/// last `N` lines of the session's history (at most 2000) and its screen,
/// as the launcher reads them now. Same access as watching; never cached.
/// On the alternate screen `alternate` is true and there are no lines.
pub async fn history(
    State(state): State<Arc<PublicState>>,
    Path((id, name)): Path<(String, String)>,
    Query(query): Query<HistoryQuery>,
    headers: HeaderMap,
) -> Response {
    let by = match session(&state, &headers, false).await {
        Ok(s) => s,
        Err(e) => return admin_error(&e),
    };
    match state
        .operator
        .history(&by.username, &id, &name, query.lines)
        .await
    {
        Ok(h) => (
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({
                "content": h.content, "cols": h.cols, "lines": h.lines,
                "truncated": h.truncated, "alternate": h.alternate, "at": h.at,
            })),
        )
            .into_response(),
        Err(e) => no_store(operator_error(&e)),
    }
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    r
}

/// `POST /api/v1/admin/launchers/{id}/sessions/{name}/keys` body.
#[derive(Deserialize)]
pub struct KeysRequest {
    input: Vec<Input>,
    /// Chosen by the panel for each request: a repeat types nothing.
    #[serde(default)]
    id: Option<String>,
}

/// `POST /api/v1/admin/launchers/{id}/sessions/{name}/keys`: types into
/// the session, in order: `{"id": "…", "input": [{"text": "2"}, {"key":
/// "enter"}]}`. Needs the launcher started with `--terminal control`. A
/// request with the same `id` as an earlier one in the last 10 minutes
/// types nothing and gets the earlier answer; with other keys it is refused.
/// The audit trail records how many characters and which named keys, never
/// the text.
pub async fn keys(
    State(state): State<Arc<PublicState>>,
    Path((id, name)): Path<(String, String)>,
    headers: HeaderMap,
    Json(req): Json<KeysRequest>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return admin_error(&e),
    };
    if let Err(retry) = state.limits.take_keys(&by.username) {
        return (
            [(header::RETRY_AFTER, retry.to_string())],
            error(
                StatusCode::TOO_MANY_REQUESTS,
                "typing too fast; wait a moment",
            ),
        )
            .into_response();
    }
    match state
        .operator
        .type_into(&by.username, &id, &name, req.input, req.id)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => operator_error(&e),
    }
}
