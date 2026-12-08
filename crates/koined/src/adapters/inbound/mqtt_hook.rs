//! HTTP backend for mosquitto-go-auth (`http_params_mode json`,
//! `http_response_mode status`): 2xx allows, anything else denies. Served
//! only on the internal listener.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde::Deserialize;

use crate::app::mqtt_access::AccessControl;
use crate::app::roster::CardReads;

/// `POST /internal/mqtt/auth` body.
#[derive(Debug, Deserialize)]
pub struct AuthRequest {
    username: String,
    password: String,
    clientid: String,
}

/// `POST /internal/mqtt/superuser` body.
#[derive(Debug, Deserialize)]
pub struct SuperuserRequest {
    username: String,
}

/// `POST /internal/mqtt/acl` body.
#[derive(Debug, Deserialize)]
pub struct AclRequest {
    username: String,
    clientid: String,
    topic: String,
    acc: i64,
}

async fn auth(State(access): State<Arc<AccessControl>>, Json(r): Json<AuthRequest>) -> StatusCode {
    if access
        .authenticate(&r.username, &r.password, &r.clientid)
        .await
    {
        StatusCode::OK
    } else {
        StatusCode::UNAUTHORIZED
    }
}

async fn superuser(
    State(access): State<Arc<AccessControl>>,
    Json(r): Json<SuperuserRequest>,
) -> StatusCode {
    if access.superuser(&r.username) {
        StatusCode::OK
    } else {
        StatusCode::FORBIDDEN
    }
}

async fn acl(State(access): State<Arc<AccessControl>>, Json(r): Json<AclRequest>) -> StatusCode {
    if access.acl(&r.username, &r.clientid, &r.topic, r.acc).await {
        StatusCode::OK
    } else {
        StatusCode::FORBIDDEN
    }
}

async fn metrics(
    State(access): State<Arc<AccessControl>>,
    Extension(reads): Extension<Arc<CardReads>>,
) -> impl IntoResponse {
    (
        [("content-type", "text/plain; version=0.0.4")],
        format!(
            "# HELP koined_mqtt_auth_requests_total CONNECT authentications asked by the broker.\n\
             # TYPE koined_mqtt_auth_requests_total counter\n\
             koined_mqtt_auth_requests_total {}\n\
             # HELP koined_mqtt_acl_denied_total Topic accesses refused to broker sessions.\n\
             # TYPE koined_mqtt_acl_denied_total counter\n\
             koined_mqtt_acl_denied_total {}\n\
             # HELP koined_mqtt_flood_denied_total Publishes refused by the storm guard.\n\
             # TYPE koined_mqtt_flood_denied_total counter\n\
             koined_mqtt_flood_denied_total {}\n\
             # HELP koined_mqtt_pair_cuts_total Agent pairs cut by the storm guard.\n\
             # TYPE koined_mqtt_pair_cuts_total counter\n\
             koined_mqtt_pair_cuts_total {}\n\
             # HELP koined_telemetry_broker_dropped_total Publish events dropped because their queue was full.\n\
             # TYPE koined_telemetry_broker_dropped_total counter\n\
             koined_telemetry_broker_dropped_total {}\n\
             # HELP koined_card_reads_short_total Wildcard reads of the retained cards that the broker cut short.\n\
             # TYPE koined_card_reads_short_total counter\n\
             koined_card_reads_short_total {}\n\
             # HELP koined_cards_missed_total Cards wildcard reads missed and koined fetched by their own topics.\n\
             # TYPE koined_cards_missed_total counter\n\
             koined_cards_missed_total {}\n",
            access.auth_requests(),
            access.acl_denied(),
            access.flood_denied(),
            access.pair_cuts(),
            access.events_dropped(),
            reads.short(),
            reads.missed()
        ),
    )
}

/// Router of the internal listener.
pub fn router(access: Arc<AccessControl>, reads: Arc<CardReads>) -> Router {
    Router::new()
        .route("/internal/mqtt/auth", post(auth))
        .route("/internal/mqtt/superuser", post(superuser))
        .route("/internal/mqtt/acl", post(acl))
        .route("/metrics", get(metrics).layer(Extension(reads)))
        .route("/healthz", get(|| async { "ok" }))
        .with_state(access)
}
