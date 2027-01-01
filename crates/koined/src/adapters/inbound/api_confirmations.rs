//! The record of confirmations: bridges report with their agent's token,
//! administrators read. Commands may be private, so nothing is cached.

use std::sync::Arc;

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use koine_protocol::AgentIdentity;
use koine_protocol::confirmation::ConfirmationReport;
use serde::Deserialize;

use super::PublicState;
use super::api_admin::{admin_error, session};
use super::api_attachments::{caller, unauthorized};
use super::api_operator::{error, operator_error};
use crate::app::confirmations::unanswered::{RetryError, retry_text};
use crate::app::confirmations::{ConfirmationError, Filter};
use crate::ports::StoreError;

const MAX_BODY: usize = 16 * 1024;
/// `fix` carries what the screen sends: up to 20,000 ids, the message and
/// the log of a whole period as a file, which the file store bounds
/// (25 MiB by default, `KOINED_MAX_ATTACHMENT_BYTES`); room for that, its
/// JSON escaping and the rest.
const MAX_FIX_BODY: usize = 64 * 1024 * 1024;
/// At most this many messages for a log when the bus keeps no files.
const MAX_LOG_PARTS: usize = 10;

/// The routes, for bridges and for the operator.
pub fn routes() -> Router<Arc<PublicState>> {
    Router::new()
        .route("/api/v1/confirmations", post(report))
        .route("/api/v1/admin/confirmations", get(list))
        .route("/api/v1/admin/confirmations/summary", get(summary))
        .route("/api/v1/admin/confirmations/unseen", get(unseen))
        .route(
            "/api/v1/admin/confirmations/unseen/{agent}/hide",
            post(hide),
        )
        .route("/api/v1/admin/confirmations/unanswered", get(unanswered))
        .route(
            "/api/v1/admin/confirmations/fix",
            post(fix).layer(DefaultBodyLimit::max(MAX_FIX_BODY)),
        )
        .route("/api/v1/admin/confirmations/clear", post(clear))
        .route(
            "/api/v1/admin/confirmations/clear/{id}",
            axum::routing::delete(undo_clear),
        )
        .route("/api/v1/admin/confirmations/readers", get(readers))
        .route(
            "/api/v1/admin/confirmations/readers/{agent}",
            axum::routing::delete(remove_reader),
        )
        .route("/api/v1/confirmations/log", post(log))
        .route(
            "/api/v1/admin/confirmations/unanswered/{id}/retry",
            post(retry),
        )
        .route(
            "/api/v1/admin/confirmations/unanswered/{id}/dismiss",
            post(dismiss),
        )
        .layer(DefaultBodyLimit::max(MAX_BODY))
}

fn no_store(body: impl IntoResponse) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], body).into_response()
}

fn failed(e: &StoreError) -> Response {
    tracing::error!("confirmation record failed: {e}");
    error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
}

async fn report(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    input: Result<Json<ConfirmationReport>, JsonRejection>,
) -> Response {
    let Some(agent) = caller(&state, &headers) else {
        return unauthorized();
    };
    if let Err(retry) = state.limits.take_confirmation(&agent) {
        return no_store((
            [(header::RETRY_AFTER, retry.to_string())],
            error(
                StatusCode::TOO_MANY_REQUESTS,
                "confirmation report rate limit",
            ),
        ));
    }
    let Json(input) = match input {
        Ok(i) => i,
        Err(e) => return error(e.status(), e.body_text()),
    };
    match state.confirmations.report(&agent, &input) {
        Ok(owed) => {
            if let Some(c) = owed {
                let by = c.decided_by.as_deref().unwrap_or_default();
                let reason = c.reason.as_deref().unwrap_or_default();
                super::api_approvals::write_reason(&state, by, &c, reason).await;
            }
            no_store(StatusCode::NO_CONTENT)
        }
        Err(e @ ConfirmationError::Invalid(_)) => error(StatusCode::BAD_REQUEST, e),
        Err(ConfirmationError::Store(e)) => failed(&e),
    }
}

