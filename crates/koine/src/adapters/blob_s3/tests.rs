//! Tests against a fake S3 endpoint (axum on loopback) that checks the
//! presigned requests and streams bodies like the real one.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::put;
use futures_util::StreamExt;
use koine_protocol::{AgentIdentity, MessageId};
use sha2::{Digest, Sha256 as Sha};

use super::*;

const ACCESS: &str = "test-access";
const SECRET: &str = "test-secret";

#[derive(Default)]
struct Fake {
    objects: HashMap<String, Vec<u8>>,
    corrupt: bool,
}

type Shared = Arc<Mutex<Fake>>;

/// Presigned with our access key (the fake does not recompute SigV4).
fn signed(q: &HashMap<String, String>) -> bool {
    q.contains_key("X-Amz-Signature")
        && q.get("X-Amz-Credential")
            .is_some_and(|c| c.starts_with(&format!("{ACCESS}/")))
}

async fn put_object(
    State(state): State<Shared>,
    UrlPath(key): UrlPath<String>,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
    body: Body,
) -> impl IntoResponse {
    if !signed(&q) {
        return StatusCode::FORBIDDEN;
    }
    if headers.contains_key("transfer-encoding") || !headers.contains_key("content-length") {
        return StatusCode::NOT_IMPLEMENTED;
    }
    let mut data = Vec::new();
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        data.extend_from_slice(&chunk.unwrap());
    }
    state.lock().unwrap().objects.insert(key, data);
    StatusCode::OK
}

async fn get_object(
    State(state): State<Shared>,
    UrlPath(key): UrlPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if !signed(&q) {
        return StatusCode::FORBIDDEN.into_response();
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
    let state = Shared::default();
    let app = Router::new()
        .route("/bucket/{*key}", put(put_object).get(get_object))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), state)
}

fn store(endpoint: &str, access: &str, cache: &Path) -> anyhow::Result<S3BlobStore> {
    crate::adapters::tls::install_crypto_provider();
    let tls = crate::adapters::tls::client_config(None).unwrap();
    let http = crate::adapters::tls::http_client(&tls, Duration::from_secs(10)).unwrap();
    S3BlobStore::new(
        http,
        &S3Location {
            endpoint: endpoint.into(),
            bucket: "bucket".into(),
            region: "us-east-1".into(),
        },
        &Secret::new(access.into()),
        &Secret::new(SECRET.into()),
        AgentIdentity::parse("team:me").unwrap(),
        cache.to_path_buf(),
    )
}

fn msg(id: &str) -> MessageId {
    MessageId::parse(id).unwrap()
}

#[tokio::test]
async fn large_file_round_trips_under_the_owner_key() {
    let (url, state) = serve().await;
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("big.bin");
    let data: Vec<u8> = (0..3 * 1024 * 1024 + 17).map(|i| (i % 251) as u8).collect();
    std::fs::write(&src, &data).unwrap();
    let s = store(&url, ACCESS, &dir.path().join("cache")).unwrap();
    let atts = s.upload(&msg("m1"), None, None, &[src]).await.unwrap();
    assert_eq!(atts[0].key.to_string(), "koine/team/me/m1/big.bin");
    assert_eq!(atts[0].size, data.len() as u64);
    assert_eq!(atts[0].sha256.as_str(), hex::encode(Sha::digest(&data)));
    assert_eq!(
        state.lock().unwrap().objects["koine/team/me/m1/big.bin"],
        data,
        "streamed with a fixed length"
    );
    let (path, size) = s.fetch(&atts[0], None).await.unwrap();
    assert_eq!(size, data.len() as u64);
    assert!(path.starts_with(dir.path().join("cache")));
    assert_eq!(std::fs::read(&path).unwrap(), data);
}

#[tokio::test]
async fn corrupted_download_leaves_no_file() {
    let (url, state) = serve().await;
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("a.txt");
    std::fs::write(&src, "hello world").unwrap();
    let s = store(&url, ACCESS, dir.path()).unwrap();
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
async fn duplicate_names_wrong_keys_and_plain_http_are_rejected() {
    let (url, _) = serve().await;
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("x/same.txt"), dir.path().join("y/same.txt"));
    for p in [&a, &b] {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "1").unwrap();
    }
    let err = store(&url, ACCESS, dir.path())
        .unwrap()
        .upload(&msg("m4"), None, None, &[a.clone(), b])
        .await
        .unwrap_err();
    assert!(err.to_string().contains("duplicate"), "{err}");
    let err = store(&url, "someone-else", dir.path())
        .unwrap()
        .upload(&msg("m5"), None, None, &[a])
        .await
        .unwrap_err();
    assert!(format!("{err:#}").contains("403"), "{err:#}");
    let err = store("http://s3.example.com", ACCESS, dir.path())
        .err()
        .unwrap();
    assert!(err.to_string().contains("https"), "{err}");
    assert!(store("https://s3.example.com", ACCESS, dir.path()).is_ok());
}
