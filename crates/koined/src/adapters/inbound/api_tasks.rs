//! Group tasks over HTTP. Administrators write tasks, name each group's
//! coordinator and say what each agent may do (session and CSRF, as the
//! rest of the Admin API). Bridges act for their agent with its token: the
//! coordinator splits and assigns, owners report and finish.

use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use koine_protocol::AgentIdentity;
use serde::Deserialize;
use serde_json::{Value, json};

use super::PublicState;
use super::api_admin::{admin_error, session};
use super::api_attachments::{caller, unauthorized};
use crate::app::tasks::TasksError;
use crate::domain::task::{
    BundleInput, Coordinators, NewSubtask, NewTask, OperatorAction, TaskError, WorkspaceInput,
};
use crate::ports::StoreError;

/// Largest request body: a task's description (16 KiB) with room for
/// JSON escaping.
pub const MAX_BODY: usize = 64 * 1024;

/// The task routes, for the operator and for agents.
pub fn routes() -> Router<Arc<PublicState>> {
    Router::new()
        .route("/api/v1/admin/tasks", get(overview).post(create))
        .route("/api/v1/admin/tasks/{id}/{action}", post(act))
        .route(
            "/api/v1/admin/subtasks/{id}/cancel",
            post(cancel_subtask_as_operator),
        )
        .route(
            "/api/v1/admin/groups/{id}/coordinators",
            put(set_coordinators),
        )
        .route(
            "/api/v1/admin/agents/{id}/capabilities",
            put(set_capabilities),
        )
        .route("/api/v1/tasks", get(mine))
        .route("/api/v1/tasks/{id}", get(get_task))
        .route("/api/v1/tasks/{id}/subtasks", post(create_subtask))
        .route("/api/v1/tasks/{id}/submit", post(submit))
        .route("/api/v1/tasks/{id}/integration", get(integration))
        .route("/api/v1/subtasks/{id}/hand-off", post(hand_off))
        .route("/api/v1/subtasks/{id}/pushed", post(pushed))
        .route("/api/v1/subtasks/{id}", get(subtask))
        .route("/api/v1/subtasks/{id}/progress", post(progress))
        .route("/api/v1/subtasks/{id}/complete", post(complete))
        .route("/api/v1/subtasks/{id}/assign", post(assign))
        .route("/api/v1/subtasks/{id}/cancel", post(cancel_subtask))
        .layer(DefaultBodyLimit::max(MAX_BODY))
}

fn error(status: StatusCode, msg: impl std::fmt::Display) -> Response {
    (status, Json(json!({ "error": msg.to_string() }))).into_response()
}

fn tasks_error(e: &TasksError) -> Response {
    match e {
        TasksError::Task(TaskError::Invalid(_)) => error(StatusCode::BAD_REQUEST, e),
        TasksError::Task(TaskError::Forbidden(_)) => error(StatusCode::FORBIDDEN, e),
        TasksError::Task(TaskError::NotFound(_)) | TasksError::Store(StoreError::NotFound(_)) => {
            error(StatusCode::NOT_FOUND, e)
        }
        TasksError::Task(TaskError::Conflict(_)) | TasksError::Store(StoreError::Conflict(_)) => {
            error(StatusCode::CONFLICT, e)
        }
        TasksError::Store(_) => {
            tracing::error!("task operation failed: {e}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        }
    }
}

fn reply(result: Result<Value, TasksError>) -> Response {
    match result {
        Ok(v) => Json(v).into_response(),
        Err(e) => tasks_error(&e),
    }
}

fn body<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, Box<Response>> {
    body.map(|Json(b)| b)
        .map_err(|e| Box::new(error(e.status(), e.body_text())))
}

fn agent(state: &PublicState, headers: &HeaderMap) -> Result<AgentIdentity, Box<Response>> {
    caller(state, headers).ok_or_else(|| Box::new(unauthorized()))
}

// ----- administrators -----

/// `GET /api/v1/admin/tasks`: every task, who coordinates each group, what
/// each agent may do, the capability names and the limits.
pub async fn overview(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    reply(state.tasks.overview())
}

/// A new task.
#[derive(Deserialize)]
pub struct CreateTask {
    /// `<ns>:<group>`.
    group: String,
    #[serde(flatten)]
    task: NewTask,
}

/// `POST /api/v1/admin/tasks`: writes a task for a group.
pub async fn create(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    input: Result<Json<CreateTask>, JsonRejection>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(by) => by,
        Err(e) => return admin_error(&e),
    };
    let input = match body(input) {
        Ok(i) => i,
        Err(r) => return *r,
    };
    match state
        .tasks
        .create(&by.username, &input.group, &input.task)
        .await
    {
        Ok(task) => (StatusCode::CREATED, Json(json!({ "id": task.id }))).into_response(),
        Err(e) => tasks_error(&e),
    }
}

/// An optional note.
#[derive(Deserialize, Default)]
pub struct WithNote {
    #[serde(default)]
    note: String,
}

/// `POST /api/v1/admin/tasks/{id}/{action}` (`pause`, `resume`, `close`,
/// `reopen`, `cancel`) with an optional `{"note": ...}`; reopening needs one.
pub async fn act(
    State(state): State<Arc<PublicState>>,
    Path((id, action)): Path<(String, String)>,
    headers: HeaderMap,
    input: Result<Json<WithNote>, JsonRejection>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(by) => by,
        Err(e) => return admin_error(&e),
    };
    let Ok(action) = serde_json::from_value::<OperatorAction>(json!(action)) else {
        return error(StatusCode::NOT_FOUND, format!("no action `{action}`"));
    };
    // A body is optional; a malformed one is an error.
    let note = match input {
        Ok(Json(n)) => n.note,
        Err(JsonRejection::MissingJsonContentType(_)) => String::new(),
        Err(e) => return error(e.status(), e.body_text()),
    };
    match state.tasks.act(&by.username, &id, action, &note).await {
        Ok(task) => Json(json!({ "id": task.id, "state": task.state })).into_response(),
        Err(e) => tasks_error(&e),
    }
}

