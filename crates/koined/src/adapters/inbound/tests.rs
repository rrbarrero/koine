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

    let inv = call(
        &api.public,
        "POST",
        "/api/v1/admin/invites",
        p,
        &s.write(),
        json!({"namespace": "team", "agent_id": "dev"}),
    )
    .await;
    assert_eq!(inv.status, StatusCode::CREATED, "{:?}", inv.body);
    let invite = inv.body["token"].as_str().unwrap().to_owned();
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

    let e = call(
        &api.public,
        "POST",
        "/api/v1/enroll",
        "198.51.100.1",
        &[],
        json!({"invite_token": invite}),
    )
    .await;
    assert_eq!(e.status, StatusCode::CREATED, "{:?}", e.body);
    assert_eq!(e.body["username"], "team:dev");
    assert_eq!(e.body["broker_url"], "mqtts://bus.example.com");
    let token = e.body["token"].as_str().unwrap().to_owned();
    assert!(token.starts_with("koi_"));
    let again = call(
        &api.public,
        "POST",
        "/api/v1/enroll",
        "198.51.100.1",
        &[],
        json!({"invite_token": invite}),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
    assert_eq!(again.body["code"], "already_used");

    let acc = &api.world.access;
    assert!(acc.authenticate("team:dev", &token, "team:dev").await);
    let rot = call(
        &api.public,
        "POST",
        "/api/v1/admin/agents/team:dev/rotate-token",
        p,
        &s.write(),
        Value::Null,
    )
    .await;
    assert_eq!(rot.status, StatusCode::OK);
    let new_token = rot.body["token"].as_str().unwrap().to_owned();
    assert!(!acc.authenticate("team:dev", &token, "team:dev").await);
    assert!(acc.authenticate("team:dev", &new_token, "team:dev").await);
    assert!(api.world.kicked().contains(&"team:dev".to_owned()));

    let dis = call(
        &api.public,
        "POST",
        "/api/v1/admin/agents/team:dev/disable",
        p,
        &s.write(),
        Value::Null,
    )
    .await;
    assert_eq!(dis.status, StatusCode::NO_CONTENT);
    assert!(!acc.authenticate("team:dev", &new_token, "team:dev").await);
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
    let used = post(
        &api,
        &s,
        "/api/v1/admin/invites",
        json!({"namespace": "team", "agent_id": "dev"}),
    )
    .await;
    let used_id = used.body["id"].as_str().unwrap().to_owned();
    let invite_token = used.body["token"].as_str().unwrap().to_owned();
    let enrolled = call(
        &api.public,
        "POST",
        "/api/v1/enroll",
        "198.51.100.1",
        &[],
        json!({"invite_token": invite_token}),
    )
    .await;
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

    // A namespace with an enabled agent stays.
    assert_eq!(
        delete(&api, &s.write(), "/api/v1/admin/namespaces/team")
            .await
            .status,
        StatusCode::CONFLICT
    );
    // The kicked session fires no last will: koined clears the card.
    let dev_card = panel_card("team", "dev", true);
    api.cards
        .cards
        .lock()
        .unwrap()
        .insert(dev_card.identity(), dev_card.clone());
    assert_eq!(
        post(
            &api,
            &s,
            "/api/v1/admin/agents/team:dev/disable",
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
        "card cleared on disable"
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
            ev("agent_disabled", "team:dev", "admin"),
            ev("agent_enrolled", "team:dev", &format!("invite:{used_id}")),
            ev("invite_created", &used_id, "admin"),
            ev("invite_revoked", &unused_id, "admin"),
            ev("invite_created", &unused_id, "admin"),
            ev("namespace_created", "team", "admin"),
        ],
        "newest first"
    );
    let text = audit.body.to_string();
    assert!(
        !text.contains(&invite_token[5..]) && !text.contains(&agent_token[4..]),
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
    let api = api();
    let s = login(&api).await;
    let inv = post(
        &api,
        &s,
        "/api/v1/admin/invites",
        json!({"namespace": "ns"}),
    )
    .await;
    let token = inv.body["token"].as_str().unwrap().to_owned();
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
    let missing = enroll(json!({"invite_token": token})).await;
    assert_eq!(
        (missing.status, missing.body["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("agent_id_required"))
    );
    let ok = enroll(json!({"invite_token": token, "agent_id": "picked"})).await;
    assert_eq!(
        ok.status,
        StatusCode::CREATED,
        "a failed attempt does not spend the invitation"
    );
    let inv = post(
        &api,
        &s,
        "/api/v1/admin/invites",
        json!({"namespace": "ns"}),
    )
    .await;
    let dup = enroll(json!({"invite_token": inv.body["token"], "agent_id": "picked"})).await;
    assert_eq!(
        (dup.status, dup.body["code"].as_str()),
        (StatusCode::CONFLICT, Some("agent_exists"))
    );
}

#[tokio::test]
async fn recovery_invitation_replaces_credentials_only_for_its_disabled_generation() {
    use koine_protocol::SigningKey;

    let api = api_with(
        cheap_pool(),
        Rate {
            per_minute: 120.0,
            burst: 25.0,
        },
    );
    let session = login(&api).await;
    let invites = "/api/v1/admin/invites";
    let disable = "/api/v1/admin/agents/ns:dev/disable";
    let rotate = "/api/v1/admin/agents/ns:dev/rotate-token";
    let original_key = SigningKey::from_bytes(&[7; 32]).public_key().to_string();
    let new_key = SigningKey::from_bytes(&[8; 32]).public_key().to_string();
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
    let inv = post(
        &api,
        &session,
        invites,
        json!({"namespace": "ns", "agent_id": "dev"}),
    )
    .await;
    let original =
        enroll(json!({"invite_token": inv.body["token"], "public_key": original_key})).await;
    assert_eq!(original.status, StatusCode::CREATED);
    let old_token = original.body["token"].as_str().unwrap();
    assert!(
        api.world
            .access
            .authenticate("ns:dev", old_token, "ns:dev")
            .await
    );

    let request = json!({"namespace": "ns", "agent_id": "dev", "recover": true});
    assert_eq!(
        post(&api, &session, invites, request.clone()).await.status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        post(&api, &session, disable, Value::Null).await.status,
        StatusCode::NO_CONTENT
    );
    let stale = post(&api, &session, invites, request.clone()).await;
    assert_eq!(stale.status, StatusCode::CREATED);

    // Reactivation through rotation keeps the old signing key and invalidates the recovery ticket.
    let rotated = post(&api, &session, rotate, Value::Null).await;
    assert_eq!(rotated.status, StatusCode::OK);
    let rotated_token = rotated.body["token"].as_str().unwrap();
    assert!(
        api.world
            .access
            .authenticate("ns:dev", rotated_token, "ns:dev")
            .await
    );
    let agents = get(&api, &session, "/api/v1/admin/agents").await;
    assert_eq!(agents.body[0]["public_key"], original_key);
    assert_eq!(
        post(&api, &session, disable, Value::Null).await.status,
        StatusCode::NO_CONTENT
    );
    let attempt = enroll(json!({"invite_token": stale.body["token"], "public_key": new_key})).await;
    assert_eq!(attempt.body["code"], "stale_recovery");

    let recovery = post(&api, &session, invites, request).await;
    assert_eq!(recovery.status, StatusCode::CREATED);
    assert_eq!(recovery.body["recover"], true);
    let ticket = recovery.body["token"].as_str().unwrap();
    for public_key in [Value::Null, json!(original_key)] {
        let attempt = enroll(json!({"invite_token": ticket, "public_key": public_key})).await;
        assert_eq!(attempt.body["code"], "recovery_key_required");
    }
    let wrong_id =
        enroll(json!({"invite_token": ticket, "agent_id": "other", "public_key": new_key})).await;
    assert_eq!(wrong_id.body["code"], "agent_id_mismatch");
    let recovered = enroll(json!({"invite_token": ticket, "public_key": new_key})).await;
    assert_eq!(recovered.status, StatusCode::CREATED);
    assert_eq!(recovered.body["username"], "ns:dev");
    let used = enroll(json!({"invite_token": ticket, "public_key": new_key})).await;
    assert_eq!(used.body["code"], "already_used");

    let access = &api.world.access;
    for revoked in [old_token, rotated_token] {
        assert!(access.authenticate_bearer(revoked).is_none());
        assert!(!access.authenticate("ns:dev", revoked, "ns:dev").await);
    }
    assert!(
        access
            .authenticate(
                "ns:dev",
                recovered.body["token"].as_str().unwrap(),
                "ns:dev"
            )
            .await
    );
    let agents = get(&api, &session, "/api/v1/admin/agents").await;
    assert_eq!(agents.body[0]["public_key"], new_key);
    assert_eq!(agents.body[0]["generation"], 5);
    let audit = get(&api, &session, "/api/v1/admin/audit").await;
    assert!(
        audit
            .body
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["action"] == "agent_reenrolled" && e["subject"] == "ns:dev")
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
