//! Admin API for the operator's favorite chats. Same session and CSRF rules
//! as the rest of the Admin API.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::PublicState;
use super::api_admin::{admin_error, session};
use super::api_operator::error;
use crate::app::favorites::Favorites;
use crate::domain::favorite::{Favorite, MAX_FAVORITES};
use crate::ports::StoreError;

/// Every favorite as the panel and the app read it:
/// `[{"kind": "agent"|"group", "id": "<namespace>:<name>"}]`.
pub(super) fn listing(favorites: &Favorites) -> Result<Value, StoreError> {
    Ok(favorites
        .list()?
        .iter()
        .map(|f| json!({ "kind": f.kind(), "id": f.to_string() }))
        .collect())
}

/// `PUT /api/v1/admin/favorites/{kind}/{id}`: marks a chat as favorite.
pub async fn add(
    State(state): State<Arc<PublicState>>,
    Path((kind, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    change(&state, &headers, &kind, &id, Favorites::add).await
}

/// `DELETE /api/v1/admin/favorites/{kind}/{id}`: it is no longer one.
pub async fn remove(
    State(state): State<Arc<PublicState>>,
    Path((kind, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    change(&state, &headers, &kind, &id, Favorites::remove).await
}

async fn change(
    state: &PublicState,
    headers: &HeaderMap,
    kind: &str,
    id: &str,
    f: impl FnOnce(&Favorites, &Favorite) -> Result<(), StoreError>,
) -> Response {
    if let Err(e) = session(state, headers, true).await {
        return admin_error(&e);
    }
    let chat = match Favorite::parse(kind, id) {
        Ok(chat) => chat,
        Err(e) => return error(StatusCode::BAD_REQUEST, e),
    };
    match f(&state.favorites, &chat) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e @ StoreError::NotFound(_)) => error(StatusCode::NOT_FOUND, e),
        Err(StoreError::Conflict(_)) => error(
            StatusCode::CONFLICT,
            format!("at most {MAX_FAVORITES} favorites; remove one first"),
        ),
        Err(e) => {
            tracing::error!("favorite operation failed: {e}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        }
    }
}