/// A reason.
#[derive(Deserialize)]
pub struct WithReason {
    reason: String,
}

/// `POST /api/v1/admin/subtasks/{id}/cancel` with `{"reason": ...}`.
pub async fn cancel_subtask_as_operator(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    input: Result<Json<WithReason>, JsonRejection>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(by) => by,
        Err(e) => return admin_error(&e),
    };
    let input = match body(input) {
        Ok(i) => i,
        Err(r) => return *r,
    };
    match state
        .tasks
        .cancel_subtask_as_operator(&by.username, &id, &input.reason)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => tasks_error(&e),
    }
}

/// `PUT /api/v1/admin/groups/{id}/coordinators` with `{"coordinator":
/// "lead", "substitute": "backup"}` (either may be null).
pub async fn set_coordinators(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    input: Result<Json<Coordinators>, JsonRejection>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(by) => by,
        Err(e) => return admin_error(&e),
    };
    let input = match body(input) {
        Ok(i) => i,
        Err(r) => return *r,
    };
    match state
        .tasks
        .set_coordinators(&by.username, &id, &input)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => tasks_error(&e),
    }
}

/// Capabilities of an agent.
#[derive(Deserialize)]
pub struct CapabilityList {
    capabilities: Vec<String>,
}

/// `PUT /api/v1/admin/agents/{id}/capabilities` with `{"capabilities":
/// ["push"]}`.
pub async fn set_capabilities(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    input: Result<Json<CapabilityList>, JsonRejection>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(by) => by,
        Err(e) => return admin_error(&e),
    };
    let input = match body(input) {
        Ok(i) => i,
        Err(r) => return *r,
    };
    reply(
        state
            .tasks
            .set_capabilities(&by.username, &id, &input.capabilities)
            .map(|list| json!({ "capabilities": list })),
    )
}

// ----- agents -----

/// `GET /api/v1/tasks`: the tasks of the caller's groups.
pub async fn mine(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    match agent(&state, &headers) {
        Ok(me) => reply(state.tasks.list_for(&me)),
        Err(r) => *r,
    }
}

/// `GET /api/v1/tasks/{id}`.
pub async fn get_task(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match agent(&state, &headers) {
        Ok(me) => reply(state.tasks.get_for(&me, &id)),
        Err(r) => *r,
    }
}

/// `GET /api/v1/subtasks/{id}`.
pub async fn subtask(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match agent(&state, &headers) {
        Ok(me) => reply(state.tasks.subtask_for(&me, &id)),
        Err(r) => *r,
    }
}

/// `POST /api/v1/tasks/{id}/subtasks` (the coordinator) with `{"title",
/// "description", "requires"}`. Answers `{"id": ...}`.
pub async fn create_subtask(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    input: Result<Json<NewSubtask>, JsonRejection>,
) -> Response {
    let (me, input) = match (agent(&state, &headers), body(input)) {
        (Ok(me), Ok(input)) => (me, input),
        (Err(r), _) | (_, Err(r)) => return *r,
    };
    match state.tasks.create_subtask(&me, &id, &input).await {
        Ok(sub) => (StatusCode::CREATED, Json(json!({ "id": sub }))).into_response(),
        Err(e) => tasks_error(&e),
    }
}

/// A summary.
#[derive(Deserialize)]
pub struct WithSummary {
    summary: String,
}

