//! HTTP tests of the public API and the internal broker hook, through the
//! real routers (no network).

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::rate_limit::{Cidr, HttpLimits};
use super::{PublicState, mqtt_hook, public_router};
use crate::app::admin::{Admin, DEFAULT_LOGIN_FAILURES};
use crate::app::enroll::Enrollment;
use crate::app::passwords::{PasswordPool, PoolConfig};
use crate::app::tests::{INTERNAL_PASSWORD, World};
use crate::domain::rate::Rate;
use crate::ports::Store;
use crate::testing::CountingRandom;

const ADMIN_PASSWORD: &str = "correct horse battery staple";
const PROXY: &str = "172.30.0.10";

struct Api {
    world: World,
    public: Router,
    internal: Router,
    pool: Arc<PasswordPool>,
    cards: Arc<crate::testing::FakeCards>,
    live: Arc<crate::app::live::LiveCards>,
}

fn cheap_pool() -> PoolConfig {
    PoolConfig {
        m_cost_kib: 1024,
        t_cost: 1,
        p_cost: 1,
        max_inflight: 2,
        queue_cap: 8,
        queue_timeout: Duration::from_secs(5),
    }
}

fn api_with(pool: PoolConfig, per_ip: Rate) -> Api {
    let world = World::new();
    let pool = Arc::new(PasswordPool::new(pool));
    let random = Arc::new(CountingRandom::default());
    let cards = Arc::new(crate::testing::FakeCards::default());
    let live = Arc::new(crate::app::live::LiveCards::default());
    let admin = Arc::new(Admin::new(
        world.store.clone(),
        world.clock.clone(),
        random.clone(),
        world.access.clone(),
        cards.clone(),
        pool.clone(),
        chrono::Duration::hours(12),
        DEFAULT_LOGIN_FAILURES,
    ));
    admin.bootstrap("admin", Some(ADMIN_PASSWORD)).unwrap();
    let state = Arc::new(PublicState {
        enrollment: Enrollment::new(
            world.access.clone(),
            world.clock.clone(),
            random,
            "mqtts://bus.example.com".into(),
            "https://bus.example.com".into(),
        ),
        admin,
        limits: HttpLimits::new(
            per_ip,
            vec![Cidr::parse(PROXY).unwrap()],
            world.clock.clone(),
        ),
        invite_ttl: chrono::Duration::minutes(15),
        access: world.access.clone(),
        attachments: Some(crate::app::attachments::Attachments::new(
            world.store.clone(),
            Arc::new(crate::testing::MemoryObjects::default()),
            world.clock.clone(),
            1024,
            chrono::Duration::days(7),
        )),
        live: live.clone(),
    });
    Api {
        public: public_router(state),
        internal: mqtt_hook::router(world.access.clone()),
        world,
        pool,
        cards,
        live,
    }
}

fn api() -> Api {
    api_with(cheap_pool(), super::rate_limit::DEFAULT_PER_IP)
}

struct Resp {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Value,
}

async fn call(
    router: &Router,
    method: &str,
    uri: &str,
    peer: &str,
    headers: &[(&str, &str)],
    body: Value,
) -> Resp {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let mut req = req.body(Body::from(body.to_string())).unwrap();
    let peer: SocketAddr = format!("{peer}:40000").parse().unwrap();
    req.extensions_mut().insert(ConnectInfo(peer));
    let resp = router.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Resp {
        status,
        headers,
        body,
    }
}

struct Session {
    cookie: String,
    csrf: String,
}

