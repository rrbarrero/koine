//! Agent and administrator endpoints for Antigravity tool approvals.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use koine_protocol::approval::{ApprovalMessage, SignedApproval};
use koine_protocol::{AgentIdentity, MessageId};
use serde::Deserialize;
use serde_json::json;

use super::PublicState;
use super::api_admin::{admin_error, session};
use super::api_attachments::{caller, unauthorized};
use super::api_operator::{error, operator_error};
use crate::app::confirmations::FOLLOWS;
use crate::app::confirmations::unanswered::denial_text;
use crate::app::operator::OperatorError;
use crate::app::operator::Read;
use crate::domain::approval::ApprovalStatus;
use crate::domain::confirmation::Confirmation;
use crate::ports::StoreError;

fn no_store(body: impl IntoResponse) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], body).into_response()
}

/// Accepts a signed request from an enrolled bridge when this scope is managed.
pub async fn begin(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
    Json(signed): Json<SignedApproval>,
) -> Response {
    let Some(agent) = caller(&state, &headers) else {
        return unauthorized();
    };
    if let Err(retry_after) = state.limits.take_approval(&agent) {
        return no_store((
            [(header::RETRY_AFTER, retry_after.to_string())],
            error(StatusCode::TOO_MANY_REQUESTS, "tool approval rate limit"),
        ));
    }
    match state.operator.begin_approval(&agent, &signed) {
        Ok(begun) if begun.kept => {
            if let ApprovalMessage::Request(request) = &signed.message {
                state.confirmations.requested(request);
                if let Some(by) = &begun.approved_by {
                    state.confirmations.decided(&request.id, true, by, None);
                }
            }
            no_store(StatusCode::ACCEPTED)
        }
        Ok(_) => no_store(StatusCode::NO_CONTENT),
        Err(e) => operator_error(&e),
    }
}

/// Returns the decision only to the requesting bridge while its request is live.
pub async fn status(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<MessageId>,
    headers: HeaderMap,
) -> Response {
    let Some(agent) = caller(&state, &headers) else {
        return unauthorized();
    };
    match state.operator.approval_status(&agent, &id) {
        Ok(ApprovalStatus::Pending) => no_store(StatusCode::NO_CONTENT),
        Ok(ApprovalStatus::Unavailable) => no_store(StatusCode::NOT_FOUND),
        Ok(ApprovalStatus::Decided(signed)) => no_store(Json(signed)),
        Err(e) => operator_error(&e),
    }
}

/// Withdraws the bridge's own open request. Always 204 for an authenticated
/// agent, so it is idempotent and says nothing about other ids.
pub async fn cancel(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<MessageId>,
    headers: HeaderMap,
) -> Response {
    let Some(agent) = caller(&state, &headers) else {
        return unauthorized();
    };
    if let Err(retry_after) = state.limits.take_approval(&agent) {
        return no_store((
            [(header::RETRY_AFTER, retry_after.to_string())],
            error(StatusCode::TOO_MANY_REQUESTS, "tool approval rate limit"),
        ));
    }
    match state.operator.cancel_approval(&agent, &id) {
        Ok(cancelled) => {
            if cancelled {
                state.confirmations.withdrawn(&id);
            }
            no_store(StatusCode::NO_CONTENT)
        }
        Err(e) => operator_error(&e),
    }
}

/// Supplies the authenticated bridge with the current management settings.
pub async fn bridge_management(
    State(state): State<Arc<PublicState>>,
    headers: HeaderMap,
) -> Response {
    let Some(agent) = caller(&state, &headers) else {
        return unauthorized();
    };
    match state.operator.approval_management(&agent) {
        Ok(policy) => {
            // Bridges ask only with a confirmation at hand. If none comes
            // from an agent nobody manages, it stayed in its client.
            if !policy.managed {
                let asked = state.confirmations.now();
                let confirmations = state.confirmations.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(FOLLOWS).await;
                    confirmations.nothing_followed(&agent, asked);
                });
            }
            no_store(Json(policy))
        }
        Err(e) => operator_error(&e),
    }
}

/// Lists live approvals for the panel.
pub async fn pending(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    match state.operator.pending_approvals() {
        Ok(pending) => no_store(Json(pending)),
        Err(e) => operator_error(&e),
    }
}

/// Input for one administrator decision.
#[derive(Deserialize)]
pub struct Decision {
    approved: bool,
    reason: Option<String>,
    /// The whole `detail` was on screen.
    #[serde(default)]
    whole: bool,
    /// The answer to each question, by the question.
    #[serde(default)]
    answers: BTreeMap<String, String>,
    /// Approve also, from now on, the agent's commands that start like this,
    /// or this same whole command.
    #[serde(default)]
    always: Option<String>,
}

/// Query of `GET /api/v1/admin/approvals/{id}/rule`.
#[derive(Deserialize)]
pub struct RuleQuery {
    prefix: Option<String>,
}

/// `GET /api/v1/admin/approvals/{id}/rule`: the rule to offer to approve
/// always, or with `?prefix=`, the one that text makes.
pub async fn rule_for(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<MessageId>,
    Query(query): Query<RuleQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    match state.operator.allow_rule_for(&id, query.prefix.as_deref()) {
        Ok(Some(Ok(cover))) => no_store(Json(
            json!({ "fits": true, "prefix": cover.prefix, "exact": cover.exact }),
        )),
        Ok(Some(Err(why))) => no_store(Json(
            json!({ "fits": false, "why": why, "text": why.to_string() }),
        )),
        Ok(None) => error(StatusCode::NOT_FOUND, "approval is no longer pending"),
        Err(e) => operator_error(&e),
    }
}

