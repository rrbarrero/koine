//! The FCM adapter against a local stand-in for Google's two endpoints.

use std::sync::Arc;
use std::sync::Mutex as StdMutex;

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};

use super::*;

/// Made for these tests; it opens nothing.
const TEST_KEY: &str = include_str!("test-key.pem");

fn key_json() -> String {
    json!({
        "type": "service_account", "project_id": "koine-test",
        "client_email": "push@example.com", "private_key": TEST_KEY,
    })
    .to_string()
}

fn notice() -> PushNotice {
    PushNotice::approval("req-1", DateTime::<Utc>::UNIX_EPOCH)
}

#[derive(Default)]
struct Google {
    /// Token requests' bodies.
    grants: StdMutex<Vec<String>>,
    /// Sends: project path, bearer and body.
    sends: StdMutex<Vec<(String, String, Value)>>,
    /// Answers to the next sends; then `200`.
    answers: StdMutex<Vec<(u16, Option<&'static str>, Value)>>,
}

async fn google() -> (Arc<Google>, Fcm) {
    async fn grant(State(g): State<Arc<Google>>, body: String) -> Json<Value> {
        let mut grants = g.grants.lock().unwrap();
        grants.push(body);
        Json(json!({"access_token": format!("access-{}", grants.len()), "expires_in": 3600}))
    }
    async fn send(
        State(g): State<Arc<Google>>,
        Path(rest): Path<String>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> Response {
        let bearer = headers["authorization"].to_str().unwrap().to_owned();
        g.sends.lock().unwrap().push((rest, bearer, body));
        let mut answers = g.answers.lock().unwrap();
        if answers.is_empty() {
            return Json(json!({"name": "projects/koine-test/messages/1"})).into_response();
        }
        let (status, after, body) = answers.remove(0);
        let status = StatusCode::from_u16(status).unwrap();
        match after {
            Some(after) => (status, [("retry-after", after)], Json(body)).into_response(),
            None => (status, Json(body)).into_response(),
        }
    }
    let state = Arc::new(Google::default());
    let app = Router::new()
        .route("/token", post(grant))
        .route("/v1/{*rest}", post(send))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let fcm = Fcm::at(&key_json(), &format!("{base}/token"), &base).unwrap();
    (state, fcm)
}

#[tokio::test]
async fn a_notice_carries_its_type_and_id_only_and_reuses_the_access_token() {
    let (google, fcm) = google().await;
    fcm.send("device-token", &notice(), 42).await.unwrap();
    fcm.send(
        "device-token",
        &PushNotice::resolved("req-1", DateTime::UNIX_EPOCH),
        600,
    )
    .await
    .unwrap();
    assert_eq!(google.grants.lock().unwrap().len(), 1);
    let sends = google.sends.lock().unwrap();
    let (path, bearer, body) = &sends[0];
    assert_eq!(path, "projects/koine-test/messages:send");
    assert_eq!(bearer, "Bearer access-1");
    assert_eq!(
        *body,
        json!({"message": {
            "token": "device-token",
            "data": {"v": "1", "type": "approval", "id": "req-1"},
            "android": {"priority": "HIGH", "ttl": "42s"},
        }})
    );
    assert_eq!(sends[1].2["message"]["data"]["type"], "approval_resolved");
    assert_eq!(sends[1].2["message"]["android"]["priority"], "NORMAL");
}

#[tokio::test]
async fn the_token_request_is_signed_by_the_service_account() {
    let (google, fcm) = google().await;
    fcm.send("t", &notice(), 1).await.unwrap();
    let body = google.grants.lock().unwrap()[0].clone();
    let jwt = body
        .strip_prefix("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion=")
        .unwrap();
    let (signed, signature) = jwt.rsplit_once('.').unwrap();
    UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, fcm.key.public().as_ref())
        .verify(
            signed.as_bytes(),
            &URL_SAFE_NO_PAD.decode(signature).unwrap(),
        )
        .unwrap();
    let (header, claims) = signed.split_once('.').unwrap();
    let decode =
        |s: &str| serde_json::from_slice::<Value>(&URL_SAFE_NO_PAD.decode(s).unwrap()).unwrap();
    assert_eq!(decode(header), json!({"alg": "RS256", "typ": "JWT"}));
    let claims = decode(claims);
    assert_eq!(claims["iss"], "push@example.com");
    assert_eq!(claims["scope"], SCOPE);
    assert_eq!(claims["aud"], fcm.token_url.as_str());
    assert_eq!(
        claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap(),
        3600
    );
}

#[tokio::test]
async fn answers_say_whether_to_retry_or_forget_the_device() {
    let (google, fcm) = google().await;
    let error = |status: &str, code: &str| {
        json!({"error": {"status": status, "message": "quotes secret-token", "details": [
            {"@type": "type.googleapis.com/google.firebase.fcm.v1.FcmError", "errorCode": code},
        ]}})
    };
    *google.answers.lock().unwrap() = vec![
        (404, None, error("NOT_FOUND", "UNREGISTERED")),
        (503, Some("7"), error("UNAVAILABLE", "UNAVAILABLE")),
        (429, None, error("RESOURCE_EXHAUSTED", "QUOTA_EXCEEDED")),
        (400, None, error("INVALID_ARGUMENT", "INVALID_ARGUMENT")),
        // A wrong project is not a gone device.
        (404, None, json!({"error": {"status": "NOT_FOUND"}})),
    ];
    let mut got = Vec::new();
    for _ in 0..5 {
        got.push(fcm.send("secret-token", &notice(), 1).await.unwrap_err());
    }
    assert_eq!(got[0], PushError::Unregistered);
    assert!(
        matches!(&got[1], PushError::Retry { after: Some(d), .. } if *d == Duration::from_secs(7))
    );
    assert!(matches!(&got[2], PushError::Retry { after: Some(d), .. } if *d == QUOTA_WAIT));
    assert!(matches!(&got[3], PushError::Refused(_)));
    assert!(matches!(&got[4], PushError::Refused(_)));
    for e in &got {
        assert!(!format!("{e} {e:?}").contains("secret-token"), "{e:?}");
    }
}

#[tokio::test]
async fn a_refused_access_token_is_replaced() {
    let (google, fcm) = google().await;
    google.answers.lock().unwrap().push((
        401,
        None,
        json!({"error": {"status": "UNAUTHENTICATED"}}),
    ));
    assert!(matches!(
        fcm.send("t", &notice(), 1).await,
        Err(PushError::Retry { .. })
    ));
    fcm.send("t", &notice(), 1).await.unwrap();
    assert_eq!(google.sends.lock().unwrap()[1].1, "Bearer access-2");
}

#[test]
fn a_bad_key_file_is_refused_without_quoting_it() {
    let broken = key_json().replace("BEGIN PRIVATE KEY", "BEGIN SOMETHING");
    for bad in [
        "not json, private".to_owned(),
        "{}".into(),
        key_json().replace("koine-test", "../private"),
        broken,
    ] {
        let e = format!("{:#}", Fcm::new(&bad).err().expect("refused"));
        assert!(
            !e.contains("../private") && !e.contains("not json, private"),
            "{e}"
        );
    }
    assert!(Fcm::new(&key_json()).is_ok());
}
