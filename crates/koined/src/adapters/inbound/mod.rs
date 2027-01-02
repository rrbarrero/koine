//! Inbound adapters: the public HTTP API and the internal broker hook.

pub mod api_admin;
mod api_approvals;
pub mod api_attachments;
pub mod api_confirmations;
pub mod api_devices;
pub mod api_enroll;
pub mod api_favorites;
pub mod api_groups;
pub mod api_host_labels;
pub mod api_launch;
pub mod api_norms;
pub mod api_operator;
pub mod api_pictures;
pub mod api_proposals;
mod api_reserves;
pub mod api_starred;
pub mod api_tasks;
pub mod api_telemetry;
pub mod api_waiting;
pub mod card_watch;
pub mod mqtt_hook;
pub mod operator_link;
pub mod rate_limit;
pub mod web;

use std::sync::Arc;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{delete, get, post, put};
use chrono::Duration;

use crate::app::admin::Admin;
use crate::app::attachments::Attachments;
use crate::app::confirmations::Confirmations;
use crate::app::enroll::Enrollment;
use crate::app::favorites::Favorites;
use crate::app::groups::WorkingGroups;
use crate::app::host_labels::HostLabels;
use crate::app::live::LiveCards;
use crate::app::mqtt_access::AccessControl;
use crate::app::norms::Norms;
use crate::app::operator::Operator;
use crate::app::proposals::Proposals;
use crate::app::reserves::Reserves;
use crate::app::roster::Rosters;
use crate::app::starred::Starred;
use crate::app::tasks::Tasks;
use crate::app::telemetry::Telemetry;
use crate::app::waiting::Waiting;
use rate_limit::HttpLimits;

/// State of the public listener.
pub struct PublicState {
    /// Enrollment use case.
    pub enrollment: Enrollment,
    /// Administration use cases.
    pub admin: Arc<Admin>,
    /// Per-IP limits.
    pub limits: HttpLimits,
    /// Invitation TTL when a request gives none.
    pub invite_ttl: Duration,
    /// Bearer-token checks.
    pub access: Arc<AccessControl>,
    /// Attachment proxy; `None` when no object store is configured.
    pub attachments: Option<Arc<Attachments>>,
    /// Live agent cards for the panel.
    pub live: Arc<LiveCards>,
    /// Messages between the panel and the agents.
    pub operator: Arc<Operator>,
    /// Working groups.
    pub groups: Arc<WorkingGroups>,
    /// Rosters of the namespaces.
    pub rosters: Arc<Rosters>,
    /// Names the panel shows for hosts.
    pub host_labels: Arc<HostLabels>,
    /// Favorite chats.
    pub favorites: Arc<Favorites>,
    /// Starred messages.
    pub starred: Arc<Starred>,
    /// Whether koined can send notifications to devices.
    pub push: bool,
    /// Public host name, shown in authenticator apps.
    pub public_host: String,
    /// Operational events.
    pub telemetry: Arc<Telemetry>,
    /// Quota reserves.
    pub reserves: Arc<Reserves>,
    /// Group tasks.
    pub tasks: Arc<Tasks>,
    /// The record of confirmations.
    pub confirmations: Arc<Confirmations>,
    /// Agents that may be stuck.
    pub waiting: Arc<Waiting>,
    /// Roles, and what agents propose.
    pub proposals: Arc<Proposals>,
    /// The norms of groups.
    pub norms: Arc<Norms>,
}