async fn login(api: &Api) -> Session {
    let r = call(
        &api.public,
        "POST",
        "/api/v1/auth/login",
        "203.0.113.1",
        &[],
        json!({"username": "admin", "password": ADMIN_PASSWORD}),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    let set_cookie = r.headers["set-cookie"].to_str().unwrap().to_owned();
    for attr in ["HttpOnly", "SameSite=Strict", "Secure"] {
        assert!(set_cookie.contains(attr), "{set_cookie}");
    }
    Session {
        cookie: set_cookie.split(';').next().unwrap().to_owned(),
        csrf: r.body["csrf"].as_str().unwrap().to_owned(),
    }
}

impl Session {
    fn read(&self) -> Vec<(&str, &str)> {
        vec![("cookie", self.cookie.as_str())]
    }
    fn write(&self) -> Vec<(&str, &str)> {
        vec![
            ("cookie", self.cookie.as_str()),
            ("x-koine-csrf", self.csrf.as_str()),
        ]
    }
}

/// Signing public key for tests.
fn key(n: u8) -> String {
    koine_protocol::SigningKey::from_bytes(&[n; 32])
        .public_key()
        .to_string()
}

/// Invites and enrolls the machine `ns:machine`; returns the invitation
/// (`id`, `token`) and the machine token.
async fn enroll_machine(
    api: &Api,
    s: &Session,
    ns: &str,
    machine: &str,
) -> (String, String, String) {
    let inv = call(
        &api.public,
        "POST",
        "/api/v1/admin/invites",
        "203.0.113.1",
        &s.write(),
        json!({"namespace": ns, "name": machine}),
    )
    .await;
    assert_eq!(inv.status, StatusCode::CREATED, "{:?}", inv.body);
    let (id, token) = (
        inv.body["id"].as_str().unwrap().to_owned(),
        inv.body["token"].as_str().unwrap().to_owned(),
    );
    let m = call(
        &api.public,
        "POST",
        "/api/v1/enroll",
        "198.51.100.1",
        &[],
        json!({"invite_token": token, "machine": true}),
    )
    .await;
    assert_eq!(m.status, StatusCode::CREATED, "{:?}", m.body);
    (id, token, m.body["token"].as_str().unwrap().to_owned())
}

/// The machine holding `machine_token` creates `agent_id`.
async fn provision(api: &Api, machine_token: &str, agent_id: &str, n: u8) -> Resp {
    let bearer = format!("Bearer {machine_token}");
    call(
        &api.public,
        "POST",
        "/api/v1/machine/agents",
        "198.51.100.1",
        &[("authorization", bearer.as_str())],
        json!({"agent_id": agent_id, "public_key": key(n)}),
    )
    .await
}

#[tokio::test]
async fn admin_flow_invite_enroll_rotate_disable() {
    let api = api();
    let s = login(&api).await;
    let p = "203.0.113.1";

    let no_csrf = call(
        &api.public,
        "POST",
        "/api/v1/admin/namespaces",
        p,
        &s.read(),
        json!({"name": "team"}),
    )
    .await;
    assert_eq!(no_csrf.status, StatusCode::FORBIDDEN);
    let ns = call(
        &api.public,
        "POST",
        "/api/v1/admin/namespaces",
        p,
        &s.write(),
        json!({"name": "team"}),
    )
    .await;
    assert_eq!(ns.status, StatusCode::CREATED);

    let (_, invite, machine) = enroll_machine(&api, &s, "team", "m").await;
    assert!(invite.starts_with("kinv_"));
    let listed = call(
        &api.public,
        "GET",
        "/api/v1/admin/invites",
        p,
        &s.read(),
        Value::Null,
    )
    .await;
    assert!(
        !listed.body.to_string().contains(&invite[5..]),
        "tokens are never listed"
    );
    let again = call(
        &api.public,
        "POST",
        "/api/v1/enroll",
        "198.51.100.1",
        &[],
        json!({"invite_token": invite, "machine": true}),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
    assert_eq!(again.body["code"], "already_used");

    let e = provision(&api, &machine, "m-dev", 1).await;
    assert_eq!(e.status, StatusCode::CREATED, "{:?}", e.body);
    assert_eq!(e.body["username"], "team:m-dev");
    assert_eq!(e.body["broker_url"], "mqtts://bus.example.com");
    let token = e.body["token"].as_str().unwrap().to_owned();
    assert!(token.starts_with("koi_"));

    let acc = &api.world.access;
    assert!(acc.authenticate("team:m-dev", &token, "team:m-dev").await);
    let rot = call(
        &api.public,
        "POST",
        "/api/v1/admin/agents/team:m-dev/rotate-token",
        p,
        &s.write(),
        Value::Null,
    )
    .await;
    assert_eq!(rot.status, StatusCode::OK);
    let new_token = rot.body["token"].as_str().unwrap().to_owned();
    assert!(!acc.authenticate("team:m-dev", &token, "team:m-dev").await);
    assert!(
        acc.authenticate("team:m-dev", &new_token, "team:m-dev")
            .await
    );
    assert!(api.world.kicked().contains(&"team:m-dev".to_owned()));

    let dis = call(
        &api.public,
        "POST",
        "/api/v1/admin/agents/team:m-dev/disable",
        p,
        &s.write(),
        Value::Null,
    )
    .await;
    assert_eq!(dis.status, StatusCode::NO_CONTENT);
    assert!(
        !acc.authenticate("team:m-dev", &new_token, "team:m-dev")
            .await
    );
    let agents = call(
        &api.public,
        "GET",
        "/api/v1/admin/agents",
        p,
        &s.read(),
        Value::Null,
    )
    .await;
    assert_eq!(agents.body[0]["enabled"], false);
    assert_eq!(agents.body[0]["generation"], 3);

    let out = call(
        &api.public,
        "POST",
        "/api/v1/auth/logout",
        p,
        &s.write(),
        Value::Null,
    )
    .await;
    assert_eq!(out.status, StatusCode::NO_CONTENT);
    let after = call(
        &api.public,
        "GET",
        "/api/v1/admin/agents",
        p,
        &s.read(),
        Value::Null,
    )
    .await;
    assert_eq!(after.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn login_burst_is_limited_before_hashing() {
    let api = api();
    let peer = "203.0.113.9";
    for _ in 0..5 {
        let r = call(
            &api.public,
            "POST",
            "/api/v1/auth/login",
            peer,
            &[],
            json!({"username": "admin", "password": "nope"}),
        )
        .await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    }
    let hashed = api.pool.verifications();
    for _ in 0..3 {
        let r = call(
            &api.public,
            "POST",
            "/api/v1/auth/login",
            peer,
            &[],
            json!({"username": "admin", "password": ADMIN_PASSWORD}),
        )
        .await;
        assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
        assert!(
            r.headers["retry-after"]
                .to_str()
                .unwrap()
                .parse::<u64>()
                .unwrap()
                >= 1
        );
    }
    assert_eq!(
        api.pool.verifications(),
        hashed,
        "no Argon2id after the limit"
    );
}

#[tokio::test]
async fn failed_logins_are_limited_per_username() {
    let api = api_with(
        cheap_pool(),
        Rate {
            per_minute: 1000.0,
            burst: 1000.0,
        },
    );
    for i in 0..5 {
        let peer = format!("203.0.113.{i}");
        let r = call(
            &api.public,
            "POST",
            "/api/v1/auth/login",
            &peer,
            &[],
            json!({"username": "admin", "password": "nope"}),
        )
        .await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    }
    let hashed = api.pool.verifications();
    let r = call(
        &api.public,
        "POST",
        "/api/v1/auth/login",
        "203.0.113.200",
        &[],
        json!({"username": "admin", "password": ADMIN_PASSWORD}),
    )
    .await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(api.pool.verifications(), hashed);
}

#[tokio::test]
async fn enroll_burst_is_limited() {
    let api = api();
    for _ in 0..5 {
        let r = call(
            &api.public,
            "POST",
            "/api/v1/enroll",
            "198.51.100.7",
            &[],
            json!({"invite_token": "kinv_bad"}),
        )
        .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST);
    }
    let r = call(
        &api.public,
        "POST",
        "/api/v1/enroll",
        "198.51.100.7",
        &[],
        json!({"invite_token": "kinv_bad"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers.contains_key("retry-after"));
}

#[tokio::test]
async fn client_ip_header_counts_only_from_the_trusted_proxy() {
    let api = api();
    let body = json!({"invite_token": "kinv_bad"});
    // Spoofed, rotating header from an untrusted peer: one shared budget.
    let mut statuses = Vec::new();
    for i in 0..6 {
        let ip = format!("192.0.2.{i}");
        let r = call(
            &api.public,
            "POST",
            "/api/v1/enroll",
            "172.30.0.99",
            &[("x-real-ip", &ip), ("x-forwarded-for", &ip)],
            body.clone(),
        )
        .await;
        statuses.push(r.status);
    }
    assert_eq!(
        statuses.last(),
        Some(&StatusCode::TOO_MANY_REQUESTS),
        "{statuses:?}"
    );
    // From the proxy, each real client has its own budget.
    for i in 0..6 {
        let ip = format!("192.0.2.{i}");
        let r = call(
            &api.public,
            "POST",
            "/api/v1/enroll",
            PROXY,
            &[("x-real-ip", &ip)],
            body.clone(),
        )
        .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "client {ip}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn saturated_argon2_pool_fails_fast_while_mqtt_auth_keeps_working() {
    let slow = PoolConfig {
        m_cost_kib: 32 * 1024,
        t_cost: 6,
        p_cost: 1,
        max_inflight: 1,
        queue_cap: 1,
        queue_timeout: Duration::from_millis(200),
    };
    let api = Arc::new(api_with(
        slow,
        Rate {
            per_minute: 1000.0,
            burst: 1000.0,
        },
    ));
    let agent = api.world.agent("ns", "a").await;
    let logins: Vec<_> = (0..6)
        .map(|i| {
            let api = api.clone();
            tokio::spawn(async move {
                let peer = format!("203.0.113.{i}");
                call(
                    &api.public,
                    "POST",
                    "/api/v1/auth/login",
                    &peer,
                    &[],
                    json!({"username": "admin", "password": ADMIN_PASSWORD}),
                )
                .await
            })
        })
        .collect();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let start = Instant::now();
    assert!(
        api.world
            .access
            .authenticate("ns:a", &agent.token, "ns:a")
            .await
    );
    assert!(
        start.elapsed() < Duration::from_millis(100),
        "MQTT auth took {:?}",
        start.elapsed()
    );
    let mut unavailable = 0;
    for l in logins {
        let r = l.await.unwrap();
        if r.status == StatusCode::SERVICE_UNAVAILABLE {
            assert!(r.headers.contains_key("retry-after"));
            unavailable += 1;
        }
    }
    assert!(unavailable >= 1, "requests beyond the pool must get 503");
    assert!(api.pool.peak_inflight() <= 1);
}

#[tokio::test]
async fn internal_hook_speaks_mosquitto_go_auth() {
    let api = api();
    let a = api.world.agent("ns", "a").await;
    let p = "10.0.0.2";
    let r = call(
        &api.internal,
        "POST",
        "/internal/mqtt/auth",
        p,
        &[],
        json!({"username": "ns:a", "password": a.token, "clientid": "ns:a"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let r = call(
        &api.internal,
        "POST",
        "/internal/mqtt/auth",
        p,
        &[],
        json!({"username": "ns:a", "password": a.token, "clientid": "ns:b"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let r = call(&api.internal, "POST", "/internal/mqtt/acl", p, &[], json!({"username": "ns:a", "clientid": "ns:a", "topic": "koine/v1/ns/agents/a/inbox", "acc": 4})).await;
    assert_eq!(r.status, StatusCode::OK);
    let r = call(&api.internal, "POST", "/internal/mqtt/acl", p, &[], json!({"username": "ns:a", "clientid": "ns:a", "topic": "koine/v1/ns/agents/b/inbox", "acc": 1})).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = call(
        &api.internal,
        "POST",
        "/internal/mqtt/superuser",
        p,
        &[],
        json!({"username": "koined"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let r = call(
        &api.internal,
        "POST",
        "/internal/mqtt/superuser",
        p,
        &[],
        json!({"username": "ns:a"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = call(
        &api.internal,
        "POST",
        "/internal/mqtt/auth",
        p,
        &[],
        json!({"username": "koined", "password": INTERNAL_PASSWORD, "clientid": "koined:x"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let req = Request::get("/metrics").body(Body::empty()).unwrap();
    let text = api
        .internal
        .clone()
        .oneshot(req)
        .await
        .unwrap()
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();
    assert!(
        String::from_utf8_lossy(&text).contains("koined_mqtt_auth_requests_total 3")
            && String::from_utf8_lossy(&text).contains("koined_mqtt_acl_denied_total 1")
    );
}

async fn put_attachment(
    api: &Api,
    token: &str,
    declared: &str,
    sha: &str,
    body: &'static [u8],
) -> StatusCode {
    let req = Request::put("/api/v1/attachments")
        .header("authorization", format!("Bearer {token}"))
        .header("x-koine-message-id", "m1")
        .header("x-koine-filename", "f.bin")
        .header("x-koine-sha256", sha)
        .header("x-koine-declared-size", declared)
        .body(Body::from(body))
        .unwrap();
    api.public.clone().oneshot(req).await.unwrap().status()
}

#[tokio::test]
async fn attachment_upload_statuses() {
    use sha2::Digest;
    let api = api();
    let a = api.world.agent("ns", "a").await;
    let good = hex::encode(sha2::Sha256::digest(b"hello"));
    assert_eq!(
        put_attachment(&api, "koi_bad", "5", &good, b"hello").await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        put_attachment(&api, &a.token, "4", &good, b"hello").await,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        put_attachment(&api, &a.token, "4096", &good, b"hello").await,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        put_attachment(&api, &a.token, "5", &"0".repeat(64), b"hello").await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        put_attachment(&api, &a.token, "5", &good, b"hello").await,
        StatusCode::CREATED
    );
    assert_eq!(
        put_attachment(&api, &a.token, "5", &good, b"hello").await,
        StatusCode::CONFLICT
    );
    let get = |token: String| {
        Request::get("/api/v1/attachments/koine/ns/a/m1/f.bin")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap()
    };
    let resp = api
        .public
        .clone()
        .oneshot(get(a.token.clone()))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()["x-koine-sha256"], good.as_str());
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body[..], b"hello");
    let other = api.world.agent("other", "x").await;
    let resp = api.public.clone().oneshot(get(other.token)).await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

fn panel_card(ns: &str, id: &str, online: bool) -> koine_protocol::AgentCard {
    koine_protocol::AgentCard {
        id: koine_protocol::AgentId::parse(id).unwrap(),
        alias: Some(koine_protocol::Alias::normalize("faro").unwrap().unwrap()),
        namespace: koine_protocol::Namespace::parse(ns).unwrap(),
        kind: koine_protocol::AgentKind::Generic,
        host: "h".into(),
        cwd: "/w".into(),
        description: String::new(),
        online,
        since: chrono::DateTime::UNIX_EPOCH,
        version: "0.1.0".into(),
        public_key: None,
    }
}

const PANEL_PEER: &str = "203.0.113.1";

async fn get(api: &Api, s: &Session, uri: &str) -> Resp {
    call(&api.public, "GET", uri, PANEL_PEER, &s.read(), Value::Null).await
}

async fn post(api: &Api, s: &Session, uri: &str, body: Value) -> Resp {
    call(&api.public, "POST", uri, PANEL_PEER, &s.write(), body).await
}

async fn delete(api: &Api, headers: &[(&str, &str)], uri: &str) -> Resp {
    call(&api.public, "DELETE", uri, PANEL_PEER, headers, Value::Null).await
}

#[tokio::test]
async fn panel_admin_operations_are_checked_and_audited() {
    let api = api();
    let s = login(&api).await;

    let me = get(&api, &s, "/api/v1/auth/session").await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(
        (me.body["username"].as_str(), me.body["csrf"].as_str()),
        (Some("admin"), Some(s.csrf.as_str()))
    );

    assert_eq!(
        post(
            &api,
            &s,
            "/api/v1/admin/namespaces",
            json!({"name": "team", "description": "the team"})
        )
        .await
        .status,
        StatusCode::CREATED
    );
    let listed = get(&api, &s, "/api/v1/admin/namespaces").await;
    let team = listed
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == "team")
        .unwrap()
        .clone();
    assert_eq!(
        (
            team["description"].as_str(),
            team["enabled_agents"].as_u64()
        ),
        (Some("the team"), Some(0))
    );

    // Invitations: an unused one can be withdrawn once; a used one cannot.
    let unused = post(
        &api,
        &s,
        "/api/v1/admin/invites",
        json!({"namespace": "team"}),
    )
    .await;
    let unused_id = unused.body["id"].as_str().unwrap().to_owned();
    let invite_uri = format!("/api/v1/admin/invites/{unused_id}");
    assert_eq!(
        delete(&api, &s.read(), &invite_uri).await.status,
        StatusCode::FORBIDDEN,
        "CSRF required"
    );
    assert_eq!(
        delete(&api, &s.write(), &invite_uri).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        delete(&api, &s.write(), &invite_uri).await.status,
        StatusCode::NOT_FOUND
    );
    let (used_id, invite_token, machine_token) = enroll_machine(&api, &s, "team", "m").await;
    let enrolled = provision(&api, &machine_token, "m-dev", 1).await;
    assert_eq!(enrolled.status, StatusCode::CREATED);
    let agent_token = enrolled.body["token"].as_str().unwrap().to_owned();
    assert_eq!(
        delete(
            &api,
            &s.write(),
            &format!("/api/v1/admin/invites/{used_id}")
        )
        .await
        .status,
        StatusCode::CONFLICT
    );

    // A namespace with an enabled machine or agent stays.
    assert_eq!(
        delete(&api, &s.write(), "/api/v1/admin/namespaces/team")
            .await
            .status,
        StatusCode::CONFLICT
    );
    // The kicked session fires no last will: koined clears the card.
    let dev_card = panel_card("team", "m-dev", true);
    api.cards
        .cards
        .lock()
        .unwrap()
        .insert(dev_card.identity(), dev_card.clone());
    assert_eq!(
        post(
            &api,
            &s,
            "/api/v1/admin/machines/team:m/disable",
            Value::Null
        )
        .await
        .status,
        StatusCode::NO_CONTENT
    );
    assert!(
        !api.cards
            .cards
            .lock()
            .unwrap()
            .contains_key(&dev_card.identity()),
        "the card of its agent is cleared on disable"
    );
    assert_eq!(
        delete(&api, &s.write(), "/api/v1/admin/namespaces/team")
            .await
            .status,
        StatusCode::NO_CONTENT
    );

    // Forgetting a card: never while the agent answers, and broker errors
    // are reported as such.
    let gone = panel_card("ns", "gone", true);
    api.cards
        .cards
        .lock()
        .unwrap()
        .insert(gone.identity(), gone.clone());
    api.cards.alive.lock().unwrap().insert(gone.identity());
    assert_eq!(
        post(
            &api,
            &s,
            "/api/v1/admin/agents/ns:gone/forget-card",
            Value::Null
        )
        .await
        .status,
        StatusCode::CONFLICT
    );
    api.cards.alive.lock().unwrap().clear();
    *api.cards.broken.lock().unwrap() = true;
    assert_eq!(
        post(
            &api,
            &s,
            "/api/v1/admin/agents/ns:gone/forget-card",
            Value::Null
        )
        .await
        .status,
        StatusCode::BAD_GATEWAY
    );
    *api.cards.broken.lock().unwrap() = false;
    assert_eq!(
        post(
            &api,
            &s,
            "/api/v1/admin/agents/ns:gone/forget-card",
            Value::Null
        )
        .await
        .status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        *api.cards.deleted.lock().unwrap(),
        [dev_card.identity(), gone.identity()]
    );

    let audit = get(&api, &s, "/api/v1/admin/audit").await;
    assert_eq!(audit.status, StatusCode::OK);
    let events: Vec<(String, String, String)> = audit
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            let f = |k: &str| e[k].as_str().unwrap().to_owned();
            (f("action"), f("subject"), f("actor"))
        })
        .collect();
    let ev = |a: &str, s: &str, by: &str| (a.to_owned(), s.to_owned(), by.to_owned());
    assert_eq!(
        events,
        [
            ev("card_forgotten", "ns:gone", "admin"),
            ev("namespace_deleted", "team", "admin"),
            ev("agent_disabled", "team:m-dev", "admin"),
            ev("machine_disabled", "team:m", "admin"),
            ev("agent_enrolled", "team:m-dev", "machine:team:m"),
            ev("machine_enrolled", "team:m", &format!("invite:{used_id}")),
            ev("invite_created", &used_id, "admin"),
            ev("invite_revoked", &unused_id, "admin"),
            ev("invite_created", &unused_id, "admin"),
            ev("namespace_created", "team", "admin"),
        ],
        "newest first"
    );
    let text = audit.body.to_string();
    assert!(
        !text.contains(&invite_token[5..])
            && !text.contains(&agent_token[4..])
            && !text.contains(&machine_token[4..]),
        "no secrets in the audit trail"
    );
    let limited = get(&api, &s, "/api/v1/admin/audit?limit=2").await;
    assert_eq!(limited.body.as_array().unwrap().len(), 2);
}

async fn open_feed(api: &Api, headers: &[(&str, &str)]) -> axum::response::Response {
    let mut req = Request::builder().method("GET").uri("/api/v1/admin/events");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let mut req = req.body(Body::empty()).unwrap();
    req.extensions_mut().insert(ConnectInfo(
        "203.0.113.1:40000".parse::<SocketAddr>().unwrap(),
    ));
    api.public.clone().oneshot(req).await.unwrap()
}

/// Next server-sent event (`event`, `data`), skipping keep-alive comments.
async fn next_event(body: &mut Body) -> Option<(String, Value)> {
    loop {
        let frame = body.frame().await?.unwrap();
        let Ok(data) = frame.into_data() else {
            continue;
        };
        let text = String::from_utf8(data.to_vec()).unwrap();
        let mut name = None;
        let mut payload = None;
        for line in text.lines() {
            if let Some(v) = line.strip_prefix("event: ") {
                name = Some(v.to_owned());
            } else if let Some(v) = line.strip_prefix("data: ") {
                payload = Some(serde_json::from_str(v).unwrap());
            }
        }
        if let (Some(n), Some(p)) = (name, payload) {
            return Some((n, p));
        }
    }
}

#[tokio::test]
async fn card_feed_sends_a_snapshot_then_changes_and_ends_with_the_session() {
    let api = api();
    let unauthenticated = open_feed(&api, &[]).await;
    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);

    use crate::app::live::CardChange;
    api.live
        .apply(CardChange::Updated(Box::new(panel_card("ns", "a", true))));
    let s = login(&api).await;
    let resp = open_feed(&api, &s.read()).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(
        resp.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    let mut body = resp.into_body();
    let (name, snapshot) = next_event(&mut body).await.unwrap();
    assert_eq!(name, "snapshot");
    assert_eq!(snapshot.as_array().unwrap().len(), 1);
    assert_eq!(
        (snapshot[0]["id"].as_str(), snapshot[0]["alias"].as_str()),
        (Some("a"), Some("faro"))
    );

    api.live
        .apply(CardChange::Updated(Box::new(panel_card("ns", "a", false))));
    let (name, card) = next_event(&mut body).await.unwrap();
    assert_eq!(
        (name.as_str(), card["online"].as_bool()),
        ("card", Some(false))
    );
    api.live
        .apply(CardChange::Removed(panel_card("ns", "a", false).identity()));
    let (name, removed) = next_event(&mut body).await.unwrap();
    assert_eq!(
        (name.as_str(), removed["id"].as_str()),
        ("removed", Some("ns:a"))
    );

    // After logout the next session check closes the feed.
    let out = call(
        &api.public,
        "POST",
        "/api/v1/auth/logout",
        "203.0.113.1",
        &s.write(),
        Value::Null,
    )
    .await;
    assert_eq!(out.status, StatusCode::NO_CONTENT);
    tokio::time::pause();
    let ended =
        tokio::time::timeout(std::time::Duration::from_secs(60), next_event(&mut body)).await;
    assert_eq!(
        ended.expect("the feed ends within one check interval"),
        None
    );
}

#[tokio::test]
async fn the_panel_is_served_with_a_strict_policy() {
    let api = api();
    for (uri, kind) in [
        ("/", "text/html"),
        ("/app.js", "text/javascript"),
        ("/app.css", "text/css"),
    ] {
        let req = Request::builder().uri(uri).body(Body::empty()).unwrap();
        let resp = api.public.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "{uri}");
        let h = resp.headers();
        assert!(
            h["content-type"].to_str().unwrap().starts_with(kind),
            "{uri}"
        );
        assert_eq!(h["content-security-policy"], super::web::CSP);
        assert!(
            super::web::CSP.contains("script-src 'self'") && !super::web::CSP.contains("unsafe")
        );
        assert_eq!(h["x-content-type-options"], "nosniff");
        assert_eq!(h["x-frame-options"], "DENY");
    }
}

#[tokio::test]
async fn enroll_errors_carry_a_code_clients_can_act_on() {
    let api = api_with(
        cheap_pool(),
        Rate {
            per_minute: 600.0,
            burst: 100.0,
        },
    );
    let s = login(&api).await;
    let invite = || async {
        post(
            &api,
            &s,
            "/api/v1/admin/invites",
            json!({"namespace": "ns"}),
        )
        .await
        .body["token"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let enroll = |body: Value| {
        call(
            &api.public,
            "POST",
            "/api/v1/enroll",
            "198.51.100.7",
            &[],
            body,
        )
    };
    let token = invite().await;
    let old_client = enroll(json!({"invite_token": token, "agent_id": "dev"})).await;
    assert_eq!(
        (old_client.status, old_client.body["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("upgrade_client"))
    );
    let missing = enroll(json!({"invite_token": token, "machine": true})).await;
    assert_eq!(
        (missing.status, missing.body["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("name_required"))
    );
    let long =
        enroll(json!({"invite_token": token, "machine": true, "name": "m".repeat(33)})).await;
    assert_eq!(long.body["code"], "name_too_long");
    let ok = enroll(json!({"invite_token": token, "machine": true, "name": "picked"})).await;
    assert_eq!(
        ok.status,
        StatusCode::CREATED,
        "failed attempts do not spend the invitation"
    );
    let dup =
        enroll(json!({"invite_token": invite().await, "machine": true, "name": "picked"})).await;
    assert_eq!(
        (dup.status, dup.body["code"].as_str()),
        (StatusCode::CONFLICT, Some("machine_exists"))
    );
}

#[tokio::test]
async fn attachment_names_arrive_percent_encoded() {
    use sha2::Digest;
    let api = api();
    let a = api.world.agent("ns", "a").await;
    let sha = hex::encode(sha2::Sha256::digest(b"hola"));
    let put = |name: &'static str| {
        let req = Request::put("/api/v1/attachments")
            .header("authorization", format!("Bearer {}", a.token))
            .header("x-koine-message-id", "m1")
            .header("x-koine-filename", name)
            .header("x-koine-sha256", sha.as_str())
            .header("x-koine-declared-size", "4")
            .body(Body::from(&b"hola"[..]))
            .unwrap();
        api.public.clone().oneshot(req)
    };
    let resp = put("informe-a%C3%B1o.txt").await.unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let body: Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["name"], "informe-año.txt");
    assert_eq!(body["key"], "koine/ns/a/m1/informe-año.txt");
    for bad in ["a%zz.txt", "%FF.txt", "a%2Fb.txt"] {
        assert_eq!(
            put(bad).await.unwrap().status(),
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
}

#[tokio::test]
async fn a_machine_enrolls_once_and_creates_its_own_agents() {
    let api = api_with(
        cheap_pool(),
        Rate {
            per_minute: 600.0,
            burst: 100.0,
        },
    );
    let s = login(&api).await;
    let (p, peer) = ("203.0.113.1", "198.51.100.1");
    let post = |uri: &'static str, headers: Vec<(&'static str, String)>, body: Value| {
        let router = api.public.clone();
        async move {
            let h: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
            call(&router, "POST", uri, peer, &h, body).await
        }
    };

    let inv = call(
        &api.public,
        "POST",
        "/api/v1/admin/invites",
        p,
        &s.write(),
        json!({"namespace": "ns"}),
    )
    .await;
    assert_eq!(inv.status, StatusCode::CREATED, "{:?}", inv.body);
    let invite = inv.body["token"].as_str().unwrap().to_owned();
    let m = post(
        "/api/v1/enroll",
        vec![],
        json!({"invite_token": invite, "name": "ser5", "machine": true}),
    )
    .await;
    assert_eq!(m.status, StatusCode::CREATED, "{:?}", m.body);
    assert_eq!(
        (&m.body["kind"], &m.body["machine"], &m.body["namespace"]),
        (&json!("machine"), &json!("ser5"), &json!("ns"))
    );
    let machine_token = m.body["token"].as_str().unwrap().to_owned();
    let bearer = vec![("authorization", format!("Bearer {machine_token}"))];

    let acc = &api.world.access;
    assert!(
        !acc.authenticate("ns:ser5", &machine_token, "ns:ser5").await,
        "the machine token never opens a broker session"
    );
    let a = post(
        "/api/v1/machine/agents",
        bearer.clone(),
        json!({"agent_id": "ser5-claude-koine", "public_key": key(1)}),
    )
    .await;
    assert_eq!(a.status, StatusCode::CREATED, "{:?}", a.body);
    assert_eq!(a.body["username"], "ns:ser5-claude-koine");
    let agent_token = a.body["token"].as_str().unwrap().to_owned();
    assert_ne!(agent_token, machine_token);
    assert!(
        acc.authenticate("ns:ser5-claude-koine", &agent_token, "ns:ser5-claude-koine")
            .await
    );

    for (headers, body, status, code) in [
        (
            vec![(
                "authorization",
                "Bearer koi_0000000000000000.AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
                    .to_owned(),
            )],
            json!({"agent_id": "ser5-x", "public_key": key(2)}),
            StatusCode::UNAUTHORIZED,
            "unauthorized",
        ),
        (
            vec![("authorization", format!("Bearer {agent_token}"))],
            json!({"agent_id": "ser5-x", "public_key": key(2)}),
            StatusCode::UNAUTHORIZED,
            "unauthorized",
        ),
        (
            bearer.clone(),
            json!({"agent_id": "laptop-claude-x", "public_key": key(2)}),
            StatusCode::BAD_REQUEST,
            "invalid",
        ),
        (
            bearer.clone(),
            json!({"agent_id": "ser5-x", "public_key": "nope"}),
            StatusCode::BAD_REQUEST,
            "invalid",
        ),
    ] {
        let r = post("/api/v1/machine/agents", headers, body.clone()).await;
        assert_eq!(
            (r.status, r.body["code"].as_str()),
            (status, Some(code)),
            "{body}"
        );
    }

    // The profile was lost: the same id gets a new token and key, and the
    // old session is closed.
    let again = post(
        "/api/v1/machine/agents",
        bearer.clone(),
        json!({"agent_id": "ser5-claude-koine", "public_key": key(3)}),
    )
    .await;
    assert_eq!(again.status, StatusCode::CREATED, "{:?}", again.body);
    let renewed = again.body["token"].as_str().unwrap().to_owned();
    assert!(
        api.world
            .kicked()
            .contains(&"ns:ser5-claude-koine".to_owned())
    );
    assert!(
        !acc.authenticate("ns:ser5-claude-koine", &agent_token, "ns:ser5-claude-koine")
            .await
    );
    assert!(
        acc.authenticate("ns:ser5-claude-koine", &renewed, "ns:ser5-claude-koine")
            .await
    );

    // An agent enrolled by invitation is not the machine's, even under its prefix.
    api.world.agent("ns", "ser5-manual").await;
    let taken = post(
        "/api/v1/machine/agents",
        bearer.clone(),
        json!({"agent_id": "ser5-manual", "public_key": key(4)}),
    )
    .await;
    assert_eq!(taken.status, StatusCode::CONFLICT);

    let machines = call(
        &api.public,
        "GET",
        "/api/v1/admin/machines",
        p,
        &s.read(),
        Value::Null,
    )
    .await;
    assert_eq!(machines.body[0]["id"], "ns:ser5");
    assert!(!machines.body.to_string().contains(&machine_token[21..]));
    let agents = call(
        &api.public,
        "GET",
        "/api/v1/admin/agents",
        p,
        &s.read(),
        Value::Null,
    )
    .await;
    let created = agents
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == "ns:ser5-claude-koine")
        .unwrap();
    assert_eq!(created["machine"], "ser5");

    let off = call(
        &api.public,
        "POST",
        "/api/v1/admin/machines/ns:ser5/disable",
        p,
        &s.write(),
        Value::Null,
    )
    .await;
    assert_eq!(off.status, StatusCode::NO_CONTENT);
    assert!(
        !acc.authenticate("ns:ser5-claude-koine", &renewed, "ns:ser5-claude-koine")
            .await,
        "its agents go with it"
    );
    assert!(
        api.world
            .store
            .agent(&koine_protocol::AgentIdentity::parse("ns:ser5-manual").unwrap())
            .unwrap()
            .unwrap()
            .enabled,
        "agents it did not create stay"
    );
    let refused = post(
        "/api/v1/machine/agents",
        bearer,
        json!({"agent_id": "ser5-codex-koine", "public_key": key(5)}),
    )
    .await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_deleted_agent_can_be_created_again_by_its_machine() {
    let api = api_with(
        cheap_pool(),
        Rate {
            per_minute: 600.0,
            burst: 100.0,
        },
    );
    let s = login(&api).await;
    let ns = call(
        &api.public,
        "POST",
        "/api/v1/admin/namespaces",
        "203.0.113.1",
        &s.write(),
        json!({"name": "team"}),
    )
    .await;
    assert_eq!(ns.status, StatusCode::CREATED);
    let (_, _, machine) = enroll_machine(&api, &s, "team", "m").await;
    let bearer = format!("Bearer {machine}");
    let status = |id: &'static str| {
        let (router, bearer) = (api.public.clone(), bearer.clone());
        async move {
            let uri = format!("/api/v1/machine/agents/{id}");
            call(
                &router,
                "GET",
                &uri,
                "198.51.100.1",
                &[("authorization", bearer.as_str())],
                Value::Null,
            )
            .await
        }
    };
    let admin = |method: &'static str, uri: &'static str| {
        let (router, headers) = (api.public.clone(), s.write());
        async move { call(&router, method, uri, "203.0.113.1", &headers, Value::Null).await }
    };

    let first = provision(&api, &machine, "m-dev", 1).await;
    let token = first.body["token"].as_str().unwrap().to_owned();
    let acc = &api.world.access;
    assert!(acc.authenticate("team:m-dev", &token, "team:m-dev").await);
    let r = status("m-dev").await;
    assert_eq!(
        (r.status, &r.body["enabled"]),
        (StatusCode::OK, &json!(true))
    );
    let r = status("m-other").await;
    assert_eq!(
        (r.status, r.body["code"].as_str()),
        (StatusCode::NOT_FOUND, Some("agent_not_found"))
    );
    let r = status("x-dev").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "not under its prefix");

    let r = admin("DELETE", "/api/v1/admin/agents/team:m-dev").await;
    assert_eq!(r.status, StatusCode::CONFLICT, "only disabled agents");
    let r = admin("POST", "/api/v1/admin/agents/team:m-dev/disable").await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(status("m-dev").await.body["enabled"], json!(false));
    let r = admin("DELETE", "/api/v1/admin/agents/team:m-dev").await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    let r = admin("DELETE", "/api/v1/admin/agents/team:m-dev").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(status("m-dev").await.status, StatusCode::NOT_FOUND);

    // The machine creates it again from scratch (generation 1), and the
    // broker accepts it although it remembered a later generation.
    let again = provision(&api, &machine, "m-dev", 2).await;
    assert_eq!(again.status, StatusCode::CREATED, "{:?}", again.body);
    let renewed = again.body["token"].as_str().unwrap().to_owned();
    assert!(!acc.authenticate("team:m-dev", &token, "team:m-dev").await);
    assert!(acc.authenticate("team:m-dev", &renewed, "team:m-dev").await);

    let audit = call(
        &api.public,
        "GET",
        "/api/v1/admin/audit?limit=3",
        "203.0.113.1",
        &s.read(),
        Value::Null,
    )
    .await;
    let actions: Vec<_> = audit
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        ["agent_enrolled", "agent_deleted", "agent_disabled"]
    );
}