/// `GET /api/v1/admin/approval-rules`: the commands approved beforehand.
pub async fn rules(State(state): State<Arc<PublicState>>, headers: HeaderMap) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    match state.operator.allow_rules() {
        Ok(rules) => no_store(Json(rules)),
        Err(e) => operator_error(&e),
    }
}

/// `DELETE /api/v1/admin/approval-rules/{id}`: asks for them again.
pub async fn remove_rule(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> Response {
    let actor = match session(&state, &headers, true).await {
        Ok(s) => s.username,
        Err(e) => return admin_error(&e),
    };
    match state.operator.remove_allow_rule(&actor, id) {
        Ok(true) => no_store(StatusCode::NO_CONTENT),
        Ok(false) => error(StatusCode::NOT_FOUND, "no such rule"),
        Err(e) => operator_error(&e),
    }
}

/// Decides a pending request once, using the administrator's CSRF-protected session.
pub async fn decide(
    State(state): State<Arc<PublicState>>,
    Path(id): Path<MessageId>,
    headers: HeaderMap,
    Json(input): Json<Decision>,
) -> Response {
    let actor = match session(&state, &headers, true).await {
        Ok(s) => s.username,
        Err(e) => return admin_error(&e),
    };
    if let Some(prefix) = &input.always {
        if !input.approved {
            return error(StatusCode::BAD_REQUEST, "`always` goes with approving");
        }
        return match state.operator.approve_always(&actor, &id, prefix) {
            Ok(Some(others)) => {
                state.confirmations.decided(&id, true, &actor, None);
                for (id, by) in &others {
                    state.confirmations.decided(id, true, by, None);
                }
                no_store(StatusCode::NO_CONTENT)
            }
            Ok(None) => error(StatusCode::CONFLICT, "approval is no longer pending"),
            Err(e) => operator_error(&e),
        };
    }
    match state.operator.decide_approval(
        &actor,
        &id,
        input.approved,
        input.reason.clone(),
        Read {
            whole: input.whole,
            answers: input.answers,
        },
    ) {
        Ok(true) => {
            let owed =
                state
                    .confirmations
                    .decided(&id, input.approved, &actor, input.reason.as_deref());
            let reason = input.reason.as_deref();
            let open = state
                .operator
                .open_decided(&actor, &id, input.approved, reason);
            open.await;
            if let Some(c) = owed {
                let reason = input.reason.as_deref().unwrap_or_default();
                write_reason(&state, &actor, &c, reason).await;
            }
            no_store(StatusCode::NO_CONTENT)
        }
        Ok(false) => error(StatusCode::CONFLICT, "approval is no longer pending"),
        Err(e) => operator_error(&e),
    }
}

/// Writes to the agent why the operator said No: a prompt in a terminal
/// hears only the No.
pub(super) async fn write_reason(state: &PublicState, by: &str, c: &Confirmation, reason: &str) {
    let text = denial_text(c, reason);
    if let Err(e) = state.operator.send(by, &c.agent, text, Vec::new()).await {
        tracing::warn!("the reason of a denial did not reach the agent: {e}");
    }
}

/// Reads the scope the operator configured for this agent.
pub async fn management(
    State(state): State<Arc<PublicState>>,
    Path(agent): Path<AgentIdentity>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = session(&state, &headers, false).await {
        return admin_error(&e);
    }
    match state.operator.approval_management(&agent) {
        Ok(policy) => no_store(Json(policy)),
        Err(e) => operator_error(&e),
    }
}

/// Input for a management update. An absent conversation means the whole agent.
#[derive(Deserialize)]
pub struct Management {
    managed: bool,
    conversation: Option<String>,
}

/// Changes management for one conversation or the whole agent.
pub async fn set_management(
    State(state): State<Arc<PublicState>>,
    Path(agent): Path<AgentIdentity>,
    headers: HeaderMap,
    Json(input): Json<Management>,
) -> Response {
    let actor = match session(&state, &headers, true).await {
        Ok(s) => s.username,
        Err(e) => return admin_error(&e),
    };
    // Turning it off gives what was open back to its client.
    let open: Vec<MessageId> = if input.managed {
        Vec::new()
    } else {
        let all = state.operator.pending_approvals().unwrap_or_default();
        let conversation = input.conversation.as_deref();
        all.into_iter()
            .filter(|r| {
                r.agent == agent && conversation.is_none_or(|c| r.conversation.as_str() == c)
            })
            .map(|r| r.id)
            .collect()
    };
    match state
        .operator
        .set_approval_management(&actor, &agent, input.conversation.as_deref(), input.managed)
        .await
    {
        Ok(()) => {
            state
                .confirmations
                .management_changed(&agent, input.conversation.as_deref());
            open.iter().for_each(|id| state.confirmations.withdrawn(id));
            no_store(StatusCode::NO_CONTENT)
        }
        Err(e @ OperatorError::Store(StoreError::Conflict(_))) => error(StatusCode::CONFLICT, e),
        Err(e) => operator_error(&e),
    }
}
