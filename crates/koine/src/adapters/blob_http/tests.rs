//! Tests against a fake `koined` attachment API (axum on loopback).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, put};
use futures_util::StreamExt;
use koine_protocol::{AgentId, MessageId};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::*;

const TOKEN: &str = "koi_0123456789abcdef.secret";

#[derive(Default)]
struct Fake {
    objects: HashMap<String, Vec<u8>>,
    recipients: Vec<Option<String>>,
    groups: Vec<Option<String>>,
    /// Serve this instead of the stored bytes.
    corrupt: bool,
}

type Shared = Arc<Mutex<Fake>>;

fn authorized(headers: &HeaderMap) -> bool {
    headers.get("authorization").and_then(|v| v.to_str().ok()) == Some(&format!("Bearer {TOKEN}"))
}

async fn upload(State(state): State<Shared>, headers: HeaderMap, body: Body) -> impl IntoResponse {
    if !authorized(&headers) {
        return (StatusCode::UNAUTHORIZED, String::new()).into_response();
    }
    let h = |k: &str| {
        headers
            .get(k)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let (msg, name, sha) = (
        h("x-koine-message-id"),
        h("x-koine-filename"),
        h("x-koine-sha256"),
    );
    let declared: u64 = h("x-koine-declared-size")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut stream = body.into_data_stream();
    let mut data = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk: Bytes = chunk.unwrap();
        data.extend_from_slice(&chunk);
    }
    let digest = hex::encode(Sha256::digest(&data));
    if Some(&digest) != sha.as_ref() || data.len() as u64 != declared {
        return (StatusCode::UNPROCESSABLE_ENTITY, "mismatch".to_owned()).into_response();
    }
    let msg = msg.unwrap();
    let name = koine_protocol::FileName::from_header_value(&name.unwrap())
        .unwrap()
        .as_str()
        .to_owned();
    let key = format!("koine/default/me/{msg}/{name}");
    let mut s = state.lock().unwrap();
    s.recipients.push(h("x-koine-recipient"));
    s.groups.push(h("x-koine-group"));
    s.objects.insert(key.clone(), data);
    (
        StatusCode::CREATED,
        axum::Json(json!({"key": key, "name": name, "size": declared, "sha256": digest})),
    )
        .into_response()
}

async fn download(
    State(state): State<Shared>,
    UrlPath(key): UrlPath<String>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let s = state.lock().unwrap();
    match s.objects.get(&key) {
        Some(data) if s.corrupt => {
            let mut bad = data.clone();
            bad[0] ^= 1;
            bad.into_response()
        }
        Some(data) => data.clone().into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn serve() -> (String, Shared) {
    let state: Shared = Shared::default();
    let app = Router::new()
        .route("/api/v1/attachments", put(upload))
        .route("/api/v1/attachments/{*key}", get(download))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), state)
}

fn store(url: &str, token: &str, cache: &Path) -> HttpBlobStore {
    crate::adapters::tls::install_crypto_provider();
    let tls = crate::adapters::tls::client_config(None).unwrap();
    let http = crate::adapters::tls::http_client(&tls, Duration::from_secs(10)).unwrap();
    HttpBlobStore::new(http, url, Secret::new(token.into()), cache.to_path_buf()).unwrap()
}

fn msg(id: &str) -> MessageId {
    MessageId::parse(id).unwrap()
}

#[tokio::test]
async fn large_file_round_trips_with_verified_digest() {
    let (url, state) = serve().await;
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("big.bin");
    let data: Vec<u8> = (0..3 * 1024 * 1024 + 17).map(|i| (i % 251) as u8).collect();
    std::fs::write(&src, &data).unwrap();
    let s = store(&url, TOKEN, &dir.path().join("cache"));
    let bob = AgentId::parse("bob").unwrap();
    let atts = s
        .upload(&msg("m1"), Some(&bob), None, &[src])
        .await
        .unwrap();
    assert_eq!(atts[0].size, data.len() as u64);
    assert_eq!(atts[0].sha256.as_str(), hex::encode(Sha256::digest(&data)));
    assert_eq!(
        state.lock().unwrap().recipients,
        vec![Some("bob".to_owned())]
    );
    let (path, size) = s.fetch(&atts[0], None).await.unwrap();
    assert_eq!(size, data.len() as u64);
    assert!(path.starts_with(dir.path().join("cache")));
    assert_eq!(std::fs::read(&path).unwrap(), data);
}

