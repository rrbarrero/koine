//! The picture of each agent, for the panel and the app.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use koine_protocol::AgentIdentity;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::PublicState;
use super::api_admin::{admin_error, session};
use super::api_operator::{error, operator_error};
use crate::domain::picture::{WORDS, parse};

/// `GET /api/v1/admin/pictures`: `words`, the picture of each word koine
/// names agents with, and `chosen`, those an administrator chose, by agent.
pub async fn list(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    match state.operator.pictures() {
        Ok(chosen) => {
            let words: Map<String, Value> = WORDS
                .iter()
                .map(|(word, emoji)| ((*word).to_owned(), json!(emoji)))
                .collect();
            let chosen: Map<String, Value> = chosen
                .into_iter()
                .map(|p| (p.agent.to_string(), json!(p.emoji)))
                .collect();
            Json(json!({ "words": words, "chosen": chosen })).into_response()
        }
        Err(e) => operator_error(&e.into()),
    }
}

/// Body of `PUT /api/v1/admin/pictures/{agent}`.
#[derive(Deserialize)]
pub struct Choice {
    /// `null` or empty: its own.
    emoji: Option<String>,
}

/// `PUT /api/v1/admin/pictures/{agent}`: chooses it, or leaves the agent
/// its own.
pub async fn set(
    State(state): State<Arc<PublicState>>,
    Path(agent): Path<AgentIdentity>,
    headers: HeaderMap,
    Json(choice): Json<Choice>,
) -> Response {
    let by = match session(&state, &headers, true).await {
        Ok(s) => s,
        Err(e) => return admin_error(&e),
    };
    let text = choice.emoji.as_deref().map(str::trim);
    let emoji = match text.filter(|t| !t.is_empty()) {
        None => None,
        Some(text) => match parse(text) {
            Some(emoji) => Some(emoji),
            None => return error(StatusCode::BAD_REQUEST, "a picture is one emoji"),
        },
    };
    match state.operator.set_picture(&by.username, &agent, emoji) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => operator_error(&e.into()),
    }
}