/// What to look at.
#[derive(Debug, Deserialize)]
pub struct Asked {
    days: Option<i64>,
    agent: Option<String>,
    client: Option<String>,
    #[serde(default)]
    tool: String,
    #[serde(default)]
    group: String,
    /// Text the command must hold, for the list of all of them.
    #[serde(default)]
    q: String,
    /// One row per distinct command, counted over the whole period.
    /// `true` or `1`.
    #[serde(default, deserialize_with = "flag")]
    rows: bool,
    /// With those the operator cleared, marked. `true` or `1`.
    #[serde(default, deserialize_with = "flag")]
    cleared: bool,
    /// The operator is looking at it: the next unanswered request notifies
    /// again. A panel in the background leaves it out.
    #[serde(default, deserialize_with = "flag")]
    seen: bool,
}

/// A yes in a query string: `true` or `1`, as a browser may send it.
fn flag<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    match String::deserialize(d)?.as_str() {
        "true" | "1" => Ok(true),
        "false" | "0" | "" => Ok(false),
        other => Err(serde::de::Error::custom(format!(
            "expected true or false, not `{other}`"
        ))),
    }
}

impl Asked {
    fn filter(&self) -> Filter {
        let some = |s: &Option<String>| s.clone().filter(|s| !s.is_empty());
        Filter {
            days: self.days,
            agent: some(&self.agent),
            client: some(&self.client),
            cleared: self.cleared,
        }
    }
}

type Params = Result<Query<Asked>, QueryRejection>;

async fn summary(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    query: Params,
) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    let Query(q) = match query {
        Ok(q) => q,
        Err(e) => return error(StatusCode::BAD_REQUEST, e.body_text()),
    };
    match state.confirmations.summary(&q.filter()) {
        Ok(v) => no_store(Json(v)),
        Err(e) => failed(&e),
    }
}

async fn list(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    query: Params,
) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    let Query(q) = match query {
        Ok(q) => q,
        Err(e) => return error(StatusCode::BAD_REQUEST, e.body_text()),
    };
    if q.seen {
        state.confirmations.seen_unanswered();
    }
    // Without a group: every request, newest first.
    let listed = if q.rows {
        state.confirmations.grouped(&q.filter(), &q.q)
    } else if q.tool.is_empty() && q.group.is_empty() {
        state.confirmations.list(&q.filter(), &q.q)
    } else {
        state.confirmations.of_group(&q.filter(), &q.tool, &q.group)
    };
    match listed {
        Ok(v) => no_store(Json(v)),
        Err(e) => failed(&e),
    }
}

async fn unseen(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    match state.confirmations.unseen() {
        Ok(v) => no_store(Json(v)),
        Err(e) => failed(&e),
    }
}

async fn hide(
    State(state): State<Arc<PublicState>>,
    Path(agent): Path<AgentIdentity>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, true).await {
        return admin_error(&e);
    }
    state.confirmations.hide(&agent);
    no_store(StatusCode::NO_CONTENT)
}

/// Whether the operator looks at the list (`?seen=true`).
#[derive(Debug, Deserialize)]
pub struct Looking {
    #[serde(default, deserialize_with = "flag")]
    seen: bool,
}

async fn unanswered(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    looking: Result<Query<Looking>, QueryRejection>,
) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    // The app also reads the list when a notification arrives, so only a
    // panel that shows it says so.
    if looking.is_ok_and(|Query(l)| l.seen) {
        state.confirmations.seen_unanswered();
    }
    match state.confirmations.unanswered() {
        Ok(v) => no_store(Json(v)),
        Err(e) => failed(&e),
    }
}

/// Asks the agent to ask again. It approves nothing.
async fn retry(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let admin = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return admin_error(&e),
    };
    let entry = match state.confirmations.start_retry(&id) {
        Ok(entry) => entry,
        Err(e @ RetryError::NotFound) => return error(StatusCode::NOT_FOUND, e),
        Err(e @ RetryError::AlreadyAsked(_)) => return error(StatusCode::CONFLICT, e),
        Err(RetryError::Store(e)) => return failed(&e),
    };
    let sent = state
        .operator
        .send(
            &admin.username,
            &entry.agent,
            retry_text(&entry),
            Vec::new(),
        )
        .await;
    match sent {
        Ok(_) => no_store(StatusCode::NO_CONTENT),
        Err(e) => {
            state.confirmations.not_asked(&entry);
            operator_error(&e)
        }
    }
}