/// `POST /api/v1/tasks/{id}/submit` (the coordinator) with `{"summary"}`.
pub async fn submit(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    input: Result<Json<WithSummary>, JsonRejection>,
) -> Response {
    let (me, input) = match (agent(&state, &headers), body(input)) {
        (Ok(me), Ok(input)) => (me, input),
        (Err(r), _) | (_, Err(r)) => return *r,
    };
    match state.tasks.submit(&me, &id, &input.summary).await {
        Ok(()) => Json(json!({ "id": id, "state": "review" })).into_response(),
        Err(e) => tasks_error(&e),
    }
}

/// A note that is required, and where the work is.
#[derive(Deserialize)]
pub struct Progress {
    note: String,
    #[serde(default)]
    workspace: Option<WorkspaceInput>,
}

/// The owner's summary and its work.
#[derive(Deserialize)]
pub struct Complete {
    summary: String,
    #[serde(default)]
    workspace: Option<WorkspaceInput>,
    #[serde(default)]
    bundle: Option<BundleInput>,
}

/// The owner's note and its work so far.
#[derive(Deserialize)]
pub struct HandOff {
    note: String,
    #[serde(default)]
    bundle: Option<BundleInput>,
}

/// What the integration pushed, and the operator's approval of it.
#[derive(Deserialize)]
pub struct Pushed {
    commit: String,
    approval: String,
}

/// `POST /api/v1/subtasks/{id}/progress` (the owner) with `{"note"}`.
pub async fn progress(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    input: Result<Json<Progress>, JsonRejection>,
) -> Response {
    let (me, input) = match (agent(&state, &headers), body(input)) {
        (Ok(me), Ok(input)) => (me, input),
        (Err(r), _) | (_, Err(r)) => return *r,
    };
    match state
        .tasks
        .progress(&me, &id, &input.note, input.workspace.as_ref())
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => tasks_error(&e),
    }
}

/// `POST /api/v1/subtasks/{id}/complete` (the owner) with `{"summary"}`.
pub async fn complete(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    input: Result<Json<Complete>, JsonRejection>,
) -> Response {
    let (me, input) = match (agent(&state, &headers), body(input)) {
        (Ok(me), Ok(input)) => (me, input),
        (Err(r), _) | (_, Err(r)) => return *r,
    };
    match state
        .tasks
        .complete(
            &me,
            &id,
            &input.summary,
            input.workspace.as_ref(),
            input.bundle.as_ref(),
        )
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => tasks_error(&e),
    }
}

/// `POST /api/v1/subtasks/{id}/hand-off` (the owner) with `{"note",
/// "bundle"}`.
pub async fn hand_off(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    input: Result<Json<HandOff>, JsonRejection>,
) -> Response {
    let (me, input) = match (agent(&state, &headers), body(input)) {
        (Ok(me), Ok(input)) => (me, input),
        (Err(r), _) | (_, Err(r)) => return *r,
    };
    match state
        .tasks
        .hand_off(&me, &id, &input.note, input.bundle.as_ref())
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => tasks_error(&e),
    }
}

/// `GET /api/v1/tasks/{id}/integration`: where the integration pushes.
pub async fn integration(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match agent(&state, &headers) {
        Ok(me) => reply(state.tasks.integration_for(&me, &id)),
        Err(r) => *r,
    }
}

/// `POST /api/v1/subtasks/{id}/pushed` with `{"commit", "approval"}`.
pub async fn pushed(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    input: Result<Json<Pushed>, JsonRejection>,
) -> Response {
    let (me, input) = match (agent(&state, &headers), body(input)) {
        (Ok(me), Ok(input)) => (me, input),
        (Err(r), _) | (_, Err(r)) => return *r,
    };
    match state
        .tasks
        .pushed(&me, &id, &input.commit, &input.approval)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => tasks_error(&e),
    }
}

/// Who gets a subtask.
#[derive(Deserialize)]
pub struct Assign {
    to: String,
}

/// `POST /api/v1/subtasks/{id}/assign` (the coordinator) with `{"to"}`, an
/// agent id or alias. Answers `{"owner": ...}`.
pub async fn assign(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    input: Result<Json<Assign>, JsonRejection>,
) -> Response {
    let (me, input) = match (agent(&state, &headers), body(input)) {
        (Ok(me), Ok(input)) => (me, input),
        (Err(r), _) | (_, Err(r)) => return *r,
    };
    reply(
        state
            .tasks
            .assign(&me, &id, &input.to)
            .await
            .map(|owner| json!({ "id": id, "owner": owner })),
    )
}

/// `POST /api/v1/subtasks/{id}/cancel` (the coordinator) with `{"reason"}`.
pub async fn cancel_subtask(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    input: Result<Json<WithReason>, JsonRejection>,
) -> Response {
    let (me, input) = match (agent(&state, &headers), body(input)) {
        (Ok(me), Ok(input)) => (me, input),
        (Err(r), _) | (_, Err(r)) => return *r,
    };
    match state.tasks.cancel_subtask(&me, &id, &input.reason).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => tasks_error(&e),
    }
}