#[tokio::test]
async fn broadcast_upload_has_no_recipient_header() {
    let (url, state) = serve().await;
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("a.txt");
    std::fs::write(&src, "abc").unwrap();
    store(&url, TOKEN, dir.path())
        .upload(&msg("m2"), None, None, &[src])
        .await
        .unwrap();
    assert_eq!(state.lock().unwrap().recipients, vec![None]);
}

#[tokio::test]
async fn corrupted_download_leaves_no_file() {
    let (url, state) = serve().await;
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("a.txt");
    std::fs::write(&src, "hello world").unwrap();
    let s = store(&url, TOKEN, dir.path());
    let att = s
        .upload(&msg("m3"), None, None, &[src])
        .await
        .unwrap()
        .remove(0);
    state.lock().unwrap().corrupt = true;
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let err = s.fetch(&att, Some(&out)).await.unwrap_err();
    assert!(err.to_string().contains("sha256 mismatch"), "{err}");
    assert_eq!(
        std::fs::read_dir(&out).unwrap().count(),
        0,
        "no partial file left"
    );
}

#[tokio::test]
async fn duplicate_names_and_bad_tokens_are_rejected() {
    let (url, _) = serve().await;
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("x/same.txt"), dir.path().join("y/same.txt"));
    for p in [&a, &b] {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "1").unwrap();
    }
    let err = store(&url, TOKEN, dir.path())
        .upload(&msg("m4"), None, None, &[a.clone(), b])
        .await
        .unwrap_err();
    assert!(err.to_string().contains("duplicate"), "{err}");
    let err = store(&url, "koi_bad.token", dir.path())
        .upload(&msg("m5"), None, None, &[a])
        .await
        .unwrap_err();
    assert!(format!("{err:#}").contains("401"), "{err:#}");
}

#[tokio::test]
async fn non_ascii_file_names_round_trip() {
    let (url, state) = serve().await;
    let dir = tempfile::tempdir().unwrap();
    let s = store(&url, TOKEN, &dir.path().join("cache"));
    for name in ["informe-año.txt", "設計 v2.md"] {
        let src = dir.path().join(name);
        std::fs::write(&src, name).unwrap();
        let att = s
            .upload(&msg("m6"), None, None, &[src])
            .await
            .unwrap()
            .remove(0);
        assert_eq!(att.name.as_str(), name);
        assert!(
            state
                .lock()
                .unwrap()
                .objects
                .contains_key(&format!("koine/default/me/m6/{name}"))
        );
        let (path, _) = s.fetch(&att, None).await.unwrap();
        assert_eq!(path.file_name().unwrap().to_str().unwrap(), name);
        assert_eq!(std::fs::read_to_string(path).unwrap(), name);
    }
}

#[tokio::test]
async fn a_group_upload_names_the_group_only_without_a_recipient() {
    let (url, state) = serve().await;
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("a.txt");
    std::fs::write(&src, "abc").unwrap();
    let group = koine_protocol::GroupName::parse("payments").unwrap();
    let bob = AgentId::parse("bob").unwrap();
    let files = store(&url, TOKEN, dir.path());
    files
        .upload(&msg("m3"), None, Some(&group), std::slice::from_ref(&src))
        .await
        .unwrap();
    files
        .upload(&msg("m4"), Some(&bob), Some(&group), &[src])
        .await
        .unwrap();
    let s = state.lock().unwrap();
    assert_eq!(s.groups, vec![Some("payments".to_owned()), None]);
    assert_eq!(s.recipients, vec![None, Some("bob".to_owned())]);
}