/// `POST /api/v1/admin/confirmations/fix` body.
#[derive(Debug, Deserialize)]
pub struct FixRequest {
    /// Agent asked to fix them.
    to: AgentIdentity,
    /// The message, as the operator left it.
    text: String,
    /// The confirmations it is about; none for a list sent to read.
    #[serde(default)]
    ids: Vec<String>,
    /// The log that goes with it, as a file.
    #[serde(default)]
    file: Option<LogFile>,
}

/// A text file the panel built from the record.
#[derive(Debug, Deserialize)]
pub struct LogFile {
    name: String,
    text: String,
}

/// Characters of a log per message when there is no file store.
const LOG_PART: usize = 200_000;

/// `text` in pieces of at most `max` characters, cut at line ends when it can.
fn parts(text: &str, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut part = String::new();
    for line in text.split_inclusive('\n') {
        if part.chars().count() + line.chars().count() > max && !part.is_empty() {
            out.push(std::mem::take(&mut part));
        }
        let mut line = line;
        while line.chars().count() > max {
            let at = line.char_indices().nth(max).map_or(line.len(), |(i, _)| i);
            out.push(line[..at].to_owned());
            line = &line[at..];
        }
        part.push_str(line);
    }
    if !part.is_empty() {
        out.push(part);
    }
    out
}

/// Sends `text` to `to` as the operator's message and records on each of
/// `ids` who was asked to fix it, so the list says so.
async fn fix(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    input: Result<Json<FixRequest>, JsonRejection>,
) -> Response {
    let admin = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return admin_error(&e),
    };
    let Json(input) = match input {
        Ok(i) => i,
        Err(e) => return error(e.status(), e.body_text()),
    };
    if input.text.trim().is_empty() || input.ids.len() > 20_000 {
        return error(
            StatusCode::BAD_REQUEST,
            "a message and at most 20,000 requests",
        );
    }
    let to = input.to.to_string();
    let max_file = state.operator.max_file_bytes();
    let fits = |f: &LogFile| max_file.is_some_and(|max| f.text.len() as u64 <= max);
    let mb = |b: u64| format!("{:.1} MB", b as f64 / 1_048_576.0);
    if let (Some(f), Some(max)) = (&input.file, max_file)
        && f.text.len() as u64 > max
    {
        return error(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "The log is {} and this bus takes files up to {}. Choose a shorter period or one agent, or use Copy the list.",
                mb(f.text.len() as u64),
                mb(max)
            ),
        );
    }
    if let Some(f) = &input.file
        && max_file.is_none()
        && f.text.len() > LOG_PART * MAX_LOG_PARTS
    {
        return error(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "This bus keeps no files, and the log ({}) would take more than {MAX_LOG_PARTS} messages. Choose a shorter period or one agent, or use Copy the list.",
                mb(f.text.len() as u64)
            ),
        );
    }
    if input.text.len() > koine_protocol::envelope::MAX_ENVELOPE_BYTES / 2 {
        return error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "The message is too long for one message. Shorten it: the log goes in the file.",
        );
    }
    // A file when the bus has a file store; else the log in the text, in
    // parts, saying so.
    let (text, files, rest) = match input.file {
        Some(f) if fits(&f) => {
            let file = crate::app::operator::OutgoingFile {
                name: f.name,
                data: f.text.into_bytes().into(),
            };
            (input.text, vec![file], Vec::new())
        }
        Some(f) => {
            let pieces = parts(&f.text, LOG_PART);
            let n = pieces.len();
            let text = format!(
                "{}\n\n(This bus keeps no files, so the log, {}, follows in {n} {}.)",
                input.text,
                f.name,
                if n == 1 { "message" } else { "messages" }
            );
            let rest = pieces
                .into_iter()
                .enumerate()
                .map(|(i, p)| format!("{} {} of {n}:\n\n{p}", f.name, i + 1))
                .collect();
            (text, Vec::new(), rest)
        }
        None => (input.text, Vec::new(), Vec::new()),
    };
    if let Err(e) = state.operator.send(&admin.username, &to, text, files).await {
        return operator_error(&e);
    }
    for part in rest {
        if let Err(e) = state
            .operator
            .send(&admin.username, &to, part, Vec::new())
            .await
        {
            return operator_error(&e);
        }
    }
    // Asking it to fix requests lets it read the whole record, as the panel
    // says, until the operator takes it back.
    if let Err(e) = state.confirmations.grant_reader(&input.to, &admin.username) {
        return failed(&e);
    }
    if input.ids.is_empty() {
        return no_store(StatusCode::NO_CONTENT);
    }
    match state
        .confirmations
        .asked_to_fix(&input.ids, &input.to, &admin.username)
    {
        Ok(_) => no_store(StatusCode::NO_CONTENT),
        Err(e) => failed(&e),
    }
}