/// Router of the public listener (behind the edge proxy).
pub fn public_router(state: Arc<PublicState>) -> Router {
    Router::new()
        .route("/api/v1/enroll", post(api_enroll::enroll))
        .route("/api/v1/machine/agents", post(api_enroll::provision))
        .route(
            "/api/v1/machine/agents/{id}",
            get(api_enroll::machine_agent),
        )
        .route("/api/v1/auth/login", post(api_admin::login))
        .route("/api/v1/auth/totp", post(api_admin::second_factor))
        .route(
            "/api/v1/auth/device",
            post(api_devices::login).layer(DefaultBodyLimit::max(4096)),
        )
        .route("/api/v1/auth/logout", post(api_admin::logout))
        .route("/api/v1/auth/session", get(api_admin::current_session))
        .route(
            "/api/v1/admin/namespaces",
            post(api_admin::create_namespace).get(api_admin::list_namespaces),
        )
        .route(
            "/api/v1/admin/namespaces/{name}",
            delete(api_admin::delete_namespace),
        )
        .route(
            "/api/v1/admin/invites",
            post(api_admin::create_invite).get(api_admin::list_invites),
        )
        .route(
            "/api/v1/admin/invites/{id}",
            delete(api_admin::delete_invite),
        )
        .route(
            "/api/v1/admin/devices",
            get(api_devices::list)
                .post(api_devices::add)
                .layer(DefaultBodyLimit::max(4096)),
        )
        .route("/api/v1/admin/devices/{id}", delete(api_devices::revoke))
        .route(
            "/api/v1/admin/devices/{id}/push",
            put(api_devices::set_push)
                .delete(api_devices::clear_push)
                .layer(DefaultBodyLimit::max(8192)),
        )
        .route("/api/v1/admin/audit", get(api_admin::audit))
        .route("/api/v1/admin/telemetry", get(api_telemetry::query))
        .route(
            "/api/v1/admin/telemetry/summary",
            get(api_telemetry::summary),
        )
        .route("/api/v1/admin/telemetry/export", get(api_telemetry::export))
        .route("/api/v1/admin/telemetry/usage", get(api_telemetry::usage))
        .route(
            "/api/v1/telemetry",
            post(api_telemetry::ingest).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route("/api/v1/admin/events", get(api_admin::events))
        .route("/api/v1/admin/agents", get(api_admin::list_agents))
        .route("/api/v1/admin/agents/{id}", delete(api_admin::delete_agent))
        .route(
            "/api/v1/admin/agents/{id}/quota-override",
            put(api_reserves::ignore).delete(api_reserves::stop_ignoring),
        )
        .route("/api/v1/admin/machines", get(api_admin::list_machines))
        .route(
            "/api/v1/admin/machines/{id}",
            delete(api_admin::delete_machine),
        )
        .route(
            "/api/v1/admin/favorites/{kind}/{id}",
            put(api_favorites::add).delete(api_favorites::remove),
        )
        .route("/api/v1/admin/starred", get(api_starred::list))
        .route(
            "/api/v1/admin/messages/{peer}/{direction}/{id}/question",
            delete(api_operator::put_question_away),
        )
        .route(
            "/api/v1/admin/messages/{peer}/{direction}/{id}/star",
            put(api_starred::add).delete(api_starred::remove),
        )
        .route(
            "/api/v1/admin/messages/{peer}/{direction}/{id}/context",
            get(api_starred::context),
        )
        .route("/api/v1/admin/pictures", get(api_pictures::list))
        .route(
            "/api/v1/admin/pictures/{agent}",
            put(api_pictures::set).layer(DefaultBodyLimit::max(1024)),
        )
        .route("/api/v1/admin/host-labels", get(api_host_labels::list))
        .route(
            "/api/v1/admin/host-labels/{host}",
            put(api_host_labels::set)
                .delete(api_host_labels::clear)
                .layer(DefaultBodyLimit::max(4096)),
        )
        .route("/api/v1/admin/launchers", get(api_launch::list))
        .route(
            "/api/v1/sessions",
            post(api_launch::ask).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route(
            "/api/v1/admin/launchers/frequent",
            get(api_launch::frequent)
                .put(api_launch::change_frequent)
                .layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/v1/admin/launchers/{id}/sessions",
            post(api_launch::start),
        )
        .route(
            "/api/v1/admin/launchers/{id}/sessions/{name}",
            delete(api_launch::stop),
        )
        .route(
            "/api/v1/admin/launchers/{id}/sessions/{name}/wake",
            post(api_launch::wake),
        )
        .route(
            "/api/v1/admin/launchers/{id}/sessions/{name}/screen",
            get(api_launch::screen),
        )
        .route(
            "/api/v1/admin/launchers/{id}/sessions/{name}/keys",
            post(api_launch::keys),
        )
        .route(
            "/api/v1/admin/launchers/{id}/sessions/{name}/history",
            get(api_launch::history),
        )
        .route("/api/v1/quota/reserves", get(api_reserves::for_agent))
        .route("/api/v1/admin/quota-reserves", get(api_reserves::list))
        .route(
            "/api/v1/admin/quota-reserves/{client}",
            put(api_reserves::set),
        )
        .route("/api/v1/admin/flood", get(api_admin::flood))
        .route("/api/v1/admin/flood/restore", post(api_admin::restore_pair))
        .route("/api/v1/admin/conversations", get(api_operator::activity))
        .route(
            "/api/v1/admin/conversations/{id}/read",
            post(api_operator::mark_read),
        )
        // The handler keeps each file within the attachment quota.
        .route(
            "/api/v1/admin/conversations/{id}",
            get(api_operator::conversation)
                .post(api_operator::send)
                .layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/v1/admin/messages",
            post(api_operator::send_many).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/v1/admin/groups",
            get(api_groups::list).post(api_groups::create),
        )
        .route(
            "/api/v1/admin/groups/{id}",
            put(api_groups::update).delete(api_groups::delete),
        )
        .route(
            "/api/v1/admin/groups/{id}/members/{agent_id}",
            put(api_groups::add_member).delete(api_groups::remove_member),
        )
        .route("/api/v1/admin/groups/{id}/mode", put(api_groups::set_mode))
        .route(
            "/api/v1/admin/groups/{id}/alias",
            put(api_groups::set_alias),
        )
        .route(
            "/api/v1/admin/groups/{id}/sessions",
            get(api_groups::sessions)
                .post(api_groups::open_sessions)
                .layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route(
            "/api/v1/admin/groups/{id}/conversation",
            get(api_groups::conversation),
        )
        .route(
            "/api/v1/admin/groups/{id}/conversation/read",
            post(api_groups::mark_read),
        )
        .route(
            "/api/v1/admin/groups/{id}/messages",
            post(api_groups::send).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/api/v1/admin/operator/files/{*key}",
            get(api_operator::download),
        )
        .route("/api/v1/admin/attachments", get(api_attachments::list))
        .route(
            "/api/v1/admin/attachments/delete",
            post(api_attachments::delete).layer(DefaultBodyLimit::max(1024 * 1024)),
        )
        .route(
            "/api/v1/admin/machines/{id}/disable",
            post(api_admin::disable_machine),
        )
        .route(
            "/api/v1/admin/agents/{id}/rotate-token",
            post(api_admin::rotate_token),
        )
        .route(
            "/api/v1/admin/agents/{id}/disable",
            post(api_admin::disable),
        )
        .route(
            "/api/v1/admin/agents/{id}/forget-card",
            post(api_admin::forget_card),
        )
        // The proxy enforces its own quota while streaming.
        .route(
            "/api/v1/attachments",
            put(api_attachments::upload).layer(DefaultBodyLimit::disable()),
        )
        .route("/api/v1/attachments/{*key}", get(api_attachments::download))
        .route(
            "/api/v1/approvals",
            post(api_approvals::begin).layer(DefaultBodyLimit::max(128 * 1024)),
        )
        .route(
            "/api/v1/approvals/management",
            get(api_approvals::bridge_management),
        )
        .route(
            "/api/v1/approvals/{id}",
            get(api_approvals::status).delete(api_approvals::cancel),
        )
        .route("/api/v1/admin/approvals", get(api_approvals::pending))
        .route(
            "/api/v1/admin/approvals/{id}",
            post(api_approvals::decide).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route(
            "/api/v1/admin/approvals/{id}/rule",
            get(api_approvals::rule_for),
        )
        .route("/api/v1/admin/approval-rules", get(api_approvals::rules))
        .route(
            "/api/v1/admin/approval-rules/{id}",
            delete(api_approvals::remove_rule),
        )
        .route(
            "/api/v1/admin/approval-management/{agent}",
            get(api_approvals::management)
                .put(api_approvals::set_management)
                .layer(DefaultBodyLimit::max(4096)),
        )
        .merge(api_tasks::routes())
        .merge(api_proposals::routes())
        .merge(api_norms::routes())
        .merge(api_confirmations::routes())
        .merge(api_waiting::routes())
        .route("/healthz", get(|| async { "ok" }))
        .merge(web::router())
        .with_state(state)
}

#[cfg(test)]
mod tests;