/// `POST /api/v1/admin/confirmations/clear`: hides what was over in the
/// list the operator read, or one row of it.
async fn clear(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    input: Result<Json<crate::app::confirmations::ClearInput>, JsonRejection>,
) -> Response {
    let admin = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return admin_error(&e),
    };
    let Json(input) = match input {
        Ok(i) => i,
        Err(e) => return error(e.status(), e.body_text()),
    };
    match state.confirmations.clear(&admin.username, input) {
        Ok(id) => no_store(Json(serde_json::json!({ "id": id }))),
        Err(e) => failed(&e),
    }
}

async fn undo_clear(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, true).await {
        return admin_error(&e);
    }
    match state.confirmations.undo_clear(&id) {
        Ok(true) => no_store(StatusCode::NO_CONTENT),
        Ok(false) => error(StatusCode::NOT_FOUND, "nothing to undo"),
        Err(e) => failed(&e),
    }
}

async fn readers(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    match state.confirmations.readers() {
        Ok(v) => no_store(Json(serde_json::json!({ "readers": v }))),
        Err(e) => failed(&e),
    }
}

async fn remove_reader(
    State(state): State<Arc<PublicState>>,
    Path(agent): Path<AgentIdentity>,
    headers: HeaderMap,
) -> Response {
    let admin = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return admin_error(&e),
    };
    match state.confirmations.remove_reader(&agent, &admin.username) {
        Ok(true) => no_store(StatusCode::NO_CONTENT),
        Ok(false) => error(StatusCode::NOT_FOUND, "that agent may not read the record"),
        Err(e) => failed(&e),
    }
}

/// `POST /api/v1/confirmations/log`: an agent reads the record with its
/// token, if the operator let it.
async fn log(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    input: Result<Json<crate::app::confirmations::LogQuery>, JsonRejection>,
) -> Response {
    let Some(agent) = caller(&state, &headers) else {
        return unauthorized();
    };
    let Json(query) = match input {
        Ok(i) => i,
        Err(e) => return error(e.status(), e.body_text()),
    };
    match state.confirmations.log(&agent, &query) {
        Ok(v) => no_store(Json(v)),
        Err(e @ crate::app::confirmations::LogError::NotAllowed(_)) => {
            error(StatusCode::FORBIDDEN, e)
        }
        Err(e @ crate::app::confirmations::LogError::Invalid(_)) => {
            error(StatusCode::BAD_REQUEST, e)
        }
        Err(crate::app::confirmations::LogError::Store(e)) => failed(&e),
    }
}

async fn dismiss(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, true).await {
        return admin_error(&e);
    }
    match state.confirmations.dismiss(&id) {
        Ok(true) => no_store(StatusCode::NO_CONTENT),
        Ok(false) => error(StatusCode::NOT_FOUND, "nothing unanswered has that id"),
        Err(e) => failed(&e),
    }
}

#[cfg(test)]
mod tests {
    use super::parts;

    #[test]
    fn a_log_without_a_file_store_goes_in_parts_cut_at_line_ends() {
        let log = "line one\nline two\nline three\n";
        assert_eq!(parts(log, 1000), [log]);
        assert_eq!(parts(log, 20), ["line one\nline two\n", "line three\n"]);
        let long = "x".repeat(25);
        assert_eq!(
            parts(&long, 10).iter().map(String::len).collect::<Vec<_>>(),
            [10, 10, 5]
        );
        assert_eq!(parts(log, 20).concat(), log, "nothing lost");
    }
}
