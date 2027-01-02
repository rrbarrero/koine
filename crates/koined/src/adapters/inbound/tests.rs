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

mod allow_rules;
mod asked_open;
mod confirmations;
mod pictures;
mod proposals;
mod questions;
mod reopen;
mod waiting;

use super::rate_limit::{Cidr, HttpLimits};
use super::{PublicState, mqtt_hook, public_router};
use crate::app::admin::{Admin, DEFAULT_LOGIN_FAILURES};
use crate::app::enroll::Enrollment;
use crate::app::passwords::{PasswordPool, PoolConfig};
use crate::app::tests::{INTERNAL_PASSWORD, World};
use crate::domain::rate::Rate;
use crate::domain::totp::{self, TotpSecret};
use crate::ports::{Clock, Store};
use crate::testing::CountingRandom;

const ADMIN_PASSWORD: &str = "correct horse battery staple";
const PROXY: &str = "172.30.0.10";

/// The test administrator's second-factor secret.
fn admin_totp() -> TotpSecret {
    TotpSecret::from_bytes([42; 20])
}

impl Api {
    /// The current code of `secret`, one step after the last one used (a
    /// code works only once).
    fn next_code(&self, secret: &TotpSecret) -> String {
        self.world
            .clock
            .advance(chrono::Duration::seconds(totp::STEP_SECS));
        secret.code(totp::step(self.world.clock.now()))
    }
}

struct Api {
    world: World,
    public: Router,
    internal: Router,
    pool: Arc<PasswordPool>,
    cards: Arc<crate::testing::FakeCards>,
    live: Arc<crate::app::live::LiveCards>,
    operator: Arc<crate::app::operator::Operator>,
    operator_bus: Arc<crate::testing::FakeOperatorBus>,
    objects: Arc<crate::testing::MemoryObjects>,
    group_bus: Arc<crate::testing::FakeGroupBus>,
    groups: Arc<crate::app::groups::WorkingGroups>,
    telemetry: Arc<crate::app::telemetry::Telemetry>,
    task_notices: std::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<crate::app::tasks::Notice>>,
    confirmations: Arc<crate::app::confirmations::Confirmations>,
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
    api_full(pool, per_ip, 1024)
}

/// With a file store that takes files up to `max_file` bytes.
fn api_full(pool: PoolConfig, per_ip: Rate, max_file: u64) -> Api {
    let world = World::new();
    let pool = Arc::new(PasswordPool::new(pool));
    let random = Arc::new(CountingRandom::default());
    let cards = Arc::new(crate::testing::FakeCards::default());
    let live = Arc::new(crate::app::live::LiveCards::default());
    let admin = Arc::new(Admin::new(
        world.store.clone(),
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
    admin.bootstrap_totp("admin", &admin_totp()).unwrap();
    let objects = Arc::new(crate::testing::MemoryObjects::default());
    let attachments = Arc::new(crate::app::attachments::Attachments::new(
        world.store.clone(),
        objects.clone(),
        world.clock.clone(),
        max_file,
        chrono::Duration::days(7),
    ));
    let operator_bus = Arc::new(crate::testing::FakeOperatorBus::new(live.clone()));
    let operator = Arc::new(
        crate::app::operator::Operator::new(
            world.store.clone(),
            world.clock.clone(),
            &CountingRandom::default(),
            operator_bus.clone(),
            live.clone(),
            Some(attachments.clone()),
            "test".into(),
        )
        .unwrap(),
    );
    let group_bus = Arc::new(crate::testing::FakeGroupBus::default());
    let groups = Arc::new(crate::app::groups::WorkingGroups::new(
        world.store.clone(),
        world.clock.clone(),
        group_bus.clone(),
    ));
    let telemetry = Arc::new(crate::app::telemetry::Telemetry::new(
        Arc::new(crate::adapters::outbound::sqlite::SqliteStore::in_memory().unwrap()),
        world.clock.clone(),
        true,
        crate::app::telemetry::Retention::default(),
    ));
    let (task_tx, task_rx) = tokio::sync::mpsc::unbounded_channel();
    let tasks = Arc::new(crate::app::tasks::Tasks::new(
        world.store.clone(),
        world.store.clone(),
        world.clock.clone(),
        live.clone(),
        crate::domain::task::TaskLimits::default(),
        task_tx,
    ));
    let confirmations = Arc::new(
        crate::app::confirmations::Confirmations::new(
            Arc::new(ConfirmationsOf(world.store.clone())),
            world.clock.clone(),
            live.clone(),
            crate::domain::confirmation::Keep::Full,
            30,
        )
        .with_audit(world.store.clone()),
    );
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
        attachments: Some(attachments),
        live: live.clone(),
        operator: operator.clone(),
        groups: groups.clone(),
        rosters: Arc::new(crate::app::roster::Rosters::new(
            world.store.clone(),
            group_bus.clone(),
        )),
        favorites: Arc::new(crate::app::favorites::Favorites::new(
            world.store.clone(),
            world.clock.clone(),
        )),
        starred: Arc::new(crate::app::starred::Starred::new(
            world.store.clone(),
            world.clock.clone(),
        )),
        host_labels: Arc::new(crate::app::host_labels::HostLabels::new(
            world.store.clone(),
            world.clock.clone(),
            live.clone(),
        )),
        push: true,
        public_host: "bus.example.com".into(),
        telemetry: telemetry.clone(),
        reserves: Arc::new(crate::app::reserves::Reserves::new(
            Arc::new(crate::adapters::outbound::sqlite::SqliteStore::in_memory().unwrap()),
            world.store.clone(),
            world.clock.clone(),
        )),
        tasks,
        confirmations: confirmations.clone(),
        waiting: Arc::new(crate::app::waiting::Waiting::new(
            live.clone(),
            world.clock.clone(),
        )),
        norms: Arc::new(crate::app::norms::Norms::new(
            world.store.clone(),
            world.store.clone(),
            world.clock.clone(),
        )),
        proposals: Arc::new(crate::app::proposals::Proposals::new(
            world.store.clone(),
            world.store.clone(),
            world.clock.clone(),
            live.clone(),
            operator.clone(),
        )),
    });
    Api {
        public: public_router(state),
        internal: mqtt_hook::router(world.access.clone(), Arc::default()),
        world,
        pool,
        cards,
        live,
        operator,
        operator_bus,
        objects,
        group_bus,
        groups,
        telemetry,
        task_notices: std::sync::Mutex::new(task_rx),
        confirmations,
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

/// Sends a raw body; returns status and body bytes.
async fn call_raw(
    router: &Router,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    content_type: &str,
    body: Vec<u8>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", content_type);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let mut req = req.body(Body::from(body)).unwrap();
    let peer: SocketAddr = "203.0.113.1:40000".parse().unwrap();
    req.extensions_mut().insert(ConnectInfo(peer));
    let resp = router.clone().oneshot(req).await.unwrap();
    let (status, headers) = (resp.status(), resp.headers().clone());
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, headers, bytes.to_vec())
}

const BOUNDARY: &str = "koine-test-boundary";

/// A multipart form with `text` and one `file` field per file.
fn form(text: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut body =
        format!("--{BOUNDARY}\r\ncontent-disposition: form-data; name=\"text\"\r\n\r\n{text}\r\n")
            .into_bytes();
    for (name, data) in files {
        body.extend_from_slice(
            format!(
                "--{BOUNDARY}\r\ncontent-disposition: form-data; name=\"file\"; filename=\"{name}\"\r\ncontent-type: application/octet-stream\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(data);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    body
}

struct Session {
    cookie: String,
    csrf: String,
    /// The answer that opened it.
    body: Value,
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
    assert_eq!(r.body["step"], "code", "{:?}", r.body);
    assert!(r.headers.get("set-cookie").is_none(), "no session yet");
    let code = api.next_code(&admin_totp());
    second_factor(api, r.body["ticket"].as_str().unwrap(), &code).await
}

/// Completes a sign-in; asserts it succeeds.
async fn second_factor(api: &Api, ticket: &str, code: &str) -> Session {
    let r = call(
        &api.public,
        "POST",
        "/api/v1/auth/totp",
        "203.0.113.1",
        &[],
        json!({"ticket": ticket, "code": code}),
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
        body: r.body,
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

/// The record in the tests' store.
struct ConfirmationsOf(Arc<crate::app::tests::CountingStore>);

impl std::ops::Deref for ConfirmationsOf {
    type Target = crate::adapters::outbound::sqlite::SqliteStore;
    fn deref(&self) -> &Self::Target {
        &self.0.inner
    }
}

impl crate::ports::ConfirmationStore for ConfirmationsOf {
    fn save_confirmation(
        &self,
        new: &crate::domain::confirmation::Confirmation,
    ) -> Result<(), crate::ports::StoreError> {
        (**self).save_confirmation(new)
    }
    fn confirmation(
        &self,
        id: &str,
    ) -> Result<Option<crate::domain::confirmation::Confirmation>, crate::ports::StoreError> {
        (**self).confirmation(id)
    }
    fn confirmations(
        &self,
        since: chrono::DateTime<chrono::Utc>,
        agent: Option<&str>,
    ) -> Result<Vec<crate::domain::confirmation::Confirmation>, crate::ports::StoreError> {
        (**self).confirmations(since, agent)
    }
    fn waiting_confirmations(
        &self,
        since: chrono::DateTime<chrono::Utc>,
        agent: Option<&str>,
    ) -> Result<Vec<crate::domain::confirmation::Confirmation>, crate::ports::StoreError> {
        (**self).waiting_confirmations(since, agent)
    }
    fn prune_confirmations(
        &self,
        before: chrono::DateTime<chrono::Utc>,
        max: u32,
    ) -> Result<(), crate::ports::StoreError> {
        (**self).prune_confirmations(before, max)
    }
    fn quiet_confirmations(
        &self,
        agent: &koine_protocol::AgentIdentity,
        since: chrono::DateTime<chrono::Utc>,
        hidden: bool,
    ) -> Result<(), crate::ports::StoreError> {
        (**self).quiet_confirmations(agent, since, hidden)
    }
    fn grant_reader(
        &self,
        reader: &crate::domain::confirmation::ConfirmationReader,
    ) -> Result<(), crate::ports::StoreError> {
        (**self).grant_reader(reader)
    }
    fn remove_reader(&self, agent: &str) -> Result<bool, crate::ports::StoreError> {
        (**self).remove_reader(agent)
    }
    fn readers(
        &self,
    ) -> Result<Vec<crate::domain::confirmation::ConfirmationReader>, crate::ports::StoreError>
    {
        (**self).readers()
    }
    fn save_clear(
        &self,
        clear: &crate::domain::confirmation::ConfirmationClear,
    ) -> Result<(), crate::ports::StoreError> {
        (**self).save_clear(clear)
    }
    fn remove_clear(&self, id: &str) -> Result<bool, crate::ports::StoreError> {
        (**self).remove_clear(id)
    }
    fn clears(
        &self,
    ) -> Result<Vec<crate::domain::confirmation::ConfirmationClear>, crate::ports::StoreError> {
        (**self).clears()
    }
    fn told(
        &self,
        what: &str,
    ) -> Result<Option<chrono::DateTime<chrono::Utc>>, crate::ports::StoreError> {
        (**self).told(what)
    }
    fn set_told(
        &self,
        what: &str,
        at: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<(), crate::ports::StoreError> {
        (**self).set_told(what, at)
    }
    fn quiet_of(
        &self,
        agent: &str,
    ) -> Result<Option<(chrono::DateTime<chrono::Utc>, bool)>, crate::ports::StoreError> {
        (**self).quiet_of(agent)
    }
    fn unseen_confirmations(
        &self,
        since: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<crate::ports::UnseenConfirmations>, crate::ports::StoreError> {
        (**self).unseen_confirmations(since)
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

/// Signs in with the password only; returns the answer.
async fn password_step(api: &Api) -> Resp {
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
    assert!(
        r.headers.get("set-cookie").is_none(),
        "a password alone opens no session"
    );
    assert_eq!(r.headers["cache-control"], "no-store");
    r
}

/// Tries a code; returns the status.
async fn try_code(api: &Api, ticket: &str, code: &str) -> StatusCode {
    call(
        &api.public,
        "POST",
        "/api/v1/auth/totp",
        "203.0.113.1",
        &[],
        json!({"ticket": ticket, "code": code}),
    )
    .await
    .status
}

/// `(action, subject, actor)` of the newest `n` audit events.
async fn latest_events(api: &Api, s: &Session, n: usize) -> Vec<(String, String, String)> {
    let audit = call(
        &api.public,
        "GET",
        "/api/v1/admin/audit",
        "203.0.113.1",
        &s.read(),
        Value::Null,
    )
    .await;
    audit.body.as_array().unwrap()[..n]
        .iter()
        .map(|e| {
            let f = |k: &str| e[k].as_str().unwrap().to_owned();
            (f("action"), f("subject"), f("actor"))
        })
        .collect()
}

fn ev(a: &str, s: &str, by: &str) -> (String, String, String) {
    (a.to_owned(), s.to_owned(), by.to_owned())
}

#[tokio::test]
async fn the_second_factor_is_set_up_at_first_sign_in() {
    let api = api();
    assert!(crate::app::admin::reset_totp(&*api.world.store, &*api.world.clock, "admin").unwrap());

    let r = password_step(&api).await;
    assert_eq!(r.body["step"], "enroll");
    let ticket = r.body["ticket"].as_str().unwrap();
    let secret = TotpSecret::parse_base32(r.body["secret"].as_str().unwrap()).unwrap();
    let uri = r.body["uri"].as_str().unwrap();
    assert!(
        uri.starts_with("otpauth://totp/koine%20%28bus.example.com%29:admin?secret="),
        "{uri}"
    );
    assert!(
        r.body["qr"]
            .as_str()
            .unwrap()
            .starts_with("data:image/svg+xml;base64,")
    );
    // Nothing is stored until a code proves the app has the secret.
    assert!(api.world.store.admin_totp("admin").unwrap().is_none());

    assert_eq!(
        try_code(&api, ticket, "000000").await,
        StatusCode::UNAUTHORIZED
    );
    let code = api.next_code(&secret);
    let s = second_factor(&api, ticket, &code).await;
    assert_eq!(s.body["username"], "admin");
    let codes: Vec<String> = s.body["recovery_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(codes.len(), 10);
    assert_eq!(
        api.world.store.admin_totp("admin").unwrap(),
        Some(secret.clone())
    );

    // From now on the password leads to a code, and the secret is not shown.
    let r = password_step(&api).await;
    assert_eq!(r.body["step"], "code");
    assert!(r.body.get("secret").is_none());
    let ticket = r.body["ticket"].as_str().unwrap();
    // A recovery code works once, in any case or spacing.
    let s2 = second_factor(&api, ticket, &codes[0].to_uppercase().replace('-', " ")).await;
    assert_eq!(s2.body["recovery_left"], 9);
    assert!(s2.body["recovery_codes"].as_array().unwrap().is_empty());
    let r = password_step(&api).await;
    let ticket = r.body["ticket"].as_str().unwrap();
    assert_eq!(
        try_code(&api, ticket, &codes[0]).await,
        StatusCode::UNAUTHORIZED
    );

    assert_eq!(
        latest_events(&api, &s2, 5).await,
        [
            ev("login_code_failed", "203.0.113.1", "admin"),
            ev("login", "203.0.113.1", "admin"),
            ev("recovery_code_used", "203.0.113.1", "admin"),
            ev("login", "203.0.113.1", "admin"),
            ev("totp_enrolled", "admin", "admin"),
        ]
    );
}

#[tokio::test]
async fn a_code_works_once_and_a_sign_in_expires() {
    let api = api_with(
        cheap_pool(),
        Rate {
            per_minute: 1000.0,
            burst: 1000.0,
        },
    );
    let secret = admin_totp();
    let r = password_step(&api).await;
    let code = api.next_code(&secret);
    second_factor(&api, r.body["ticket"].as_str().unwrap(), &code).await;

    // The same code cannot open a second session, even with the password.
    let r = password_step(&api).await;
    let ticket = r.body["ticket"].as_str().unwrap().to_owned();
    assert_eq!(
        try_code(&api, &ticket, &code).await,
        StatusCode::UNAUTHORIZED
    );
    // A code from two steps ago or ahead is refused too.
    let now = totp::step(api.world.clock.now());
    for step in [now - 2, now + 2] {
        assert_eq!(
            try_code(&api, &ticket, &secret.code(step)).await,
            StatusCode::UNAUTHORIZED
        );
    }
    // The next step's code works (clock drift).
    second_factor(&api, &ticket, &secret.code(now + 1)).await;
    // A finished sign-in cannot be reused.
    assert_eq!(
        try_code(&api, &ticket, &secret.code(now + 1)).await,
        StatusCode::UNAUTHORIZED
    );

    // A sign-in left waiting expires.
    let r = password_step(&api).await;
    let ticket = r.body["ticket"].as_str().unwrap();
    api.world.clock.advance(chrono::Duration::minutes(6));
    let code = api.next_code(&secret);
    assert_eq!(
        try_code(&api, ticket, &code).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        try_code(&api, "made-up", &code).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn wrong_codes_count_as_failed_logins() {
    let api = api_with(
        cheap_pool(),
        Rate {
            per_minute: 1000.0,
            burst: 1000.0,
        },
    );
    let r = password_step(&api).await;
    let ticket = r.body["ticket"].as_str().unwrap();
    for _ in 0..5 {
        assert_eq!(
            try_code(&api, ticket, "000000").await,
            StatusCode::UNAUTHORIZED
        );
    }
    // Five wrong codes limit the user, even with the right password...
    let r = call(
        &api.public,
        "POST",
        "/api/v1/auth/login",
        "203.0.113.1",
        &[],
        json!({"username": "admin", "password": ADMIN_PASSWORD}),
    )
    .await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    // ...and end that sign-in: once the limit refills, its code is refused.
    api.world.clock.advance(chrono::Duration::minutes(1));
    let code = api.next_code(&admin_totp());
    assert_eq!(
        try_code(&api, ticket, &code).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn sign_out_is_audited_and_a_reset_asks_for_a_new_second_factor() {
    let api = api();
    let s = login(&api).await;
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

    assert!(crate::app::admin::reset_totp(&*api.world.store, &*api.world.clock, "admin").unwrap());
    assert!(!crate::app::admin::reset_totp(&*api.world.store, &*api.world.clock, "admin").unwrap());
    let r = password_step(&api).await;
    assert_eq!(r.body["step"], "enroll");
    let secret = TotpSecret::parse_base32(r.body["secret"].as_str().unwrap()).unwrap();
    let code = api.next_code(&secret);
    let s = second_factor(&api, r.body["ticket"].as_str().unwrap(), &code).await;
    assert_eq!(
        latest_events(&api, &s, 4).await,
        [
            ev("login", "203.0.113.1", "admin"),
            ev("totp_enrolled", "admin", "admin"),
            ev("totp_reset", "admin", "console"),
            ev("logout", "admin", "admin"),
        ]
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
            && String::from_utf8_lossy(&text).contains("koined_card_reads_short_total 0")
            && String::from_utf8_lossy(&text).contains("koined_cards_missed_total 0")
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
        wake: false,
        group_modes: false,
        norms: false,
        for_user: false,
        prompts: false,
        approvals: Vec::new(),
        launcher: None,
        quota: None,
        os: None,
        arch: None,
        last_failure: None,
        quota_pause: None,
        watches: Vec::new(),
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

/// What the screen sends to an agent goes whole: 20,000 requests and the
/// log of a full period as a file; past the file store's maximum, the
/// operator is told what to do.
#[tokio::test]
async fn a_whole_period_goes_to_an_agent_as_one_file() {
    use crate::app::live::CardChange;
    use koine_protocol::{AgentCard, AgentId, AgentKind};
    let api = api_full(
        cheap_pool(),
        super::rate_limit::DEFAULT_PER_IP,
        8 * 1024 * 1024,
    );
    let s = login(&api).await;
    assert_eq!(
        post(&api, &s, "/api/v1/admin/namespaces", json!({"name": "obs"}))
            .await
            .status,
        StatusCode::CREATED
    );
    let (_, _, machine) = enroll_machine(&api, &s, "obs", "host").await;
    assert_eq!(
        provision(&api, &machine, "host-codex", 21).await.status,
        StatusCode::CREATED
    );
    api.live.apply(CardChange::Updated(Box::new(AgentCard {
        id: AgentId::parse("host-codex").unwrap(),
        alias: None,
        namespace: koine_protocol::Namespace::parse("obs").unwrap(),
        kind: AgentKind::Codex,
        host: "host".into(),
        cwd: "/w".into(),
        description: String::new(),
        online: true,
        since: chrono::DateTime::UNIX_EPOCH,
        version: String::new(),
        public_key: None,
        wake: false,
        group_modes: false,
        norms: false,
        for_user: false,
        prompts: false,
        approvals: Vec::new(),
        launcher: None,
        quota: None,
        os: None,
        arch: None,
        last_failure: None,
        quota_pause: None,
        watches: Vec::new(),
    })));
    // A week's log: 6 MB of lines, as the panel writes it.
    let log: String = (0..60_000).map(|i| format!("- {i:05} `cargo test -q -p koine --lib update -- --test-threads=4` at 10:42, approved\n")).collect();
    assert!(log.len() > 5_000_000, "{}", log.len());
    let ids: Vec<String> = (0..20_000).map(|i| format!("cf-{i:032x}")).collect();
    let body = json!({"to": "obs:host-codex", "text": "These 20000 requests keep coming to me.", "ids": ids,
        "file": {"name": "requests-2026-12-31.md", "text": log}});
    let sent = post(&api, &s, "/api/v1/admin/confirmations/fix", body).await;
    assert_eq!(sent.status, StatusCode::NO_CONTENT, "{}", sent.body);
    let delivered = api.operator_bus.delivered.lock().unwrap().clone();
    let (_, env) = delivered.last().expect("the agent got a message");
    assert_eq!(env.attachments.len(), 1, "one file");
    let whole = api
        .objects
        .objects
        .lock()
        .unwrap()
        .values()
        .any(|o| o.len() == log.len());
    assert!(whole, "the whole file is in the store");
    // Past the store's maximum: what to do, not a status.
    let big: String = "x".repeat(9 * 1024 * 1024);
    let refused = post(
        &api,
        &s,
        "/api/v1/admin/confirmations/fix",
        json!({"to": "obs:host-codex", "text": "t", "file": {"name": "r.md", "text": big}}),
    )
    .await;
    assert_eq!(refused.status, StatusCode::PAYLOAD_TOO_LARGE);
    let said = refused.body["error"].as_str().unwrap();
    assert!(
        said.contains("Choose a shorter period or one agent"),
        "{said}"
    );
    // A bridge's report keeps the router's small limit.
    let enrolled = provision(&api, &machine, "host-two", 22).await;
    let bearer = format!("Bearer {}", enrolled.body["token"].as_str().unwrap());
    let report = call(
        &api.public,
        "POST",
        "/api/v1/confirmations",
        "198.51.100.2",
        &[("authorization", bearer.as_str())],
        json!({"pad": "y".repeat(64 * 1024)}),
    )
    .await;
    assert_eq!(report.status, StatusCode::PAYLOAD_TOO_LARGE);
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
            ev("login", "203.0.113.1", "admin"),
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

/// Next event that is not the notice of a change in the confirmations: it
/// comes with the approvals' ones, before or after them.
async fn next_but_confirmations(body: &mut Body) -> (String, Value) {
    loop {
        let event = next_event(body).await.unwrap();
        if event.0 != "confirmations" {
            return event;
        }
    }
}

/// Next server-sent event (`event`, `data`), skipping keep-alive comments.
/// Data that is not JSON, as in `changed`, comes as text.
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
                payload = Some(serde_json::from_str(v).unwrap_or_else(|_| json!(v)));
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
        next_event(&mut body).await.unwrap(),
        ("approvals".to_owned(), json!([]))
    );
    assert_eq!(
        next_event(&mut body).await.unwrap(),
        ("host_labels".to_owned(), json!([]))
    );
    assert_eq!(
        next_event(&mut body).await.unwrap(),
        ("favorites".to_owned(), json!([]))
    );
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
        ("/fonts/figtree.woff2", "font/woff2"),
        ("/fonts/martian-mono.woff2", "font/woff2"),
        // Without a session: a new machine runs it first.
        ("/install.sh", "text/x-shellscript"),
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
async fn the_operator_sees_the_files_between_agents_and_deletes_them() {
    use sha2::Digest;
    let api = api();
    let s = login(&api).await;
    let a = api.world.agent("ns", "a").await;
    let b = api.world.agent("ns", "b").await;
    let sha = hex::encode(sha2::Sha256::digest(b"hola"));
    for who in [&a, &b] {
        assert_eq!(
            put_attachment(&api, &who.token, "4", &sha, b"hola").await,
            StatusCode::CREATED
        );
    }
    let list = "/api/v1/admin/attachments";
    let r = call(&api.public, "GET", list, PANEL_PEER, &[], Value::Null).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let from = || async {
        let files = get(&api, &s, list).await.body["files"].clone();
        let files = files.as_array().unwrap().iter();
        files
            .map(|f| f["from"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(from().await, ["a", "b"]);
    let file = get(&api, &s, list).await.body["files"][0].clone();
    assert_eq!(
        (&file["name"], &file["size"], &file["in_task"]),
        (&json!("f.bin"), &json!(4), &json!(false))
    );

    let delete = "/api/v1/admin/attachments/delete";
    let keys = json!({ "keys": [file["key"], "koine/ns/a/m1/none", "what"] });
    let r = call(
        &api.public,
        "POST",
        delete,
        PANEL_PEER,
        &s.read(),
        keys.clone(),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "CSRF is required");
    assert_eq!(from().await.len(), 2);
    let r = post(&api, &s, delete, keys).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body, json!({ "deleted": 1, "failed": [] }));
    assert_eq!(from().await, ["b"]);
    let url = format!("/api/v1/attachments/{}", file["key"].as_str().unwrap());
    let bearer = format!("Bearer {}", a.token);
    let auth = [("authorization", bearer.as_str())];
    let (status, _, _) = call_raw(
        &api.public,
        "GET",
        &url,
        &auth,
        "application/json",
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "nor its own sender");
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

    let write = s.write();
    let remove = || {
        call(
            &api.public,
            "DELETE",
            "/api/v1/admin/machines/ns:ser5",
            p,
            &write,
            Value::Null,
        )
    };
    assert_eq!(
        remove().await.status,
        StatusCode::CONFLICT,
        "only a disabled machine is deleted"
    );
    // Its agent is connected from another host (the hostname changed):
    // disabling the machine says so, and cuts nothing, until it is named.
    let mut moved = panel_card("ns", "ser5-claude-koine", true);
    moved.host = "ser5-new".into();
    let moved_id = moved.identity();
    api.cards
        .cards
        .lock()
        .unwrap()
        .insert(moved_id.clone(), moved);
    api.cards.alive.lock().unwrap().insert(moved_id.clone());
    let disable = |body: Value| {
        call(
            &api.public,
            "POST",
            "/api/v1/admin/machines/ns:ser5/disable",
            p,
            &write,
            body,
        )
    };
    let held = disable(Value::Null).await;
    assert_eq!(held.status, StatusCode::CONFLICT);
    assert_eq!(
        held.body["online"],
        json!([{"id": "ns:ser5-claude-koine", "alias": "faro", "host": "ser5-new"}])
    );
    let held = disable(json!({"disconnect": ["ns:ser5-manual"]})).await;
    assert_eq!(
        held.status,
        StatusCode::CONFLICT,
        "naming another agent is not enough"
    );
    let store = &api.world.store;
    let id = |s: &str| koine_protocol::AgentIdentity::parse(s).unwrap();
    assert!(store.machine(&id("ns:ser5")).unwrap().unwrap().enabled);
    assert!(
        acc.authenticate("ns:ser5-claude-koine", &renewed, "ns:ser5-claude-koine")
            .await,
        "nothing is cut while it is refused"
    );
    // A broker that cannot be asked refuses too.
    *api.cards.broken.lock().unwrap() = true;
    assert_eq!(disable(Value::Null).await.status, StatusCode::BAD_GATEWAY);
    *api.cards.broken.lock().unwrap() = false;
    let off = disable(json!({"disconnect": ["ns:ser5-claude-koine"]})).await;
    assert_eq!(off.status, StatusCode::NO_CONTENT);
    api.cards.alive.lock().unwrap().remove(&moved_id);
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

    // An agent reactivated after the machine was disabled may be connected
    // again: deleting the machine names it and deletes nothing.
    let back = call(
        &api.public,
        "POST",
        "/api/v1/admin/agents/ns:ser5-claude-koine/rotate-token",
        p,
        &write,
        Value::Null,
    )
    .await;
    assert_eq!(back.status, StatusCode::OK);
    api.cards.alive.lock().unwrap().insert(moved_id.clone());
    let held = remove().await;
    assert_eq!(held.status, StatusCode::CONFLICT);
    assert!(
        held.body["error"]
            .as_str()
            .unwrap()
            .contains("ns:ser5-claude-koine"),
        "{:?}",
        held.body
    );
    assert!(store.agent(&id("ns:ser5-claude-koine")).unwrap().is_some());
    assert!(store.machine(&id("ns:ser5")).unwrap().is_some());
    let cut = call(
        &api.public,
        "POST",
        "/api/v1/admin/agents/ns:ser5-claude-koine/disable",
        p,
        &write,
        Value::Null,
    )
    .await;
    assert_eq!(cut.status, StatusCode::NO_CONTENT);
    api.cards.alive.lock().unwrap().remove(&moved_id);

    // Deleting it takes the agents it created, and nothing else.
    assert_eq!(remove().await.status, StatusCode::NO_CONTENT);
    assert!(store.machine(&id("ns:ser5")).unwrap().is_none());
    assert!(store.agent(&id("ns:ser5-claude-koine")).unwrap().is_none());
    assert!(store.agent(&id("ns:ser5-manual")).unwrap().is_some());
    assert_eq!(remove().await.status, StatusCode::NOT_FOUND);
    let audit = call(
        &api.public,
        "GET",
        "/api/v1/admin/audit?limit=2",
        p,
        &s.read(),
        Value::Null,
    )
    .await;
    let actions: Vec<_> = audit
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["action"].as_str().unwrap(),
                e["subject"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        actions,
        [
            ("machine_deleted", "ns:ser5"),
            ("agent_deleted", "ns:ser5-claude-koine")
        ]
    );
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

#[tokio::test]
async fn the_panel_writes_to_an_online_agent_and_reads_its_replies() {
    use crate::app::live::CardChange;
    use koine_protocol::{AgentCard, AgentId, AgentKind, Envelope, MessageId, SigningKey};

    let api = api();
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
    let bob = provision(&api, &machine, "m-bob", 9).await;
    let bob_token = bob.body["token"].as_str().unwrap().to_owned();
    let bob_key = SigningKey::from_bytes(&[9; 32]);
    let mut card = AgentCard {
        id: AgentId::parse("m-bob").unwrap(),
        alias: None,
        namespace: koine_protocol::Namespace::parse("team").unwrap(),
        kind: AgentKind::Codex,
        host: "m".into(),
        cwd: "/w".into(),
        description: String::new(),
        online: true,
        since: chrono::DateTime::UNIX_EPOCH,
        version: String::new(),
        public_key: Some(bob_key.public_key()),
        wake: false,
        group_modes: false,
        norms: false,
        for_user: false,
        prompts: false,
        approvals: Vec::new(),
        launcher: None,
        quota: None,
        os: None,
        arch: None,
        last_failure: None,
        quota_pause: None,
        watches: Vec::new(),
    };
    api.live.apply(CardChange::Updated(Box::new(card.clone())));
    let uri = "/api/v1/admin/conversations/team:m-bob";
    let ct = format!("multipart/form-data; boundary={BOUNDARY}");
    let send = |headers: Vec<(&'static str, String)>, body: Vec<u8>| {
        let (router, ct) = (api.public.clone(), ct.clone());
        async move {
            let headers: Vec<(&str, &str)> =
                headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
            call_raw(&router, "POST", uri, &headers, &ct, body).await
        }
    };
    let write: Vec<(&'static str, String)> = vec![
        ("cookie", s.cookie.clone()),
        ("x-koine-csrf", s.csrf.clone()),
    ];

    let (status, _, _) = send(vec![("cookie", s.cookie.clone())], form("hola", &[])).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "CSRF is required");
    let (status, _, body) = send(write.clone(), form("hola", &[("notes.txt", b"abc")])).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let sent: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        (sent["direction"].as_str(), sent["by"].as_str()),
        (Some("sent"), Some("admin"))
    );
    let (env_ns, env) = api.operator_bus.delivered.lock().unwrap()[0].clone();
    assert_eq!(env_ns.as_str(), "team");
    assert!(env.from.is_operator());
    assert!(
        !env.wake,
        "a card without wake keeps the original signature"
    );
    assert_eq!(env.to.as_ref().unwrap().as_str(), "m-bob");
    let op = koine_protocol::AgentIdentity::parse("team:operator").unwrap();
    let op_card = api.live.get(&op).expect("the card went out first");
    assert_eq!(op_card.public_key.unwrap().verify(&env), Ok(()), "signed");
    // The agent fetches the file with its own token.
    let key = env.attachments[0].key.to_string();
    let bearer = format!("Bearer {bob_token}");
    let (status, _, data) = call_raw(
        &api.public,
        "GET",
        &format!("/api/v1/attachments/{key}"),
        &[("authorization", bearer.as_str())],
        "application/json",
        Vec::new(),
    )
    .await;
    assert_eq!(
        (status, data.as_slice()),
        (StatusCode::OK, b"abc".as_slice())
    );

    let (status, _, _) = send(write.clone(), form("", &[])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "empty");
    let (status, _, _) = send(write.clone(), form("big", &[("big.bin", &[0; 2048])])).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    card.online = false;
    api.live.apply(CardChange::Updated(Box::new(card.clone())));
    let (status, _, _) = send(write.clone(), form("hola", &[])).await;
    assert_eq!(status, StatusCode::CONFLICT, "offline");

    // Bob answers; a copy of the same delivery and a forgery follow.
    let reply = |id: &str, key: &SigningKey| {
        let mut e = Envelope {
            id: MessageId::parse(id).unwrap(),
            from: AgentId::parse("m-bob").unwrap(),
            to: Some(AgentId::operator()),
            group: None,
            wake: false,
            fyi: false,
            for_user: None,
            text: format!("reply {id}"),
            in_reply_to: Some(env.id.clone()),
            hops: 1,
            sent_at: chrono::DateTime::UNIX_EPOCH,
            attachments: Vec::new(),
            signature: None,
            launch: None,
        };
        key.sign(&mut e);
        serde_json::to_vec(&e).unwrap()
    };
    let inbox = "koine/v1/team/agents/operator/inbox";
    let mut feed = api.operator.subscribe();
    api.operator.receive(inbox, &reply("r1", &bob_key));
    api.operator.receive(inbox, &reply("r1", &bob_key));
    api.operator
        .receive(inbox, &reply("r2", &SigningKey::from_bytes(&[7; 32])));
    api.operator
        .receive("koine/v1/team/agents/m-bob/inbox", &reply("r3", &bob_key));
    assert_eq!(feed.try_recv().unwrap().envelope.id.as_str(), "r1");
    assert_eq!(feed.try_recv().unwrap().envelope.id.as_str(), "r2");
    assert!(feed.try_recv().is_err(), "the copy is not announced");

    let r = call(
        &api.public,
        "GET",
        uri,
        "203.0.113.1",
        &s.read(),
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body["attachments"], json!(true));
    // The list of chats: bob's two replies are unread until marked read.
    let unread = |body: &Value| {
        body["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["peer"] == "team:m-bob")
            .map(|c| c["unread"].clone())
    };
    let chats = get(&api, &s, "/api/v1/admin/conversations").await;
    assert_eq!(chats.status, StatusCode::OK);
    assert_eq!(unread(&chats.body), Some(json!(2)));
    let bob = &chats.body["agents"][0];
    assert_eq!(bob["last_text"], "reply r2");
    assert_eq!(bob["last_direction"], "received");
    assert_eq!(bob["last_from"], "m-bob");
    assert_eq!(bob["last_files"], 0);
    let read = "/api/v1/admin/conversations/team:m-bob/read";
    let r2 = call(
        &api.public,
        "POST",
        read,
        PANEL_PEER,
        &s.read(),
        Value::Null,
    )
    .await;
    assert_eq!(r2.status, StatusCode::FORBIDDEN, "CSRF is required");
    assert_eq!(
        post(&api, &s, read, Value::Null).await.status,
        StatusCode::NO_CONTENT
    );
    let chats = get(&api, &s, "/api/v1/admin/conversations").await;
    assert_eq!(unread(&chats.body), Some(json!(0)));
    let messages = r.body["messages"].as_array().unwrap();
    let seen: Vec<_> = messages
        .iter()
        .map(|m| {
            (
                m["id"].as_str().unwrap(),
                m["direction"].as_str().unwrap(),
                m["verified"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            (env.id.as_str(), "sent", true),
            ("r1", "received", true),
            ("r2", "received", false),
        ]
    );

    let (status, headers, data) = call_raw(
        &api.public,
        "GET",
        &format!("/api/v1/admin/operator/files/{key}"),
        &s.read(),
        "application/json",
        Vec::new(),
    )
    .await;
    assert_eq!(
        (status, data.as_slice()),
        (StatusCode::OK, b"abc".as_slice())
    );
    assert!(
        headers["content-disposition"]
            .to_str()
            .unwrap()
            .contains("notes.txt")
    );
    let (status, _, _) = call_raw(
        &api.public,
        "GET",
        &format!("/api/v1/admin/operator/files/{key}"),
        &[],
        "application/json",
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let audit = api.world.store.recent_events(10).unwrap();
    assert_eq!(audit[0].action.as_str(), "message_sent");
    assert_eq!(audit[0].subject, "team:m-bob");
    assert!(api.objects.objects.lock().unwrap().contains_key(&key));

    card.online = true;
    card.wake = true;
    api.live.apply(CardChange::Updated(Box::new(card)));
    let (status, _, _) = send(write, form("responde recibido", &[])).await;
    assert_eq!(status, StatusCode::CREATED);
    let (_, wake) = api
        .operator_bus
        .delivered
        .lock()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert!(wake.wake, "direct chat wakes an agent that advertises it");
    assert_eq!(op_card.public_key.unwrap().verify(&wake), Ok(()));
}

#[tokio::test]
async fn the_operators_card_follows_the_namespaces() {
    let api = api();
    let ns = koine_protocol::Namespace::parse("ops").unwrap();
    api.world
        .store
        .create_namespace(&ns, "", chrono::DateTime::UNIX_EPOCH)
        .unwrap();
    api.operator.ensure_cards().await.unwrap();
    let default = koine_protocol::AgentIdentity::parse("ops:operator").unwrap();
    let card = api.live.get(&default).expect("published");
    assert!(card.online && card.public_key.is_some());
    let published = api.operator_bus.cards.lock().unwrap().len();
    api.operator.ensure_cards().await.unwrap();
    assert_eq!(
        api.operator_bus.cards.lock().unwrap().len(),
        published,
        "a current card is left alone"
    );
    api.world.store.delete_namespace(&ns).unwrap();
    api.operator.ensure_cards().await.unwrap();
    assert!(
        api.live.get(&default).is_none(),
        "cleared with its namespace"
    );
}

async fn put(api: &Api, s: &Session, uri: &str, body: Value) -> Resp {
    call(&api.public, "PUT", uri, PANEL_PEER, &s.write(), body).await
}

#[tokio::test]
async fn favorites_are_shared_announced_and_go_with_their_agent_or_group() {
    let api = api();
    let s = login(&api).await;
    post(
        &api,
        &s,
        "/api/v1/admin/namespaces",
        json!({"name": "team"}),
    )
    .await;
    let (_, _, machine) = enroll_machine(&api, &s, "team", "m").await;
    provision(&api, &machine, "m-bob", 1).await;
    post(
        &api,
        &s,
        "/api/v1/admin/groups",
        json!({"namespace": "team", "name": "payments"}),
    )
    .await;
    let bob = "/api/v1/admin/favorites/agent/team:m-bob";
    let payments = "/api/v1/admin/favorites/group/team:payments";
    let (fav_bob, fav_payments) = (
        json!({"kind": "agent", "id": "team:m-bob"}),
        json!({"kind": "group", "id": "team:payments"}),
    );

    let r = call(&api.public, "PUT", bob, PANEL_PEER, &s.read(), Value::Null).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "CSRF is required");
    assert_eq!(
        delete(&api, &[], bob).await.status,
        StatusCode::UNAUTHORIZED
    );
    for (uri, status) in [
        ("host/team:m-bob", StatusCode::BAD_REQUEST),
        ("agent/m-bob", StatusCode::BAD_REQUEST),
        ("group/team:Bad", StatusCode::BAD_REQUEST),
        ("agent/team:ghost", StatusCode::NOT_FOUND),
        ("group/team:ghost", StatusCode::NOT_FOUND),
    ] {
        let uri = format!("/api/v1/admin/favorites/{uri}");
        let r = put(&api, &s, &uri, Value::Null).await;
        assert_eq!(r.status, status, "{uri}");
    }

    let mut feed = open_feed(&api, &s.read()).await.into_body();
    for expected in ["snapshot", "approvals", "host_labels"] {
        assert_eq!(next_event(&mut feed).await.unwrap().0, expected);
    }
    let favorites = |list: Value| ("favorites".to_owned(), list);
    assert_eq!(next_event(&mut feed).await.unwrap(), favorites(json!([])));
    // Twice is once: the second changes nothing and is not announced.
    for uri in [bob, bob, payments] {
        let r = put(&api, &s, uri, Value::Null).await;
        assert_eq!(r.status, StatusCode::NO_CONTENT);
    }
    // Both were added at the same instant, so they come agents first.
    let both = json!([fav_bob, fav_payments]);
    assert_eq!(
        next_event(&mut feed).await.unwrap(),
        favorites(both.clone())
    );
    let listed = get(&api, &s, "/api/v1/admin/conversations").await;
    assert_eq!(listed.body["favorites"], both);

    // Deleting the group takes its favorite.
    let group = "/api/v1/admin/groups/team:payments";
    delete(&api, &s.write(), group).await;
    assert_eq!(
        next_event(&mut feed).await.unwrap(),
        favorites(json!([fav_bob]))
    );
    // So does deleting the agent; removing it afterwards is harmless.
    post(
        &api,
        &s,
        "/api/v1/admin/agents/team:m-bob/disable",
        Value::Null,
    )
    .await;
    let r = delete(&api, &s.write(), "/api/v1/admin/agents/team:m-bob").await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{:?}", r.body);
    assert_eq!(next_event(&mut feed).await.unwrap(), favorites(json!([])));
    for uri in [bob, payments] {
        let r = delete(&api, &s.write(), uri).await;
        assert_eq!(r.status, StatusCode::NO_CONTENT);
    }
}

/// Members of `group` as the bridges of `ns` see them.
fn retained_members(api: &Api, ns: &str, group: &str) -> Option<Vec<String>> {
    let groups = api.group_bus.get(ns)??;
    let name = koine_protocol::GroupName::parse(group).unwrap();
    Some(
        groups
            .get(&name)?
            .members
            .iter()
            .map(ToString::to_string)
            .collect(),
    )
}

#[tokio::test]
async fn working_groups_are_managed_in_the_panel_and_published_to_the_bridges() {
    let api = api();
    let s = login(&api).await;
    for ns in ["team", "side"] {
        let r = post(&api, &s, "/api/v1/admin/namespaces", json!({"name": ns})).await;
        assert_eq!(r.status, StatusCode::CREATED);
    }
    let (_, _, machine) = enroll_machine(&api, &s, "team", "m").await;
    for (id, n) in [("m-api", 1), ("m-web", 2), ("m-ops", 3)] {
        assert_eq!(
            provision(&api, &machine, id, n).await.status,
            StatusCode::CREATED
        );
    }
    let (_, _, other) = enroll_machine(&api, &s, "side", "x").await;
    provision(&api, &other, "x-api", 4).await;

    // Created, then described, in one namespace.
    let created = post(
        &api,
        &s,
        "/api/v1/admin/groups",
        json!({"namespace": "team", "name": "payments", "description": "  Stripe  "}),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let dup = post(
        &api,
        &s,
        "/api/v1/admin/groups",
        json!({"namespace": "team", "name": "payments"}),
    )
    .await;
    assert_eq!(dup.status, StatusCode::CONFLICT);
    for (ns, name) in [("nope", "g"), ("team", "Bad Name")] {
        let r = post(
            &api,
            &s,
            "/api/v1/admin/groups",
            json!({"namespace": ns, "name": name}),
        )
        .await;
        assert!(
            [StatusCode::NOT_FOUND, StatusCode::BAD_REQUEST].contains(&r.status),
            "{ns}:{name} {}",
            r.status
        );
    }
    let no_csrf = call(
        &api.public,
        "PUT",
        "/api/v1/admin/groups/team:payments/members/m-api",
        PANEL_PEER,
        &s.read(),
        Value::Null,
    )
    .await;
    assert_eq!(no_csrf.status, StatusCode::FORBIDDEN);

    // Members: only agents of the group's namespace.
    for agent in ["m-api", "m-web", "m-api"] {
        let r = put(
            &api,
            &s,
            &format!("/api/v1/admin/groups/team:payments/members/{agent}"),
            Value::Null,
        )
        .await;
        assert_eq!(r.status, StatusCode::NO_CONTENT, "{agent}");
    }
    for agent in ["x-api", "ghost"] {
        let r = put(
            &api,
            &s,
            &format!("/api/v1/admin/groups/team:payments/members/{agent}"),
            Value::Null,
        )
        .await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{agent}");
    }
    assert_eq!(
        retained_members(&api, "team", "payments").unwrap(),
        ["m-api", "m-web"]
    );
    let r = put(
        &api,
        &s,
        "/api/v1/admin/groups/team:payments",
        json!({"description": "Move payments to Stripe"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let listed = get(&api, &s, "/api/v1/admin/groups").await;
    assert_eq!(
        listed.body,
        json!([{
            "id": "team:payments", "namespace": "team", "name": "payments", "alias": null,
            "description": "Move payments to Stripe", "members": ["m-api", "m-web"],
            "mode": {"mentions_only": true, "replies_to_group": false, "panel_sees_agents": false},
        }])
    );
    // Every namespace's bridges get their own groups, even none.
    assert_eq!(api.group_bus.get("side"), Some(Some(Default::default())));

    // A deleted agent leaves its groups.
    let r = post(
        &api,
        &s,
        "/api/v1/admin/agents/team:m-web/disable",
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let r = delete(&api, &s.write(), "/api/v1/admin/agents/team:m-web").await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(
        retained_members(&api, "team", "payments").unwrap(),
        ["m-api"]
    );

    let r = delete(
        &api,
        &s.write(),
        "/api/v1/admin/groups/team:payments/members/m-api",
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let r = delete(&api, &s.write(), "/api/v1/admin/groups/team:payments").await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert!(retained_members(&api, "team", "payments").is_none());
    let r = delete(&api, &s.write(), "/api/v1/admin/groups/team:payments").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    let audit = get(&api, &s, "/api/v1/admin/audit").await;
    let actions: Vec<(&str, &str)> = audit.body.as_array().unwrap()[..6]
        .iter()
        .map(|e| {
            (
                e["action"].as_str().unwrap(),
                e["subject"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        actions,
        [
            ("group_deleted", "team:payments"),
            ("group_member_removed", "team:payments m-api"),
            ("agent_deleted", "team:m-web"),
            ("agent_disabled", "team:m-web"),
            ("group_updated", "team:payments"),
            ("group_member_added", "team:payments m-web"),
        ]
    );
}

#[tokio::test]
async fn a_failed_publish_is_retried_by_the_next_sync() {
    use std::sync::atomic::Ordering;
    let api = api();
    let s = login(&api).await;
    post(
        &api,
        &s,
        "/api/v1/admin/namespaces",
        json!({"name": "team"}),
    )
    .await;
    api.group_bus.broken.store(true, Ordering::SeqCst);
    let r = post(
        &api,
        &s,
        "/api/v1/admin/groups",
        json!({"namespace": "team", "name": "payments"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "the change is kept");
    assert!(retained_members(&api, "team", "payments").is_none());
    api.group_bus.broken.store(false, Ordering::SeqCst);
    api.groups.sync().await.unwrap();
    assert_eq!(
        retained_members(&api, "team", "payments").unwrap(),
        Vec::<String>::new()
    );
    // Nothing changed: nothing is published again.
    let before = api.group_bus.publishes.load(Ordering::SeqCst);
    api.groups.sync().await.unwrap();
    assert_eq!(api.group_bus.publishes.load(Ordering::SeqCst), before);
}

#[tokio::test]
async fn the_panel_writes_to_the_connected_members_of_a_group() {
    use crate::app::live::CardChange;
    use koine_protocol::{AgentCard, AgentId, AgentKind};

    let api = api();
    let s = login(&api).await;
    post(
        &api,
        &s,
        "/api/v1/admin/namespaces",
        json!({"name": "team"}),
    )
    .await;
    let (_, _, machine) = enroll_machine(&api, &s, "team", "m").await;
    for (id, n) in [("m-api", 1), ("m-web", 2), ("m-ops", 3)] {
        provision(&api, &machine, id, n).await;
    }
    post(
        &api,
        &s,
        "/api/v1/admin/groups",
        json!({"namespace": "team", "name": "payments"}),
    )
    .await;
    for agent in ["m-api", "m-web"] {
        put(
            &api,
            &s,
            &format!("/api/v1/admin/groups/team:payments/members/{agent}"),
            Value::Null,
        )
        .await;
    }
    let uri = "/api/v1/admin/groups/team:payments/messages";
    let ct = format!("multipart/form-data; boundary={BOUNDARY}");
    let write = [
        ("cookie", s.cookie.as_str()),
        ("x-koine-csrf", s.csrf.as_str()),
    ];

    // Nobody connected: nothing is sent.
    let (status, _, _) = call_raw(&api.public, "POST", uri, &write, &ct, form("hi", &[])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    for id in ["m-api", "m-ops"] {
        api.live.apply(CardChange::Updated(Box::new(AgentCard {
            id: AgentId::parse(id).unwrap(),
            alias: None,
            namespace: koine_protocol::Namespace::parse("team").unwrap(),
            kind: AgentKind::Codex,
            host: "m".into(),
            cwd: "/w".into(),
            description: String::new(),
            online: true,
            since: chrono::DateTime::UNIX_EPOCH,
            version: String::new(),
            public_key: None,
            wake: true,
            group_modes: false,
            norms: false,
            for_user: false,
            prompts: false,
            approvals: Vec::new(),
            launcher: None,
            quota: None,
            os: None,
            arch: None,
            last_failure: None,
            quota_pause: None,
            watches: Vec::new(),
        })));
    }
    let (status, _, body) = call_raw(
        &api.public,
        "POST",
        uri,
        &write,
        &ct,
        form("rebase on main", &[("plan.txt", b"steps")]),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["offline"], json!(["m-web"]));
    assert_eq!(body["sent"].as_array().unwrap().len(), 1);
    assert_eq!(body["sent"][0]["peer"], "team:m-api");
    assert_eq!(body["sent"][0]["group"], "payments");

    let delivered = api.operator_bus.delivered.lock().unwrap().clone();
    assert_eq!(delivered.len(), 1, "only the connected member, not m-ops");
    let env = &delivered[0].1;
    assert_eq!(env.to.as_ref().unwrap().as_str(), "m-api");
    assert_eq!(env.group.as_ref().unwrap().as_str(), "payments");
    assert!(!env.wake, "group messages never wake members");
    let op = koine_protocol::AgentIdentity::parse("team:operator").unwrap();
    let key = api.live.get(&op).unwrap().public_key.unwrap();
    assert_eq!(key.verify(env), Ok(()));
    // The message belongs to the group, not to the member's 1:1 chat.
    let conv = get(&api, &s, "/api/v1/admin/conversations/team:m-api").await;
    assert_eq!(conv.body["messages"], json!([]));
    let audit = get(&api, &s, "/api/v1/admin/audit").await;
    assert_eq!(audit.body[0]["action"], "group_message_sent");
    assert_eq!(audit.body[0]["subject"], "team:payments");

    // m-api answers with a bridge that leaves the group out of replies:
    // the reply still joins the group's conversation.
    let reply = koine_protocol::Envelope {
        id: koine_protocol::MessageId::parse("r1").unwrap(),
        from: AgentId::parse("m-api").unwrap(),
        to: Some(AgentId::operator()),
        group: None,
        wake: false,
        fyi: false,
        for_user: None,
        text: "done".into(),
        in_reply_to: Some(env.id.clone()),
        hops: 1,
        sent_at: chrono::DateTime::UNIX_EPOCH,
        attachments: Vec::new(),
        signature: None,
        launch: None,
    };
    api.operator.receive(
        "koine/v1/team/agents/operator/inbox",
        &serde_json::to_vec(&reply).unwrap(),
    );
    let conv = get(&api, &s, "/api/v1/admin/groups/team:payments/conversation").await;
    let messages = conv.body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2, "{}", conv.body);
    assert_eq!(messages[0]["direction"], "sent");
    assert_eq!(messages[0]["peers"], json!(["m-api"]));
    assert_eq!(messages[1]["direction"], "received");
    assert_eq!(messages[1]["peers"], json!(["m-api"]));
    assert_eq!(messages[1]["group"], "payments");
    // Nor does the reply show in the 1:1 chat: it is unread in the group.
    let conv = get(&api, &s, "/api/v1/admin/conversations/team:m-api").await;
    assert_eq!(conv.body["messages"], json!([]));
    let activity = get(&api, &s, "/api/v1/admin/conversations").await;
    assert_eq!(activity.body["agents"], json!([]));
    assert_eq!(activity.body["groups"][0]["name"], "payments");
    assert_eq!(activity.body["groups"][0]["unread"], 1);
    assert_eq!(activity.body["groups"][0]["last_text"], messages[1]["text"]);
    assert_eq!(activity.body["groups"][0]["last_from"], "m-api");
    let read = call(
        &api.public,
        "POST",
        "/api/v1/admin/groups/team:payments/conversation/read",
        "203.0.113.1",
        &write,
        Value::Null,
    )
    .await;
    assert_eq!(read.status, StatusCode::NO_CONTENT);
    let activity = get(&api, &s, "/api/v1/admin/conversations").await;
    assert_eq!(activity.body["groups"][0]["unread"], 0);

    // Mentions: only the members named, and only members.
    let mention = |to: &'static [&'static str]| {
        call_raw(&api.public, "POST", uri, &write, &ct, circular("@who", to))
    };
    let (status, _, _) = mention(&["m-ops"]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "not a member");
    let (status, _, _) = mention(&["m-web"]).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "the only one named is offline"
    );
    let (status, _, body) = mention(&["m-api", "m-web"]).await;
    assert_eq!(status, StatusCode::CREATED);
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["offline"], json!(["m-web"]));
    assert_eq!(body["sent"].as_array().unwrap().len(), 1);

    // A message naming the group joins it only if it is genuine and comes
    // from a member.
    let key = koine_protocol::SigningKey::from_bytes(&[5; 32]);
    for id in ["m-api", "m-ops"] {
        api.live.apply(CardChange::Updated(Box::new(AgentCard {
            id: AgentId::parse(id).unwrap(),
            alias: None,
            namespace: koine_protocol::Namespace::parse("team").unwrap(),
            kind: AgentKind::Codex,
            host: "m".into(),
            cwd: "/w".into(),
            description: String::new(),
            online: true,
            since: chrono::DateTime::UNIX_EPOCH,
            version: String::new(),
            public_key: Some(key.public_key()),
            wake: true,
            group_modes: false,
            norms: false,
            for_user: false,
            prompts: false,
            approvals: Vec::new(),
            launcher: None,
            quota: None,
            os: None,
            arch: None,
            last_failure: None,
            quota_pause: None,
            watches: Vec::new(),
        })));
    }
    let claim = |id: &str, from: &str, signed: bool| {
        let mut e = koine_protocol::Envelope {
            id: koine_protocol::MessageId::parse(id).unwrap(),
            from: AgentId::parse(from).unwrap(),
            to: Some(AgentId::operator()),
            group: Some(koine_protocol::GroupName::parse("payments").unwrap()),
            wake: false,
            fyi: false,
            for_user: None,
            text: format!("claim {id}"),
            in_reply_to: None,
            hops: 0,
            sent_at: chrono::DateTime::UNIX_EPOCH,
            attachments: Vec::new(),
            signature: None,
            launch: None,
        };
        if signed {
            key.sign(&mut e);
        }
        serde_json::to_vec(&e).unwrap()
    };
    let inbox = "koine/v1/team/agents/operator/inbox";
    api.operator.receive(inbox, &claim("c1", "m-ops", true));
    api.operator.receive(inbox, &claim("c2", "m-api", false));
    api.operator.receive(inbox, &claim("c3", "m-api", true));
    let conv = get(&api, &s, "/api/v1/admin/groups/team:payments/conversation").await;
    let ids: Vec<&str> = conv.body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["direction"] == "received")
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["r1", "c3"], "not a stranger's, nor a forgery");
    let ops = get(&api, &s, "/api/v1/admin/conversations/team:m-ops").await;
    assert_eq!(
        ops.body["messages"][0]["id"], "c1",
        "it stays in the 1:1 chat"
    );
    assert_eq!(ops.body["messages"][0]["group"], Value::Null);
}

#[tokio::test]
async fn a_groups_mode_decides_who_a_message_reaches() {
    use crate::app::live::CardChange;
    use koine_protocol::{AgentCard, AgentId, AgentKind};

    let api = api();
    let s = login(&api).await;
    post(
        &api,
        &s,
        "/api/v1/admin/namespaces",
        json!({"name": "team"}),
    )
    .await;
    let (_, _, machine) = enroll_machine(&api, &s, "team", "m").await;
    for (id, n) in [("m-api", 1), ("m-web", 2), ("m-ops", 3)] {
        provision(&api, &machine, id, n).await;
    }
    post(
        &api,
        &s,
        "/api/v1/admin/groups",
        json!({"namespace": "team", "name": "payments"}),
    )
    .await;
    // m-api can be woken; m-web follows group modes; m-ops does neither.
    for (id, wake, modes) in [
        ("m-api", true, false),
        ("m-web", false, true),
        ("m-ops", false, false),
    ] {
        put(
            &api,
            &s,
            &format!("/api/v1/admin/groups/team:payments/members/{id}"),
            Value::Null,
        )
        .await;
        api.live.apply(CardChange::Updated(Box::new(AgentCard {
            id: AgentId::parse(id).unwrap(),
            alias: None,
            namespace: koine_protocol::Namespace::parse("team").unwrap(),
            kind: AgentKind::Codex,
            host: "m".into(),
            cwd: "/w".into(),
            description: String::new(),
            online: true,
            since: chrono::DateTime::UNIX_EPOCH,
            version: String::new(),
            public_key: None,
            wake,
            group_modes: modes,
            norms: false,
            for_user: false,
            prompts: false,
            approvals: Vec::new(),
            launcher: None,
            quota: None,
            os: None,
            arch: None,
            last_failure: None,
            quota_pause: None,
            watches: Vec::new(),
        })));
    }
    let groups = get(&api, &s, "/api/v1/admin/groups").await;
    assert_eq!(
        groups.body[0]["mode"],
        json!({"mentions_only": true, "replies_to_group": false, "panel_sees_agents": false}),
        "economy by default"
    );
    let uri = "/api/v1/admin/groups/team:payments/messages";
    let ct = format!("multipart/form-data; boundary={BOUNDARY}");
    let write = [
        ("cookie", s.cookie.as_str()),
        ("x-koine-csrf", s.csrf.as_str()),
    ];
    let delivered = |api: &Api| -> Vec<(String, bool, bool)> {
        api.operator_bus
            .delivered
            .lock()
            .unwrap()
            .drain(..)
            .map(|(_, e)| (e.to.unwrap().to_string(), e.wake, e.fyi))
            .collect()
    };

    // Economy: naming m-api reaches only it, and wakes it.
    let (status, _, _) = call_raw(
        &api.public,
        "POST",
        uri,
        &write,
        &ct,
        circular("@m-api go", &["m-api"]),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(delivered(&api), [("m-api".to_owned(), true, false)]);

    // Replies to the whole group: the members not named that follow modes
    // get the question as an informative copy.
    let headers = s.write();
    let mode = |m: Value| {
        call(
            &api.public,
            "PUT",
            "/api/v1/admin/groups/team:payments/mode",
            PANEL_PEER,
            &headers,
            m,
        )
    };
    let r =
        mode(json!({"mentions_only": true, "replies_to_group": true, "panel_sees_agents": false}))
            .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let published = api.group_bus.get("team").unwrap().unwrap();
    assert!(
        published.groups[0].mode.replies_to_group,
        "the bridges see it"
    );
    call_raw(
        &api.public,
        "POST",
        uri,
        &write,
        &ct,
        circular("@m-api go", &["m-api"]),
    )
    .await;
    assert_eq!(
        delivered(&api),
        [
            ("m-api".to_owned(), true, false),
            ("m-web".to_owned(), false, true)
        ]
    );
    let conv = get(&api, &s, "/api/v1/admin/groups/team:payments/conversation").await;
    assert_eq!(
        conv.body["messages"].as_array().unwrap().last().unwrap()["peers"],
        json!(["m-api"]),
        "the informative copy is not shown as a recipient"
    );

    // Mentions do not choose: everyone gets it, nobody is woken.
    mode(json!({"mentions_only": false, "replies_to_group": false, "panel_sees_agents": false}))
        .await;
    call_raw(
        &api.public,
        "POST",
        uri,
        &write,
        &ct,
        circular("@m-api go", &["m-api"]),
    )
    .await;
    let mut got = delivered(&api);
    got.sort();
    assert_eq!(
        got,
        [
            ("m-api".to_owned(), false, false),
            ("m-ops".to_owned(), false, false),
            ("m-web".to_owned(), false, false)
        ]
    );

    let audit = get(&api, &s, "/api/v1/admin/audit").await;
    let changes: Vec<&str> = audit
        .body
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["action"] == "group_mode_changed")
        .map(|e| e["subject"].as_str().unwrap())
        .collect();
    assert_eq!(changes.len(), 2, "{changes:?}");
    assert!(
        changes[1].starts_with("team:payments custom"),
        "{changes:?}"
    );
    let r = mode(json!({"mentions_only": true})).await;
    assert_eq!(
        r.status,
        StatusCode::NO_CONTENT,
        "missing fields take their default"
    );
    let groups = get(&api, &s, "/api/v1/admin/groups").await;
    assert_eq!(groups.body[0]["mode"]["replies_to_group"], false);
}

#[tokio::test]
async fn agents_are_told_when_their_groups_change() {
    use crate::app::live::CardChange;
    use koine_protocol::{AgentCard, AgentId, AgentKind, Alias};

    let api = api();
    let s = login(&api).await;
    post(
        &api,
        &s,
        "/api/v1/admin/namespaces",
        json!({"name": "team"}),
    )
    .await;
    let (_, _, machine) = enroll_machine(&api, &s, "team", "m").await;
    for (id, n) in [("m-api", 1), ("m-web", 2), ("m-ops", 3)] {
        provision(&api, &machine, id, n).await;
    }
    for (id, alias) in [("m-api", Some("squid")), ("m-web", None)] {
        api.live.apply(CardChange::Updated(Box::new(AgentCard {
            id: AgentId::parse(id).unwrap(),
            alias: alias.map(|a| Alias::parse(a).unwrap()),
            namespace: koine_protocol::Namespace::parse("team").unwrap(),
            kind: AgentKind::Codex,
            host: "m".into(),
            cwd: "/w".into(),
            description: String::new(),
            online: true,
            since: chrono::DateTime::UNIX_EPOCH,
            version: String::new(),
            public_key: None,
            wake: false,
            group_modes: false,
            norms: false,
            for_user: false,
            prompts: false,
            approvals: Vec::new(),
            launcher: None,
            quota: None,
            os: None,
            arch: None,
            last_failure: None,
            quota_pause: None,
            watches: Vec::new(),
        })));
    }
    let sent = || {
        let mut d = api.operator_bus.delivered.lock().unwrap();
        let out: Vec<_> = d
            .drain(..)
            .map(|(_, e)| {
                (
                    e.to.unwrap().to_string(),
                    e.group.map(|g| g.to_string()),
                    e.text,
                )
            })
            .collect();
        out
    };
    let member = |agent: &str| format!("/api/v1/admin/groups/team:payments/members/{agent}");
    post(
        &api,
        &s,
        "/api/v1/admin/groups",
        json!({"namespace": "team", "name": "payments", "description": "Move payments to Stripe."}),
    )
    .await;
    assert!(sent().is_empty(), "a new group has nobody to tell");

    // The agent added learns the purpose and who else is in.
    put(&api, &s, &member("m-web"), Value::Null).await;
    sent();
    put(&api, &s, &member("m-api"), Value::Null).await;
    let got = sent();
    assert_eq!(got.len(), 1, "{got:?}");
    let (to, group, text) = &got[0];
    assert_eq!((to.as_str(), group.as_deref()), ("m-api", Some("payments")));
    assert!(
        text.contains("added to the working group `payments`"),
        "{text}"
    );
    assert!(text.contains("Move payments to Stripe."), "{text}");
    assert!(
        text.contains("m-web, squid (m-api)") || text.contains("squid (m-api), m-web"),
        "{text}"
    );
    // Adding it again, or an agent that is not connected, tells nobody.
    put(&api, &s, &member("m-api"), Value::Null).await;
    put(&api, &s, &member("m-ops"), Value::Null).await;
    assert!(sent().is_empty());

    // A new description reaches every connected member; the same one, nobody.
    let uri = "/api/v1/admin/groups/team:payments";
    put(
        &api,
        &s,
        uri,
        json!({"description": "Move payments to Stripe."}),
    )
    .await;
    assert!(sent().is_empty());
    put(&api, &s, uri, json!({"description": "Ship by Friday."})).await;
    let got = sent();
    let to: Vec<&str> = got.iter().map(|(to, _, _)| to.as_str()).collect();
    assert_eq!(to, ["m-api", "m-web"]);
    assert!(
        got.iter()
            .all(|(_, g, t)| g.as_deref() == Some("payments") && t.contains("Ship by Friday."))
    );

    // An alias: the panel shows it, the bridges get it, the group keeps
    // its name, and the members are told only when asked.
    post(
        &api,
        &s,
        "/api/v1/admin/groups",
        json!({"namespace": "team", "name": "ops"}),
    )
    .await;
    let alias = "/api/v1/admin/groups/team:payments/alias";
    let r = put(&api, &s, alias, json!({"alias": "  Billing  "})).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert!(sent().is_empty(), "not asked to tell");
    let listed = get(&api, &s, "/api/v1/admin/groups").await;
    let payments = listed
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["name"] == "payments")
        .unwrap()
        .clone();
    assert_eq!(
        (&payments["id"], &payments["alias"]),
        (&json!("team:payments"), &json!("Billing"))
    );
    let retained = api.group_bus.get("team").unwrap().unwrap();
    assert_eq!(retained.find("billing").unwrap().name.as_str(), "payments");
    for (uri, text, status) in [
        (alias, "OPS", StatusCode::CONFLICT),
        (
            "/api/v1/admin/groups/team:ops/alias",
            "billing",
            StatusCode::CONFLICT,
        ),
        (alias, "two\nlines", StatusCode::BAD_REQUEST),
        (
            "/api/v1/admin/groups/team:nope/alias",
            "x",
            StatusCode::NOT_FOUND,
        ),
    ] {
        let r = put(&api, &s, uri, json!({"alias": text})).await;
        assert_eq!(r.status, status, "{uri} {text}: {:?}", r.body);
    }
    let r = put(
        &api,
        &s,
        alias,
        json!({"alias": "Payments team", "notify": true}),
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let got = sent();
    let to: Vec<&str> = got.iter().map(|(to, _, _)| to.as_str()).collect();
    assert_eq!(to, ["m-api", "m-web"]);
    assert!(got.iter().all(|(_, g, t)| g.as_deref() == Some("payments")
        && t.contains("shown as \"Payments team\"")
        && t.contains("name stays `payments`")));
    // The same alias again tells nobody; clearing it does, when asked.
    put(
        &api,
        &s,
        alias,
        json!({"alias": "Payments team", "notify": true}),
    )
    .await;
    assert!(sent().is_empty());
    put(&api, &s, alias, json!({"alias": "", "notify": true})).await;
    let got = sent();
    assert_eq!(got.len(), 2);
    assert!(
        got[0].2.contains("shown by its name `payments`"),
        "{}",
        got[0].2
    );
    let audit = get(&api, &s, "/api/v1/admin/audit?limit=3").await;
    let subjects: Vec<_> = audit
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["action"].as_str().unwrap(),
                e["subject"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        subjects,
        [
            ("group_alias_changed", "team:payments"),
            ("group_alias_changed", "team:payments Payments team"),
            ("group_alias_changed", "team:payments Billing"),
        ]
    );

    // An agent removed is told the group no longer concerns it.
    let r = delete(&api, &s.write(), &member("m-web")).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let got = sent();
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].0.as_str(), got[0].1.as_deref()), ("m-web", None));
    assert!(
        got[0]
            .2
            .contains("removed from the working group `payments`")
    );

    // Deleting the group tells its connected members.
    let r = delete(&api, &s.write(), uri).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let got = sent();
    assert_eq!(got.len(), 1, "m-ops is not connected: {got:?}");
    assert_eq!(got[0].0, "m-api");
    assert!(got[0].2.contains("was deleted"));
    // Notices of a group show in its conversation; the one saying it was
    // deleted, in the agent's.
    let conv = get(&api, &s, "/api/v1/admin/conversations/team:m-api").await;
    let messages = conv.body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0]["text"]
            .as_str()
            .unwrap()
            .contains("was deleted")
    );
}

/// A multipart form with `text` and one `to` field per agent.
fn circular(text: &str, to: &[&str]) -> Vec<u8> {
    let mut body =
        format!("--{BOUNDARY}\r\ncontent-disposition: form-data; name=\"text\"\r\n\r\n{text}\r\n");
    for id in to {
        body.push_str(&format!(
            "--{BOUNDARY}\r\ncontent-disposition: form-data; name=\"to\"\r\n\r\n{id}\r\n"
        ));
    }
    body.push_str(&format!("--{BOUNDARY}--\r\n"));
    body.into_bytes()
}

#[tokio::test]
async fn a_circular_reaches_each_chosen_agent_that_is_connected() {
    use crate::app::live::CardChange;
    use koine_protocol::{AgentCard, AgentId, AgentKind};

    let api = api();
    let s = login(&api).await;
    for ns in ["team", "side"] {
        post(&api, &s, "/api/v1/admin/namespaces", json!({"name": ns})).await;
    }
    let (_, _, m1) = enroll_machine(&api, &s, "team", "m").await;
    let (_, _, m2) = enroll_machine(&api, &s, "side", "x").await;
    provision(&api, &m1, "m-api", 1).await;
    provision(&api, &m1, "m-web", 2).await;
    provision(&api, &m2, "x-ops", 3).await;
    for id in ["team:m-api", "side:x-ops"] {
        let id = koine_protocol::AgentIdentity::parse(id).unwrap();
        api.live.apply(CardChange::Updated(Box::new(AgentCard {
            id: id.agent_id().clone(),
            alias: None,
            namespace: id.namespace().clone(),
            kind: AgentKind::Codex,
            host: "m".into(),
            cwd: "/w".into(),
            description: String::new(),
            online: true,
            since: chrono::DateTime::UNIX_EPOCH,
            version: String::new(),
            public_key: None,
            wake: true,
            group_modes: false,
            norms: false,
            for_user: false,
            prompts: false,
            approvals: Vec::new(),
            launcher: None,
            quota: None,
            os: None,
            arch: None,
            last_failure: None,
            quota_pause: None,
            watches: Vec::new(),
        })));
    }
    let uri = "/api/v1/admin/messages";
    let ct = format!("multipart/form-data; boundary={BOUNDARY}");
    let write = [
        ("cookie", s.cookie.as_str()),
        ("x-koine-csrf", s.csrf.as_str()),
    ];
    let to = ["team:m-api", "side:x-ops", "team:m-web", "team:m-api"];

    let (status, _, _) = call_raw(
        &api.public,
        "POST",
        uri,
        &[("cookie", s.cookie.as_str())],
        &ct,
        circular("update", &to),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "CSRF is required");
    for bad in [&[][..], &["team:operator"][..], &["nope"][..]] {
        let (status, _, _) = call_raw(
            &api.public,
            "POST",
            uri,
            &write,
            &ct,
            circular("update", bad),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad:?}");
    }
    assert!(api.operator_bus.delivered.lock().unwrap().is_empty());

    let (status, _, body) = call_raw(
        &api.public,
        "POST",
        uri,
        &write,
        &ct,
        circular("download v0.4 and update", &to),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["offline"], json!(["team:m-web"]));
    assert_eq!(body["failed"], json!([]));
    let peers: Vec<&str> = body["sent"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["peer"].as_str().unwrap())
        .collect();
    assert_eq!(peers, ["team:m-api", "side:x-ops"], "once each");

    let delivered = api.operator_bus.delivered.lock().unwrap().clone();
    let got: Vec<(String, String)> = delivered
        .iter()
        .map(|(ns, e)| (ns.to_string(), e.to.as_ref().unwrap().to_string()))
        .collect();
    assert_eq!(
        got,
        [
            ("team".to_owned(), "m-api".to_owned()),
            ("side".to_owned(), "x-ops".to_owned())
        ]
    );
    assert_ne!(delivered[0].1.id, delivered[1].1.id, "separate messages");
    for (ns, env) in &delivered {
        assert!(env.group.is_none());
        assert!(!env.wake, "circulars never wake recipients");
        let op = koine_protocol::AgentIdentity::new(ns.clone(), AgentId::operator());
        let key = api.live.get(&op).unwrap().public_key.unwrap();
        assert_eq!(key.verify(env), Ok(()), "signed with the operator's key");
    }
    let audit = get(&api, &s, "/api/v1/admin/audit").await;
    let sent: Vec<&str> = audit.body.as_array().unwrap()[..2]
        .iter()
        .map(|e| e["subject"].as_str().unwrap())
        .collect();
    assert_eq!(sent, ["side:x-ops", "team:m-api"]);
}

#[tokio::test]
async fn approvals_require_signatures_and_admin_session_and_are_decided_once() {
    use koine_protocol::approval::{ApprovalMessage, ApprovalRequest, SignedApproval};
    use koine_protocol::{AgentIdentity, MessageId, SigningKey};

    let api = api();
    let session = login(&api).await;
    let peer = "203.0.113.1";
    assert_eq!(
        post(
            &api,
            &session,
            "/api/v1/admin/namespaces",
            json!({"name":"tools"})
        )
        .await
        .status,
        StatusCode::CREATED
    );
    let (_, _, machine) = enroll_machine(&api, &session, "tools", "host").await;
    let enrolled = provision(&api, &machine, "host-agy", 11).await;
    assert_eq!(enrolled.status, StatusCode::CREATED);
    let signed_key = SigningKey::from_bytes(&[11; 32]);
    let agent = AgentIdentity::parse("tools:host-agy").unwrap();
    let bearer = format!("Bearer {}", enrolled.body["token"].as_str().unwrap());
    let agent_headers = [("authorization", bearer.as_str())];
    let management = "/api/v1/admin/approval-management/tools:host-agy";
    let proposal = |id: &str, conversation: &str| ApprovalRequest {
        id: MessageId::parse(id).unwrap(),
        agent: agent.clone(),
        conversation: conversation.into(),
        tool: "run_command".into(),
        summary: "echo review".into(),
        truncated: false,
        cwd: "/workspace".into(),
        expires_at: api.world.clock.now() + chrono::Duration::seconds(30),
        detail: None,
        questions: Vec::new(),
        asked_at: None,
        ring_at: None,
    };
    let sign = |request| {
        json!(SignedApproval::new(
            ApprovalMessage::Request(request),
            &signed_key
        ))
    };
    let put = json!({"managed":true,"conversation":"picked"});
    let begin = "/api/v1/approvals";

    let review = sign(proposal("one", "picked"));
    assert_eq!(
        call(
            &api.public,
            "POST",
            begin,
            peer,
            &agent_headers,
            review.clone()
        )
        .await
        .status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(
            &api.public,
            "PUT",
            management,
            peer,
            &session.read(),
            put.clone()
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&api.public, "PUT", management, peer, &session.write(), put)
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    let mut tampered = review.clone();
    tampered["message"]["summary"] = json!("changed");
    assert_eq!(
        call(&api.public, "POST", begin, peer, &agent_headers, tampered)
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(
            &api.public,
            "POST",
            begin,
            peer,
            &agent_headers,
            sign(proposal("other", "local"))
        )
        .await
        .status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(
            &api.public,
            "POST",
            begin,
            peer,
            &agent_headers,
            review.clone()
        )
        .await
        .status,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        call(&api.public, "POST", begin, peer, &agent_headers, review)
            .await
            .status,
        StatusCode::ACCEPTED
    );
    let pending = call(
        &api.public,
        "GET",
        "/api/v1/admin/approvals",
        peer,
        &session.read(),
        Value::Null,
    )
    .await;
    assert_eq!(pending.body.as_array().unwrap().len(), 1);
    let decision = json!({"approved":true});
    let admin_path = "/api/v1/admin/approvals/one";
    assert_eq!(
        call(
            &api.public,
            "POST",
            admin_path,
            peer,
            &agent_headers,
            decision.clone()
        )
        .await
        .status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        post(&api, &session, admin_path, decision.clone())
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        post(&api, &session, admin_path, decision).await.status,
        StatusCode::CONFLICT
    );
    let status_path = "/api/v1/approvals/one";
    let reply = call(
        &api.public,
        "GET",
        status_path,
        peer,
        &agent_headers,
        Value::Null,
    )
    .await;
    let signed: SignedApproval = serde_json::from_value(reply.body).unwrap();
    api.operator.ensure_cards().await.unwrap();
    let operator = api
        .live
        .get(&AgentIdentity::parse("tools:operator").unwrap())
        .unwrap();
    signed.verify(&operator.public_key.unwrap()).unwrap();
    assert!(
        matches!(signed.message, ApprovalMessage::Decision(d) if d.approved && d.agent == agent)
    );
    let other = provision(&api, &machine, "host-other", 12).await;
    let wrong = format!("Bearer {}", other.body["token"].as_str().unwrap());
    assert_eq!(
        call(
            &api.public,
            "GET",
            status_path,
            peer,
            &[("authorization", &wrong)],
            Value::Null
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );

    assert_eq!(
        call(
            &api.public,
            "POST",
            begin,
            peer,
            &agent_headers,
            sign(proposal("two", "picked"))
        )
        .await
        .status,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        call(
            &api.public,
            "PUT",
            management,
            peer,
            &session.write(),
            json!({"managed":false})
        )
        .await
        .status,
        StatusCode::NO_CONTENT
    );
    // Given back to its client, the record no longer says it waits.
    let record = get(&api, &session, "/api/v1/admin/confirmations")
        .await
        .body;
    let row = record["confirmations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "two")
        .unwrap();
    assert_eq!(row["outcome"], "in_client", "{row}");
    assert!(row["ended_at"].is_string());
    assert_eq!(
        post(
            &api,
            &session,
            "/api/v1/admin/approvals/two",
            json!({"approved":false})
        )
        .await
        .status,
        StatusCode::CONFLICT
    );
    api.world.clock.advance(chrono::Duration::seconds(31));
    assert_eq!(
        call(
            &api.public,
            "GET",
            status_path,
            peer,
            &agent_headers,
            Value::Null
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    let events = api.world.store.recent_events(40).unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| e.action == crate::domain::audit::AuditAction::ToolApprovalRequested)
            .count(),
        2
    );
    assert!(events.iter().any(
        |e| e.action == crate::domain::audit::AuditAction::ToolApproved && e.actor == "admin"
    ));
}

#[tokio::test]
async fn card_feed_sends_pending_approvals_when_they_change() {
    use koine_protocol::approval::{ApprovalMessage, ApprovalRequest, SignedApproval};
    use koine_protocol::{AgentIdentity, MessageId, SigningKey};

    let api = api();
    let session = login(&api).await;
    let peer = "203.0.113.1";
    post(
        &api,
        &session,
        "/api/v1/admin/namespaces",
        json!({"name":"tools"}),
    )
    .await;
    let (_, _, machine) = enroll_machine(&api, &session, "tools", "host").await;
    let enrolled = provision(&api, &machine, "host-agy", 11).await;
    let key = SigningKey::from_bytes(&[11; 32]);
    let agent = AgentIdentity::parse("tools:host-agy").unwrap();
    let bearer = format!("Bearer {}", enrolled.body["token"].as_str().unwrap());
    let agent_headers = [("authorization", bearer.as_str())];
    let management = "/api/v1/admin/approval-management/tools:host-agy";
    let write = session.write();
    let set_managed = |managed: bool| {
        call(
            &api.public,
            "PUT",
            management,
            peer,
            &write,
            json!({"managed": managed}),
        )
    };
    let begin = |id: &str| {
        let request = ApprovalRequest {
            id: MessageId::parse(id).unwrap(),
            agent: agent.clone(),
            conversation: "c".into(),
            tool: "run_command".into(),
            summary: "echo review".into(),
            truncated: false,
            cwd: "/workspace".into(),
            expires_at: api.world.clock.now() + chrono::Duration::seconds(30),
            detail: None,
            questions: Vec::new(),
            asked_at: None,
            ring_at: None,
        };
        call(
            &api.public,
            "POST",
            "/api/v1/approvals",
            peer,
            &agent_headers,
            json!(SignedApproval::new(ApprovalMessage::Request(request), &key)),
        )
    };
    let ids = |list: &Value| {
        list.as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(set_managed(true).await.status, StatusCode::NO_CONTENT);
    assert_eq!(begin("one").await.status, StatusCode::ACCEPTED);

    let mut body = open_feed(&api, &session.read()).await.into_body();
    assert_eq!(next_but_confirmations(&mut body).await.0, "snapshot");
    let (name, list) = next_but_confirmations(&mut body).await;
    assert_eq!(
        (name.as_str(), ids(&list)),
        ("approvals", vec!["one".to_owned()])
    );
    assert_eq!(list[0]["agent"], "tools:host-agy");
    assert_eq!(next_but_confirmations(&mut body).await.0, "host_labels");
    assert_eq!(next_but_confirmations(&mut body).await.0, "favorites");

    // A repeated delivery leaves the list as it was, so nothing is sent;
    // the next event is the new request.
    assert_eq!(begin("one").await.status, StatusCode::ACCEPTED);
    assert_eq!(begin("two").await.status, StatusCode::ACCEPTED);
    let (name, list) = next_but_confirmations(&mut body).await;
    assert_eq!(
        (name.as_str(), ids(&list)),
        ("approvals", vec!["one".to_owned(), "two".to_owned()])
    );

    let decided = call(
        &api.public,
        "POST",
        "/api/v1/admin/approvals/one",
        peer,
        &session.write(),
        json!({"approved": false}),
    )
    .await;
    assert_eq!(decided.status, StatusCode::NO_CONTENT);
    let (name, list) = next_but_confirmations(&mut body).await;
    assert_eq!(
        (name.as_str(), ids(&list)),
        ("approvals", vec!["two".to_owned()])
    );

    // The bridge withdrawing it, too.
    let withdrawn = call(
        &api.public,
        "DELETE",
        "/api/v1/approvals/two",
        peer,
        &agent_headers,
        Value::Null,
    )
    .await;
    assert_eq!(withdrawn.status, StatusCode::NO_CONTENT);
    assert_eq!(
        next_but_confirmations(&mut body).await,
        ("approvals".to_owned(), json!([]))
    );
    assert_eq!(begin("three").await.status, StatusCode::ACCEPTED);
    let (name, list) = next_but_confirmations(&mut body).await;
    assert_eq!(
        (name.as_str(), ids(&list)),
        ("approvals", vec!["three".to_owned()])
    );

    // Turning management off cancels the open request.
    assert_eq!(set_managed(false).await.status, StatusCode::NO_CONTENT);
    assert_eq!(
        next_but_confirmations(&mut body).await,
        ("approvals".to_owned(), json!([]))
    );
}

#[tokio::test]
async fn bridges_withdraw_only_their_own_open_requests() {
    use koine_protocol::approval::{ApprovalMessage, ApprovalRequest, SignedApproval};
    use koine_protocol::{AgentIdentity, MessageId, SigningKey};

    let api = api();
    let session = login(&api).await;
    let peer = "203.0.113.1";
    post(
        &api,
        &session,
        "/api/v1/admin/namespaces",
        json!({"name":"tools"}),
    )
    .await;
    let (_, _, machine) = enroll_machine(&api, &session, "tools", "host").await;
    let mut bearers = Vec::new();
    for (name, seed) in [("host-oc", 12u8), ("host-other", 13)] {
        let enrolled = provision(&api, &machine, name, seed).await;
        bearers.push(format!(
            "Bearer {}",
            enrolled.body["token"].as_str().unwrap()
        ));
        let managed = call(
            &api.public,
            "PUT",
            &format!("/api/v1/admin/approval-management/tools:{name}"),
            peer,
            &session.write(),
            json!({"managed": true}),
        )
        .await;
        assert_eq!(managed.status, StatusCode::NO_CONTENT);
    }
    let owner = [("authorization", bearers[0].as_str())];
    let other = [("authorization", bearers[1].as_str())];
    let key = SigningKey::from_bytes(&[12; 32]);
    let agent = AgentIdentity::parse("tools:host-oc").unwrap();
    for id in ["one", "two"] {
        let request = ApprovalRequest {
            id: MessageId::parse(id).unwrap(),
            agent: agent.clone(),
            conversation: "ses_a".into(),
            tool: "bash".into(),
            summary: "git push".into(),
            truncated: false,
            cwd: "/workspace".into(),
            expires_at: api.world.clock.now() + chrono::Duration::seconds(30),
            detail: None,
            questions: Vec::new(),
            asked_at: None,
            ring_at: None,
        };
        let begun = call(
            &api.public,
            "POST",
            "/api/v1/approvals",
            peer,
            &owner,
            json!(SignedApproval::new(ApprovalMessage::Request(request), &key)),
        )
        .await;
        assert_eq!(begun.status, StatusCode::ACCEPTED);
    }
    async fn cancel(api: &Api, headers: &[(&str, &str)], id: &str) -> Resp {
        call(
            &api.public,
            "DELETE",
            &format!("/api/v1/approvals/{id}"),
            "203.0.113.1",
            headers,
            Value::Null,
        )
        .await
    }
    let read = session.read();
    let pending = || {
        call(
            &api.public,
            "GET",
            "/api/v1/admin/approvals",
            peer,
            &read,
            Value::Null,
        )
    };
    let ids = |list: &Value| {
        list.as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };

    assert_eq!(
        cancel(&api, &[], "one").await.status,
        StatusCode::UNAUTHORIZED
    );
    // Another agent gets the same answer and changes nothing.
    assert_eq!(
        cancel(&api, &other, "one").await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(ids(&pending().await.body), ["one", "two"]);

    assert_eq!(
        cancel(&api, &owner, "one").await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(ids(&pending().await.body), ["two"]);
    let status = call(
        &api.public,
        "GET",
        "/api/v1/approvals/one",
        peer,
        &owner,
        Value::Null,
    )
    .await;
    assert_eq!(status.status, StatusCode::NOT_FOUND);
    // A cancelled request takes no decision.
    let late = call(
        &api.public,
        "POST",
        "/api/v1/admin/approvals/one",
        peer,
        &session.write(),
        json!({"approved": true}),
    )
    .await;
    assert_eq!(late.status, StatusCode::CONFLICT, "{:?}", late.body);

    // A decided request keeps its decision.
    let decided = call(
        &api.public,
        "POST",
        "/api/v1/admin/approvals/two",
        peer,
        &session.write(),
        json!({"approved": false}),
    )
    .await;
    assert_eq!(decided.status, StatusCode::NO_CONTENT);
    assert_eq!(
        cancel(&api, &owner, "two").await.status,
        StatusCode::NO_CONTENT
    );
    let status = call(
        &api.public,
        "GET",
        "/api/v1/approvals/two",
        peer,
        &owner,
        Value::Null,
    )
    .await;
    assert_eq!(status.status, StatusCode::OK);

    // Repeating it is harmless and audited once.
    assert_eq!(
        cancel(&api, &owner, "one").await.status,
        StatusCode::NO_CONTENT
    );
    let audit = get(&api, &session, "/api/v1/admin/audit").await;
    let cancelled: Vec<&Value> = audit
        .body
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["action"] == "tool_approval_cancelled")
        .collect();
    assert_eq!(cancelled.len(), 1);
    assert_eq!(
        (
            cancelled[0]["subject"].as_str(),
            cancelled[0]["actor"].as_str()
        ),
        (Some("tools:host-oc one"), Some("tools:host-oc"))
    );
}

#[tokio::test]
async fn approval_submissions_are_limited_per_authenticated_agent() {
    use koine_protocol::approval::{ApprovalMessage, ApprovalRequest, SignedApproval};
    use koine_protocol::{AgentIdentity, MessageId, SigningKey};

    let api = api();
    let session = login(&api).await;
    let peer = "203.0.113.1";
    assert_eq!(
        post(
            &api,
            &session,
            "/api/v1/admin/namespaces",
            json!({"name":"tools"}),
        )
        .await
        .status,
        StatusCode::CREATED
    );
    let (_, _, machine) = enroll_machine(&api, &session, "tools", "host").await;
    let enroll = async |id, seed| {
        let result = provision(&api, &machine, id, seed).await;
        assert_eq!(result.status, StatusCode::CREATED);
        let agent: AgentIdentity = format!("tools:{id}").parse().unwrap();
        let response = call(
            &api.public,
            "PUT",
            &format!("/api/v1/admin/approval-management/{agent}"),
            peer,
            &session.write(),
            json!({"managed":true}),
        )
        .await;
        assert_eq!(response.status, StatusCode::NO_CONTENT);
        let bearer = format!("Bearer {}", result.body["token"].as_str().unwrap());
        (agent, bearer, SigningKey::from_bytes(&[seed; 32]))
    };
    let a = enroll("host-a", 11).await;
    let b = enroll("host-b", 12).await;

    let submit = |(agent, bearer, key): &(AgentIdentity, String, SigningKey), i, truncated| {
        let signed = SignedApproval::new(
            ApprovalMessage::Request(ApprovalRequest {
                id: MessageId::parse(format!("{}-{i}", agent.agent_id())).unwrap(),
                agent: agent.clone(),
                conversation: "test".into(),
                tool: "run_command".into(),
                summary: "echo review".into(),
                truncated,
                cwd: "/workspace".into(),
                expires_at: api.world.clock.now() + chrono::Duration::seconds(30),
                detail: None,
                questions: Vec::new(),
                asked_at: None,
                ring_at: None,
            }),
            key,
        );
        let bearer = bearer.clone();
        let router = &api.public;
        async move {
            call(
                router,
                "POST",
                "/api/v1/approvals",
                peer,
                &[("authorization", &bearer)],
                json!(signed),
            )
            .await
        }
    };
    assert_eq!(submit(&b, 0, true).await.status, StatusCode::NO_CONTENT);
    for i in 0..30 {
        assert_eq!(submit(&a, i, false).await.status, StatusCode::ACCEPTED);
    }
    let limited = submit(&a, 30, false).await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.headers["retry-after"], "2");
    assert_eq!(submit(&b, 1, false).await.status, StatusCode::ACCEPTED);
    let pending = api
        .world
        .store
        .pending_approvals(api.world.clock.now())
        .unwrap();
    assert_eq!(pending.len(), 31);
    assert!(pending.iter().all(|request| !request.truncated));
    api.world.clock.advance(chrono::Duration::seconds(2));
    assert_eq!(submit(&a, 30, false).await.status, StatusCode::ACCEPTED);
}

/// What the panel opens most comes back first, named by its agent, and
/// keeps its place when its machine goes away.
#[tokio::test]
async fn the_sessions_opened_most_come_back_named_by_their_agent() {
    use koine_protocol::launch::{LaunchedSession, LauncherInfo};
    use koine_protocol::{AgentCard, AgentId, AgentKind, Alias};

    use crate::app::live::CardChange;

    let api = api();
    let s = login(&api).await;
    let card =
        |id: &str, kind: AgentKind, cwd: &str, launcher: Option<LauncherInfo>, online: bool| {
            AgentCard {
                id: AgentId::parse(id).unwrap(),
                alias: None,
                namespace: koine_protocol::Namespace::parse("default").unwrap(),
                kind,
                host: "station".into(),
                cwd: cwd.into(),
                description: String::new(),
                online,
                since: api.world.clock.now(),
                version: String::new(),
                public_key: None,
                wake: false,
                group_modes: false,
                approvals: Vec::new(),
                launcher,
                quota: None,
                os: None,
                arch: None,
                last_failure: None,
                quota_pause: None,
                watches: Vec::new(),
                norms: false,
                for_user: false,
                prompts: false,
            }
        };
    let info = |open: bool| LauncherInfo {
        clients: vec!["codex".into(), "opencode".into()],
        projects: vec!["/srv/work/koine".into(), "/srv/work/mesa".into()],
        sessions: if open {
            vec![LaunchedSession {
                name: "koine-codex-koine-1".into(),
                client: "codex".into(),
                project: "/srv/work/koine".into(),
                started_at: chrono::DateTime::UNIX_EPOCH,
            }]
        } else {
            Vec::new()
        },
        ..Default::default()
    };
    api.live.apply(CardChange::Updated(Box::new(card(
        "station-launcher",
        AgentKind::Other("launcher".into()),
        "/srv/work",
        Some(info(false)),
        true,
    ))));
    let empty = get(&api, &s, "/api/v1/admin/launchers/frequent").await;
    assert_eq!(empty.body["counting"], true, "{}", empty.body);
    let uri = "/api/v1/admin/launchers/default:station-launcher/sessions";
    // koine with Codex three times, mesa with OpenCode once.
    let open = |client: &str, project: &str| json!({"client": client, "project": project});
    assert_eq!(
        post(&api, &s, uri, open("opencode", "/srv/work/mesa"))
            .await
            .status,
        StatusCode::CREATED
    );
    for _ in 0..3 {
        assert_eq!(
            post(&api, &s, uri, open("codex", "/srv/work/koine"))
                .await
                .status,
            StatusCode::CREATED
        );
        api.world.clock.advance(chrono::Duration::minutes(10));
    }
    let mut isle = card("isle", AgentKind::Codex, "/srv/work/koine", None, true);
    isle.alias = Some(Alias::parse("isle").unwrap());
    api.live.apply(CardChange::Updated(Box::new(isle)));
    api.live.apply(CardChange::Updated(Box::new(card(
        "station-launcher",
        AgentKind::Other("launcher".into()),
        "/srv/work",
        Some(info(true)),
        true,
    ))));
    let listed = get(&api, &s, "/api/v1/admin/launchers/frequent").await;
    let spots = listed.body["spots"].as_array().unwrap().clone();
    assert_eq!(spots.len(), 2, "{}", listed.body);
    assert_eq!(spots[0]["name"], "isle");
    assert_eq!(spots[0]["host"], "station");
    assert_eq!(spots[0]["opened"], 3);
    assert_eq!(
        spots[0]["session"]["name"], "koine-codex-koine-1",
        "open now"
    );
    assert_eq!(spots[1]["name"], "mesa", "no agent known: the folder");
    assert!(
        listed.body["since"].is_string(),
        "a young history says since when"
    );
    // Pinned first; taken off, back once opened again.
    let change = |body: Value| {
        let public = api.public.clone();
        let w = s.write();
        async move {
            call(
                &public,
                "PUT",
                "/api/v1/admin/launchers/frequent",
                PANEL_PEER,
                &w,
                body,
            )
            .await
        }
    };
    let mesa = json!({"launcher": "default:station-launcher", "client": "opencode", "project": "/srv/work/mesa"});
    let mut pin = mesa.clone();
    pin["pinned"] = json!(true);
    assert_eq!(change(pin).await.status, StatusCode::NO_CONTENT);
    let listed = get(&api, &s, "/api/v1/admin/launchers/frequent").await;
    assert_eq!(listed.body["spots"][0]["name"], "mesa");
    let mut off = mesa.clone();
    off["hidden"] = json!(true);
    assert_eq!(change(off).await.status, StatusCode::NO_CONTENT);
    assert_eq!(
        get(&api, &s, "/api/v1/admin/launchers/frequent").await.body["spots"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    api.world.clock.advance(chrono::Duration::minutes(1));
    assert_eq!(
        post(&api, &s, uri, open("opencode", "/srv/work/mesa"))
            .await
            .status,
        StatusCode::CREATED
    );
    assert_eq!(
        get(&api, &s, "/api/v1/admin/launchers/frequent").await.body["spots"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    // The machine goes away: the row stays, named, not connected.
    api.live.apply(CardChange::Updated(Box::new(card(
        "station-launcher",
        AgentKind::Other("launcher".into()),
        "/srv/work",
        Some(info(true)),
        false,
    ))));
    let listed = get(&api, &s, "/api/v1/admin/launchers/frequent").await;
    let isle = listed.body["spots"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["client"] == "codex")
        .unwrap()
        .clone();
    assert_eq!(
        (isle["name"].as_str(), isle["online"].as_bool()),
        (Some("isle"), Some(false))
    );
    assert!(isle["session"].is_null());
}

/// A row the audit trail gave, of a launcher not seen since: its machine
/// comes from the cards of other agents its machine created, else the
/// machine's name, never the launcher's id.
#[tokio::test]
async fn an_old_row_of_a_machine_that_is_off_gets_its_machine() {
    use koine_protocol::{AgentCard, AgentId, AgentKind};

    use crate::app::live::CardChange;
    use crate::ports::{SessionLaunch, Store};

    let api = api();
    let s = login(&api).await;
    assert_eq!(
        post(&api, &s, "/api/v1/admin/namespaces", json!({"name": "obs"}))
            .await
            .status,
        StatusCode::CREATED
    );
    let (_, _, machine) = enroll_machine(&api, &s, "obs", "host").await;
    assert_eq!(
        provision(&api, &machine, "host-launcher", 31).await.status,
        StatusCode::CREATED
    );
    api.world
        .store
        .record_session_launch(
            &SessionLaunch {
                launcher: "obs:host-launcher".into(),
                host: String::new(),
                client: "codex".into(),
                project: "/srv/work/koine".into(),
                at: api.world.clock.now(),
            },
            api.world.clock.now() - chrono::Duration::days(90),
        )
        .unwrap();
    let host = async || {
        let listed = get(&api, &s, "/api/v1/admin/launchers/frequent").await;
        listed.body["spots"][0]["host"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    assert_eq!(host().await, "host", "the machine's name");
    api.live.apply(CardChange::Updated(Box::new(AgentCard {
        id: AgentId::parse("host-codex-koine").unwrap(),
        alias: None,
        namespace: koine_protocol::Namespace::parse("obs").unwrap(),
        kind: AgentKind::Codex,
        host: "host-p16s".into(),
        cwd: "/srv/work/koine".into(),
        description: String::new(),
        online: false,
        since: api.world.clock.now(),
        version: String::new(),
        public_key: None,
        wake: false,
        group_modes: false,
        approvals: Vec::new(),
        launcher: None,
        quota: None,
        os: None,
        arch: None,
        last_failure: None,
        quota_pause: None,
        watches: Vec::new(),
        norms: false,
        for_user: false,
        prompts: false,
    })));
    assert_eq!(
        host().await,
        "host-p16s",
        "from a card its machine's agent left"
    );
    let listed = get(&api, &s, "/api/v1/admin/launchers/frequent").await;
    assert_eq!(
        listed.body["spots"][0]["name"], "host-codex-koine",
        "and its agent names it"
    );
    assert_eq!(listed.body["spots"][0]["online"], false);
}

#[tokio::test]
async fn the_panel_opens_and_closes_sessions_only_as_a_launcher_offers() {
    use koine_protocol::launch::{LaunchCommand, LaunchedSession, LauncherInfo};
    use koine_protocol::{AgentCard, AgentId, AgentKind};

    use crate::app::live::CardChange;

    let api = api();
    let s = login(&api).await;
    let card = |id: &str, kind: AgentKind, cwd: &str, launcher: Option<LauncherInfo>| AgentCard {
        id: AgentId::parse(id).unwrap(),
        alias: None,
        namespace: koine_protocol::Namespace::parse("default").unwrap(),
        kind,
        host: "cachyos".into(),
        cwd: cwd.into(),
        description: String::new(),
        online: true,
        since: api.world.clock.now(),
        version: String::new(),
        public_key: None,
        wake: false,
        group_modes: false,
        norms: false,
        for_user: false,
        prompts: false,
        approvals: Vec::new(),
        launcher,
        quota: None,
        os: Some("linux".into()),
        arch: Some("x86_64".into()),
        last_failure: None,
        quota_pause: None,
        watches: Vec::new(),
    };
    let info = LauncherInfo {
        clients: vec!["codex".into()],
        projects: vec!["/srv/work/devel/koine".into()],
        sessions: vec![LaunchedSession {
            name: "koine-codex-old-123456".into(),
            client: "codex".into(),
            project: "/srv/work/devel/old".into(),
            started_at: chrono::DateTime::UNIX_EPOCH,
        }],
        terminal: Default::default(),
        ..Default::default()
    };
    api.live.apply(CardChange::Updated(Box::new(card(
        "cachyos-launcher",
        AgentKind::Other("launcher".into()),
        "/srv/work",
        Some(info),
    ))));
    api.live.apply(CardChange::Updated(Box::new(card(
        "cachyos-codex-x",
        AgentKind::Codex,
        "/srv/work/x",
        None,
    ))));
    tokio::spawn(api.operator.clone().deliver_first_messages());
    // Let it subscribe to the card feed before anything changes.
    tokio::task::yield_now().await;

    let listed = get(&api, &s, "/api/v1/admin/launchers").await;
    assert_eq!(listed.body.as_array().unwrap().len(), 1, "{}", listed.body);
    assert_eq!(listed.body[0]["clients"], json!(["codex"]));
    assert_eq!(listed.body[0]["os"], "linux");
    assert_eq!(listed.body[0]["arch"], "x86_64");

    let uri = "/api/v1/admin/launchers/default:cachyos-launcher/sessions";
    let refused = [
        json!({"client": "claude", "project": "/srv/work/devel/koine"}),
        json!({"client": "codex", "project": "/etc"}),
    ];
    for body in refused {
        let r = post(&api, &s, uri, body.clone()).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{body}");
    }
    let not_a_launcher = post(
        &api,
        &s,
        "/api/v1/admin/launchers/default:cachyos-codex-x/sessions",
        json!({"client": "codex", "project": "/srv/work/devel/koine"}),
    )
    .await;
    assert_eq!(not_a_launcher.status, StatusCode::CONFLICT);
    assert!(api.operator_bus.delivered.lock().unwrap().is_empty());

    let r = post(
        &api,
        &s,
        uri,
        json!({"client": "codex", "project": "/srv/work/devel/koine", "first_message": "lee el README"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    let (_, env) = api.operator_bus.delivered.lock().unwrap().remove(0);
    assert_eq!(env.to.as_ref().unwrap().as_str(), "cachyos-launcher");
    assert_eq!(
        env.launch,
        Some(LaunchCommand::Start {
            client: "codex".into(),
            project: "/srv/work/devel/koine".into()
        })
    );
    let op_key = api
        .live
        .snapshot()
        .into_iter()
        .find(|c| c.id.is_operator())
        .and_then(|c| c.public_key)
        .expect("operator card");
    assert_eq!(op_key.verify(&env), Ok(()), "signed, launch included");

    // The new session's agent connects: it gets the first message once.
    let new_agent = card(
        "cachyos-codex-koine",
        AgentKind::Codex,
        "/srv/work/devel/koine",
        None,
    );
    api.live
        .apply(CardChange::Updated(Box::new(new_agent.clone())));
    let mut first = None;
    for _ in 0..50 {
        if let Some((_, env)) = api.operator_bus.delivered.lock().unwrap().pop() {
            first = Some(env);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let first = first.expect("first message sent");
    assert_eq!(first.to.unwrap().as_str(), "cachyos-codex-koine");
    assert_eq!(first.text, "lee el README");
    api.live.apply(CardChange::Updated(Box::new(AgentCard {
        description: "changed".into(),
        ..new_agent
    })));
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(
        api.operator_bus.delivered.lock().unwrap().is_empty(),
        "only once"
    );

    let headers = s.write();
    let closed = delete(
        &api,
        &headers,
        "/api/v1/admin/launchers/default:cachyos-launcher/sessions/work",
    )
    .await;
    assert_eq!(closed.status, StatusCode::BAD_REQUEST, "not its session");
    let closed = delete(
        &api,
        &headers,
        "/api/v1/admin/launchers/default:cachyos-launcher/sessions/koine-codex-old-123456",
    )
    .await;
    assert_eq!(closed.status, StatusCode::OK, "{}", closed.body);
    let audit = get(&api, &s, "/api/v1/admin/audit").await;
    let actions: Vec<_> = audit
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["action"].clone())
        .collect();
    assert!(actions.contains(&json!("session_launched")), "{actions:?}");
    assert!(actions.contains(&json!("session_closed")), "{actions:?}");
}

#[tokio::test]
async fn the_panel_watches_and_types_into_a_terminal_only_as_the_host_allows() {
    use koine_protocol::launch::{
        Input, LaunchCommand, LaunchedSession, LauncherInfo, NamedKey, Screen, TerminalAccess,
    };
    use koine_protocol::{AgentCard, AgentId, AgentKind};

    use crate::app::live::CardChange;

    let api = api();
    let s = login(&api).await;
    let session = "koine-codex-x-123456";
    let launcher = |terminal: TerminalAccess| AgentCard {
        id: AgentId::parse("cachyos-launcher").unwrap(),
        alias: None,
        namespace: koine_protocol::Namespace::parse("default").unwrap(),
        kind: AgentKind::Other("launcher".into()),
        host: "cachyos".into(),
        cwd: "/srv/work".into(),
        description: String::new(),
        online: true,
        since: api.world.clock.now(),
        version: String::new(),
        public_key: None,
        wake: false,
        group_modes: false,
        norms: false,
        for_user: false,
        prompts: false,
        approvals: Vec::new(),
        launcher: Some(LauncherInfo {
            clients: vec!["codex".into()],
            projects: vec!["/srv/work/x".into()],
            sessions: vec![LaunchedSession {
                name: session.into(),
                client: "codex".into(),
                project: "/srv/work/x".into(),
                started_at: chrono::DateTime::UNIX_EPOCH,
            }],
            terminal,
            ..Default::default()
        }),
        quota: None,
        os: None,
        arch: None,
        last_failure: None,
        quota_pause: None,
        watches: Vec::new(),
    };
    let set = |terminal| {
        api.live
            .apply(CardChange::Updated(Box::new(launcher(terminal))));
    };
    let base = format!("/api/v1/admin/launchers/default:cachyos-launcher/sessions/{session}");
    let open_screen = |uri: String| {
        let router = api.public.clone();
        let cookie = s.cookie.clone();
        async move {
            let mut req = Request::builder()
                .method("GET")
                .uri(uri)
                .header("cookie", cookie)
                .body(Body::empty())
                .unwrap();
            req.extensions_mut().insert(ConnectInfo(
                "203.0.113.1:40000".parse::<SocketAddr>().unwrap(),
            ));
            router.oneshot(req).await.unwrap()
        }
    };
    let type_keys = |input: Value| {
        let (router, headers, uri) = (api.public.clone(), s.write(), format!("{base}/keys"));
        async move {
            call(
                &router,
                "POST",
                &uri,
                "203.0.113.1",
                &headers,
                json!({ "input": input }),
            )
            .await
        }
    };
    let delivered = || std::mem::take(&mut *api.operator_bus.delivered.lock().unwrap());
    let screen = |name: &str, text: &str| {
        serde_json::to_vec(&Screen {
            session: name.into(),
            cols: 80,
            rows: 24,
            cursor_x: 1,
            cursor_y: 0,
            content: text.into(),
            at: chrono::DateTime::UNIX_EPOCH,
            alternate: false,
            history: 0,
            fitted: false,
            attached: false,
        })
        .unwrap()
    };
    let topic = "koine/v1/default/agents/cachyos-launcher/screen";

    // Off: nothing to see, nothing sent.
    set(TerminalAccess::Off);
    let r = open_screen(format!("{base}/screen")).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(delivered().is_empty());

    // View: the launcher is asked to watch, quietly, and its screens of
    // that session reach the panel.
    set(TerminalAccess::View);
    let listed = get(&api, &s, "/api/v1/admin/launchers").await;
    assert_eq!(listed.body[0]["terminal"], "view");
    let r = open_screen(format!("{base}/screen")).await;
    assert_eq!(r.status(), StatusCode::OK);
    let mut body = r.into_body();
    let sent = delivered();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].1.launch,
        Some(LaunchCommand::Watch {
            session: session.into()
        })
    );
    let not_open =
        open_screen("/api/v1/admin/launchers/default:cachyos-launcher/sessions/work/screen".into())
            .await;
    assert_eq!(not_open.status(), StatusCode::BAD_REQUEST);
    api.operator
        .receive_screen(topic, &screen("koine-codex-other-000000", "not shown"));
    api.operator.receive_screen(
        "koine/v1/default/agents/cachyos-other/screen",
        &screen(session, "not its launcher"),
    );
    api.operator
        .receive_screen(topic, &screen(session, "› Run ls? 1 Yes 2 No"));
    let (event, data) = next_event(&mut body).await.unwrap();
    assert_eq!(event, "screen");
    assert_eq!(data["content"], "› Run ls? 1 Yes 2 No");
    assert_eq!(data["cursor_x"], 1);

    // Typing needs control.
    let answer = json!([{"text": "2"}, {"key": "enter"}]);
    let r = type_keys(answer.clone()).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    set(TerminalAccess::Control);
    let r = type_keys(json!([{"text": "ls\n"}])).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "a newline goes as enter");
    let r = type_keys(answer).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    let sent = delivered();
    assert_eq!(
        sent[0].1.launch,
        Some(LaunchCommand::Keys {
            session: session.into(),
            input: vec![Input::Text("2".into()), Input::Key(NamedKey::Enter)],
        })
    );
    let op_key = api
        .live
        .snapshot()
        .into_iter()
        .find(|c| c.id.is_operator())
        .and_then(|c| c.public_key)
        .expect("operator card");
    assert_eq!(op_key.verify(&sent[0].1), Ok(()));

    // None of it is a message in the launcher's chat.
    let conv = get(
        &api,
        &s,
        "/api/v1/admin/conversations/default:cachyos-launcher",
    )
    .await;
    assert_eq!(conv.body["messages"], json!([]));

    drop(body);
    let audit = get(&api, &s, "/api/v1/admin/audit?limit=3").await;
    let events: Vec<_> = audit
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["action"].as_str().unwrap().to_owned(),
                e["subject"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let subject = format!("default:cachyos-launcher {session}");
    assert_eq!(
        events,
        [
            ("terminal_view_ended".into(), subject.clone()),
            (
                "terminal_input".into(),
                format!("{subject} 1 character, keys enter")
            ),
            ("terminal_viewed".into(), subject),
        ]
    );
}

#[tokio::test]
async fn the_panel_fits_reads_history_and_types_once_per_request_only_where_the_launcher_can() {
    use koine_protocol::launch::{
        FEATURE_FIT, FEATURE_HISTORY, FEATURE_NEWLINE, FEATURE_PAGE_KEYS, Input, LaunchCommand,
        LaunchedSession, LauncherInfo, NamedKey, ScreenHistory, TerminalAccess,
    };
    use koine_protocol::{AgentCard, AgentId, AgentKind};

    use crate::app::live::CardChange;

    let api = api();
    let s = login(&api).await;
    let session = "koine-codex-x-123456";
    let launcher = |terminal: TerminalAccess, features: &[&str]| AgentCard {
        id: AgentId::parse("cachyos-launcher").unwrap(),
        alias: None,
        namespace: koine_protocol::Namespace::parse("default").unwrap(),
        kind: AgentKind::Other("launcher".into()),
        host: "cachyos".into(),
        cwd: "/srv/work".into(),
        description: String::new(),
        online: true,
        since: api.world.clock.now(),
        version: String::new(),
        public_key: None,
        wake: false,
        group_modes: false,
        norms: false,
        for_user: false,
        prompts: false,
        approvals: Vec::new(),
        launcher: Some(LauncherInfo {
            clients: vec!["codex".into()],
            projects: vec!["/srv/work/x".into()],
            sessions: vec![LaunchedSession {
                name: session.into(),
                client: "codex".into(),
                project: "/srv/work/x".into(),
                started_at: chrono::DateTime::UNIX_EPOCH,
            }],
            terminal,
            features: features.iter().map(|f| (*f).to_owned()).collect(),
            newline_clients: vec!["codex".into()],
        }),
        quota: None,
        os: None,
        arch: None,
        last_failure: None,
        quota_pause: None,
        watches: Vec::new(),
    };
    let set = |terminal, features: &[&str]| {
        api.live
            .apply(CardChange::Updated(Box::new(launcher(terminal, features))));
    };
    let base = format!("/api/v1/admin/launchers/default:cachyos-launcher/sessions/{session}");
    let open_screen = |query: &str| {
        let router = api.public.clone();
        let cookie = s.cookie.clone();
        let uri = format!("{base}/screen{query}");
        async move {
            let mut req = Request::builder()
                .method("GET")
                .uri(uri)
                .header("cookie", cookie)
                .body(Body::empty())
                .unwrap();
            req.extensions_mut().insert(ConnectInfo(
                "203.0.113.1:40000".parse::<SocketAddr>().unwrap(),
            ));
            router.oneshot(req).await.unwrap()
        }
    };
    let type_keys = |body: Value| {
        let (router, headers, uri) = (api.public.clone(), s.write(), format!("{base}/keys"));
        async move { call(&router, "POST", &uri, "203.0.113.1", &headers, body).await }
    };
    let delivered = || std::mem::take(&mut *api.operator_bus.delivered.lock().unwrap());
    let commands = || -> Vec<LaunchCommand> {
        delivered()
            .into_iter()
            .filter_map(|(_, e)| e.launch)
            .collect()
    };
    let fit = |cols, rows| LaunchCommand::Fit {
        session: session.into(),
        cols,
        rows,
    };
    let watch = LaunchCommand::Watch {
        session: session.into(),
    };
    let all = [
        FEATURE_FIT,
        FEATURE_HISTORY,
        FEATURE_NEWLINE,
        FEATURE_PAGE_KEYS,
    ];

    // An older launcher announces nothing: no fit, no new keys, no history;
    // the panel's request id still types once.
    set(TerminalAccess::Control, &[]);
    let listed = get(&api, &s, "/api/v1/admin/launchers").await;
    assert_eq!(listed.body[0]["features"], json!([]));
    let old = open_screen("?cols=46&rows=30").await;
    assert_eq!(old.status(), StatusCode::OK);
    assert_eq!(old.headers()["cache-control"], "no-store");
    assert_eq!(
        commands(),
        std::slice::from_ref(&watch),
        "never a command it would drop"
    );
    drop(old);
    for key in ["newline", "page_up"] {
        let r = type_keys(json!({"input": [{"key": key}]})).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
        assert!(
            r.body["error"].as_str().unwrap().contains("update koine"),
            "{}",
            r.body
        );
    }
    let h = get(&api, &s, &format!("{base}/history")).await;
    assert_eq!(h.status, StatusCode::FORBIDDEN);
    assert!(commands().is_empty());
    let once = json!({"id": "req-1", "input": [{"text": "2"}]});
    assert_eq!(type_keys(once.clone()).await.status, StatusCode::NO_CONTENT);
    assert_eq!(
        type_keys(once.clone()).await.status,
        StatusCode::NO_CONTENT,
        "the browser repeats it"
    );
    assert_eq!(commands().len(), 1, "typed once");
    let other = type_keys(json!({"id": "req-1", "input": [{"text": "3"}]})).await;
    assert_eq!(
        other.status,
        StatusCode::BAD_REQUEST,
        "same id, other keys: {}",
        other.body
    );
    let bad = type_keys(json!({"id": "a b", "input": [{"text": "3"}]})).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert!(commands().is_empty());
    // Repeats arriving together still type once.
    let twice = json!({"id": "req-2", "input": [{"text": "4"}, {"key": "enter"}]});
    let (a, b) = tokio::join!(type_keys(twice.clone()), type_keys(twice));
    assert_eq!(
        (a.status, b.status),
        (StatusCode::NO_CONTENT, StatusCode::NO_CONTENT)
    );
    assert_eq!(commands().len(), 1);

    // A launcher that fits: the smallest screen that asks wins; a computer
    // does not ask; nothing is asked when the last phone goes.
    set(TerminalAccess::Control, &all);
    let listed = get(&api, &s, "/api/v1/admin/launchers").await;
    assert_eq!(listed.body[0]["features"], json!(all));
    assert_eq!(listed.body[0]["newline_clients"], json!(["codex"]));
    let wide = open_screen("?cols=60&rows=20").await;
    assert_eq!(commands(), [watch.clone(), fit(60, 20)]);
    let narrow = open_screen("?cols=46&rows=30").await;
    assert_eq!(commands(), [watch.clone(), fit(46, 20)]);
    let desk = open_screen("").await;
    assert_eq!(commands(), std::slice::from_ref(&watch));
    let tiny = open_screen("?cols=5&rows=2").await;
    assert_eq!(
        commands(),
        [watch.clone(), fit(40, 12)],
        "clamped to what a launcher fits"
    );
    drop(tiny);
    drop(narrow);
    drop(wide);
    assert!(
        commands().is_empty(),
        "no unfit: the launcher's lease ends on its own"
    );
    drop(desk);
    let audit = get(&api, &s, "/api/v1/admin/audit?limit=40").await;
    let subjects: Vec<String> = audit
        .body
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["action"].as_str().unwrap().starts_with("terminal_fit"))
        .map(|e| {
            format!(
                "{} {}",
                e["action"].as_str().unwrap(),
                e["subject"].as_str().unwrap()
            )
        })
        .collect();
    let subject = format!("default:cachyos-launcher {session}");
    assert_eq!(
        subjects,
        [
            format!("terminal_fit_ended {subject}"),
            format!("terminal_fitted {subject} 40x12"),
            format!("terminal_fitted {subject} 46x20"),
            format!("terminal_fitted {subject} 60x20"),
        ]
    );

    // New keys go through.
    let r = type_keys(
        json!({"input": [{"text": "a"}, {"key": "newline"}, {"text": "b"}, {"key": "page_up"}]}),
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    assert_eq!(
        commands(),
        [LaunchCommand::Keys {
            session: session.into(),
            input: vec![
                Input::Text("a".into()),
                Input::Key(NamedKey::Newline),
                Input::Text("b".into()),
                Input::Key(NamedKey::PageUp),
            ],
        }]
    );

    // History: asked of the launcher, answered on its screen topic.
    let topic = "koine/v1/default/agents/cachyos-launcher/screen";
    let answer = |request: &str, session: &str| {
        serde_json::to_vec(&ScreenHistory {
            session: session.into(),
            request: request.into(),
            content: "old 1\nold 2\nold 3\n> now\n".into(),
            cols: 80,
            lines: 3,
            truncated: false,
            alternate: false,
            at: chrono::DateTime::UNIX_EPOCH,
        })
        .unwrap()
    };
    let launcher_side = async {
        for _ in 0..200 {
            let found = commands().into_iter().find_map(|c| match c {
                LaunchCommand::History { request, lines, .. } => Some((request, lines)),
                _ => None,
            });
            if let Some((request, lines)) = found {
                assert_eq!(lines, 2000, "clamped");
                api.operator
                    .receive_screen(topic, &answer(&request, "koine-codex-other-000000"));
                api.operator.receive_screen(
                    "koine/v1/default/agents/cachyos-other/screen",
                    &answer(&request, session),
                );
                api.operator
                    .receive_screen(topic, &answer(&request, session));
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        panic!("no history command");
    };
    let history_uri = format!("{base}/history?lines=99999");
    let (h, ()) = tokio::join!(get(&api, &s, &history_uri), launcher_side);
    assert_eq!(h.status, StatusCode::OK, "{}", h.body);
    assert_eq!(h.headers["cache-control"], "no-store");
    assert_eq!(h.body["content"], "old 1\nold 2\nold 3\n> now\n");
    assert_eq!(h.body["lines"], 3);
    let audit = get(&api, &s, "/api/v1/admin/audit?limit=1").await;
    assert_eq!(audit.body[0]["action"], "terminal_history_viewed");
    assert_eq!(audit.body[0]["subject"], format!("{subject} 3 lines"));

    // View only: history yes; fit and typing no.
    set(TerminalAccess::View, &all);
    let viewer = open_screen("?cols=46&rows=30").await;
    assert_eq!(commands(), std::slice::from_ref(&watch));
    drop(viewer);
    let r = type_keys(json!({"input": [{"key": "newline"}]})).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(commands().is_empty());
}

#[tokio::test]
async fn an_agent_reads_the_record_only_while_the_operator_lets_it() {
    let api = api();
    let s = login(&api).await;
    assert_eq!(
        post(&api, &s, "/api/v1/admin/namespaces", json!({"name": "obs"}))
            .await
            .status,
        StatusCode::CREATED
    );
    let (_, _, machine) = enroll_machine(&api, &s, "obs", "host").await;
    let enrolled = provision(&api, &machine, "host-codex", 21).await;
    assert_eq!(enrolled.status, StatusCode::CREATED);
    let bearer = format!("Bearer {}", enrolled.body["token"].as_str().unwrap());
    let auth = [("authorization", bearer.as_str())];
    let read = |body: Value| {
        let public = api.public.clone();
        async move {
            call(
                &public,
                "POST",
                "/api/v1/confirmations/log",
                "198.51.100.2",
                &auth,
                body,
            )
            .await
        }
    };
    let refused = read(json!({})).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert!(
        refused.body["error"]
            .as_str()
            .unwrap()
            .contains("Only the operator can let you")
    );
    assert_eq!(
        call(
            &api.public,
            "POST",
            "/api/v1/confirmations/log",
            "198.51.100.2",
            &[],
            json!({})
        )
        .await
        .status,
        StatusCode::UNAUTHORIZED
    );

    let agent = koine_protocol::AgentIdentity::parse("obs:host-codex").unwrap();
    // The list the panel asks for, as the panel asks for it.
    api.confirmations
        .requested(&koine_protocol::approval::ApprovalRequest {
            id: koine_protocol::MessageId::parse("r-rows").unwrap(),
            agent: agent.clone(),
            conversation: "c".into(),
            tool: "run_command".into(),
            summary: "make check".into(),
            truncated: false,
            cwd: "/w".into(),
            expires_at: api.world.clock.now() + chrono::Duration::minutes(5),
            detail: None,
            questions: Vec::new(),
            asked_at: None,
            ring_at: None,
        });
    for rows in ["true", "1"] {
        let listed = get(
            &api,
            &s,
            &format!("/api/v1/admin/confirmations?days=1&rows={rows}"),
        )
        .await;
        assert_eq!(
            listed.status,
            StatusCode::OK,
            "rows={rows}: {}",
            listed.body
        );
        assert_eq!(
            listed.body["rows"][0]["first"]["command"], "make check",
            "rows={rows}"
        );
    }
    assert_eq!(
        get(&api, &s, "/api/v1/admin/confirmations?rows=yes")
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    api.confirmations.grant_reader(&agent, "admin").unwrap();
    let listed = get(&api, &s, "/api/v1/admin/confirmations/readers").await;
    assert_eq!(listed.body["readers"][0]["agent"], "obs:host-codex");
    let page = read(json!({"order": "repeated", "text": "cargo"})).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert_eq!(page.headers["cache-control"], "no-store");
    assert_eq!(page.body["requests"], 0);
    assert_eq!(page.body["order"], "repeated");
    assert_eq!(
        read(json!({"since": "not a time"})).await.status,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    let removed = call(
        &api.public,
        "DELETE",
        "/api/v1/admin/confirmations/readers/obs:host-codex",
        "203.0.113.1",
        &s.write(),
        Value::Null,
    )
    .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT);
    assert_eq!(
        read(json!({})).await.status,
        StatusCode::FORBIDDEN,
        "taken back"
    );
    let audit = get(&api, &s, "/api/v1/admin/audit?limit=20").await;
    let actions: Vec<&str> = audit
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    for action in [
        "confirmation_reader_granted",
        "confirmation_reader_removed",
        "confirmation_log_read",
    ] {
        assert!(actions.contains(&action), "{actions:?}");
    }
}

#[tokio::test]
async fn bridges_report_only_about_themselves_and_admins_read_the_events() {
    let api = api();
    let s = login(&api).await;
    assert_eq!(
        post(&api, &s, "/api/v1/admin/namespaces", json!({"name": "obs"}))
            .await
            .status,
        StatusCode::CREATED
    );
    let (_, _, machine) = enroll_machine(&api, &s, "obs", "host").await;
    let enrolled = provision(&api, &machine, "host-codex", 21).await;
    assert_eq!(enrolled.status, StatusCode::CREATED);
    let bearer = format!("Bearer {}", enrolled.body["token"].as_str().unwrap());
    let auth = [("authorization", bearer.as_str())];
    let at = api.world.clock.now().to_rfc3339();
    let event =
        json!({"type": "delivery", "at": at, "outcome": "ok", "latency_ms": 12, "bound": true});
    let post_events = |body: Value| {
        let public = api.public.clone();
        async move {
            call(
                &public,
                "POST",
                "/api/v1/telemetry",
                "198.51.100.2",
                &auth,
                body,
            )
            .await
        }
    };

    let ok = post_events(json!({"events": [event.clone()], "dropped": 2})).await;
    assert_eq!(ok.status, StatusCode::ACCEPTED, "{}", ok.body);
    assert_eq!(ok.body["accepted"], 1);
    for (body, status) in [
        // The agent comes from the token: a batch cannot name another.
        (
            json!({"events": [event.clone()], "agent": "obs:other"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"events": [{"type": "keystrokes", "at": at}]}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"events": vec![event.clone(); 101]}),
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
        (
            json!({"events": [{"type": "stop", "at": "2000-01-01T00:00:00Z", "clean": true}]}),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let r = post_events(body.clone()).await;
        assert_eq!(r.status, status, "{body}: {}", r.body);
    }
    let anonymous = call(
        &api.public,
        "POST",
        "/api/v1/telemetry",
        "198.51.100.2",
        &[],
        json!({"events": [event]}),
    )
    .await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);

    let no_session = call(
        &api.public,
        "GET",
        "/api/v1/admin/telemetry",
        PANEL_PEER,
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(no_session.status, StatusCode::UNAUTHORIZED);
    let listed = get(
        &api,
        &s,
        "/api/v1/admin/telemetry?agent=obs:host-codex&limit=10",
    )
    .await;
    assert_eq!(listed.status, StatusCode::OK);
    let rows = listed.body.as_array().unwrap();
    assert_eq!(rows.len(), 2, "{}", listed.body);
    assert_eq!(rows[0]["type"], "lost");
    assert_eq!(rows[1]["type"], "delivery");
    assert_eq!(rows[1]["agent"], "obs:host-codex");
    assert_eq!(rows[1]["source"], "bridge");
    assert_eq!(rows[1]["data"]["latency_ms"], 12);
    for bad in ["type=keystrokes", "agent=not-an-identity", "colour=red"] {
        let r = get(&api, &s, &format!("/api/v1/admin/telemetry?{bad}")).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    assert_eq!(api.telemetry.accepted(), 1);
}

#[tokio::test]
async fn admins_set_each_clients_reserve_and_bridges_read_it_with_their_token() {
    let api = api();
    let s = login(&api).await;
    let r = get(&api, &s, "/api/v1/admin/quota-reserves").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        r.body,
        json!({"reserves": {
            "antigravity": {"short": 0.15, "long": 0.05},
            "codex": {"short": 0.15, "long": 0.05},
        }})
    );
    let r = put(
        &api,
        &s,
        "/api/v1/admin/quota-reserves/codex",
        json!({"short": 0.2, "long": 0.08}),
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    for (uri, body, status) in [
        (
            "/api/v1/admin/quota-reserves/claude",
            json!({"short": 0.2, "long": 0.08}),
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/v1/admin/quota-reserves/codex",
            json!({"short": 0.95, "long": 0.08}),
            StatusCode::BAD_REQUEST,
        ),
        (
            "/api/v1/admin/quota-reserves/codex",
            json!({"short": 0.2}),
            StatusCode::BAD_REQUEST,
        ),
        (
            "/api/v1/admin/quota-reserves/codex",
            json!({"short": 0.2, "long": 0.1, "x": 1}),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        assert_eq!(put(&api, &s, uri, body).await.status, status, "{uri}");
    }
    let audit = get(&api, &s, "/api/v1/admin/audit").await;
    assert!(
        audit.body.to_string().contains("quota_reserve_changed"),
        "{}",
        audit.body
    );

    // A bridge reads them with its token, and only with one.
    assert_eq!(
        post(&api, &s, "/api/v1/admin/namespaces", json!({"name": "obs"}))
            .await
            .status,
        StatusCode::CREATED
    );
    let (_, _, machine) = enroll_machine(&api, &s, "obs", "host").await;
    let enrolled = provision(&api, &machine, "host-codex", 21).await;
    let bearer = format!("Bearer {}", enrolled.body["token"].as_str().unwrap());
    let r = call(
        &api.public,
        "GET",
        "/api/v1/quota/reserves",
        "198.51.100.2",
        &[("authorization", bearer.as_str())],
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        r.body["reserves"]["codex"],
        json!({"short": 0.2, "long": 0.08})
    );
    assert_eq!(
        r.body["reserves"]["antigravity"],
        json!({"short": 0.15, "long": 0.05})
    );
    let r = call(
        &api.public,
        "GET",
        "/api/v1/quota/reserves",
        "198.51.100.2",
        &[("authorization", "Bearer nope")],
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn admins_let_an_agent_ignore_the_reserve_until_its_reset_and_take_it_back() {
    let api = api();
    let s = login(&api).await;
    assert_eq!(
        post(&api, &s, "/api/v1/admin/namespaces", json!({"name": "obs"}))
            .await
            .status,
        StatusCode::CREATED
    );
    let (_, _, machine) = enroll_machine(&api, &s, "obs", "host").await;
    let enrolled = provision(&api, &machine, "host-codex", 22).await;
    let bearer = format!("Bearer {}", enrolled.body["token"].as_str().unwrap());
    let reserves = async || {
        call(
            &api.public,
            "GET",
            "/api/v1/quota/reserves",
            "198.51.100.2",
            &[("authorization", bearer.as_str())],
            Value::Null,
        )
        .await
    };
    let uri = "/api/v1/admin/agents/obs:host-codex/quota-override";

    // Paused until a reset three hours ahead: the override lasts until then.
    let now = api.world.clock.now();
    let reset = now + chrono::Duration::hours(3);
    let mut card = panel_card("obs", "host-codex", true);
    card.quota_pause = Some(koine_protocol::QuotaPause {
        since: now,
        until: Some(reset),
        windows: vec!["5h".into()],
    });
    api.live
        .apply(crate::app::live::CardChange::Updated(Box::new(card)));
    assert_eq!(
        call(&api.public, "PUT", uri, PANEL_PEER, &s.read(), Value::Null)
            .await
            .status,
        StatusCode::FORBIDDEN,
        "a change needs the CSRF token"
    );
    let r = put(&api, &s, uri, Value::Null).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["until"], json!(reset));
    assert_eq!(reserves().await.body["ignore_until"], json!(reset));
    let agents = get(&api, &s, "/api/v1/admin/agents").await;
    let row = agents
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == "obs:host-codex")
        .unwrap()
        .clone();
    assert_eq!(row["quota_override_until"], json!(reset));

    // Taken back: the bridge reads no override, and a second removal finds none.
    assert_eq!(
        delete(&api, &s.write(), uri).await.status,
        StatusCode::NO_CONTENT
    );
    assert!(reserves().await.body.get("ignore_until").is_none());
    assert_eq!(
        delete(&api, &s.write(), uri).await.status,
        StatusCode::NOT_FOUND
    );

    // Without a pause with an end, it lasts a day.
    api.live
        .apply(crate::app::live::CardChange::Updated(Box::new(panel_card(
            "obs",
            "host-codex",
            true,
        ))));
    let r = put(&api, &s, uri, Value::Null).await;
    assert_eq!(
        r.body["until"],
        json!(now + crate::app::reserves::OVERRIDE_CAP)
    );
    assert_eq!(
        put(
            &api,
            &s,
            "/api/v1/admin/agents/not-an-id/quota-override",
            Value::Null
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    let audit = get(&api, &s, "/api/v1/admin/audit").await.body.to_string();
    assert!(audit.contains("quota_override_set"), "{audit}");
    assert!(audit.contains("quota_override_cleared"), "{audit}");
}

fn host_card(id: &str, host: &str) -> koine_protocol::AgentCard {
    let mut card = panel_card("ns", id, true);
    card.host = host.into();
    card
}

#[tokio::test]
async fn hosts_get_labels_that_no_two_hosts_share() {
    use crate::app::live::CardChange;
    let api = api();
    for (id, host) in [("a", "cachyos-x8664"), ("b", "vps-aa77eed6")] {
        api.live
            .apply(CardChange::Updated(Box::new(host_card(id, host))));
    }
    let url = |host: &str| format!("/api/v1/admin/host-labels/{host}");

    // No session, no labels; no CSRF header, no change.
    let label = json!({"label": "Build box"});
    for (method, uri) in [
        ("GET", "/api/v1/admin/host-labels".to_owned()),
        ("PUT", url("vps-aa77eed6")),
        ("DELETE", url("vps-aa77eed6")),
    ] {
        let r = call(&api.public, method, &uri, PANEL_PEER, &[], label.clone()).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{method} {uri}");
    }
    let s = login(&api).await;
    let r = call(
        &api.public,
        "PUT",
        &url("vps-aa77eed6"),
        PANEL_PEER,
        &s.read(),
        label.clone(),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    let feed = open_feed(&api, &s.read()).await;
    let mut feed = feed.into_body();
    for expected in ["snapshot", "approvals", "host_labels", "favorites"] {
        assert_eq!(next_event(&mut feed).await.unwrap().0, expected);
    }

    let r = put(
        &api,
        &s,
        &url("vps-aa77eed6"),
        json!({"label": "  Build box "}),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!(
        r.body,
        json!({"host": "vps-aa77eed6", "label": "Build box"})
    );
    let (name, pushed) = next_event(&mut feed).await.unwrap();
    assert_eq!(name, "host_labels");
    assert_eq!(
        (pushed[0]["host"].as_str(), pushed[0]["label"].as_str()),
        (Some("vps-aa77eed6"), Some("Build box"))
    );
    let listed = get(&api, &s, "/api/v1/admin/host-labels").await;
    assert_eq!(listed.status, StatusCode::OK);
    assert_eq!(listed.body, pushed, "the feed and the listing agree");

    // Taken: another label, or the name of a host without one.
    for (host, taken, owner) in [
        ("cachyos-x8664", " build BOX", "vps-aa77eed6"),
        ("vps-aa77eed6", "CachyOS-X8664", "cachyos-x8664"),
    ] {
        let r = put(&api, &s, &url(host), json!({"label": taken})).await;
        assert_eq!(r.status, StatusCode::CONFLICT, "{taken}");
        let reason = r.body["error"].as_str().unwrap();
        assert!(reason.contains(owner), "{reason}");
    }
    for bad in ["a\tb", "<script>", &"x".repeat(49)] {
        let r = put(&api, &s, &url("vps-aa77eed6"), json!({"label": bad})).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }

    // A labelled host frees its detected name, and can't take it back
    // while another host shows it.
    let r = put(
        &api,
        &s,
        &url("cachyos-x8664"),
        json!({"label": "VPS-aa77eed6"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    let r = delete(&api, &s.write(), &url("vps-aa77eed6")).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    let r = put(&api, &s, &url("cachyos-x8664"), json!({"label": ""})).await;
    assert_eq!(r.body, json!({"host": "cachyos-x8664", "label": null}));
    let r = delete(&api, &s.write(), &url("vps-aa77eed6")).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    let listed = get(&api, &s, "/api/v1/admin/host-labels").await;
    assert_eq!(listed.body, json!([]));

    let s_ = |v: &str| v.to_owned();
    assert_eq!(
        latest_events(&api, &s, 4).await,
        [
            (s_("host_label_cleared"), s_("vps-aa77eed6"), s_("admin")),
            (s_("host_label_cleared"), s_("cachyos-x8664"), s_("admin")),
            (
                s_("host_label_set"),
                s_("cachyos-x8664 VPS-aa77eed6"),
                s_("admin")
            ),
            (
                s_("host_label_set"),
                s_("vps-aa77eed6 Build box"),
                s_("admin")
            ),
        ]
    );
}

#[tokio::test]
async fn admins_read_counters_by_host_and_group_and_export_the_filtered_events() {
    let api = api();
    let s = login(&api).await;
    assert_eq!(
        post(&api, &s, "/api/v1/admin/namespaces", json!({"name": "obs"}))
            .await
            .status,
        StatusCode::CREATED
    );
    let (_, _, machine) = enroll_machine(&api, &s, "obs", "host").await;
    let enrolled = provision(&api, &machine, "host-codex", 23).await;
    let bearer = format!("Bearer {}", enrolled.body["token"].as_str().unwrap());
    let r = post(
        &api,
        &s,
        "/api/v1/admin/groups",
        json!({"namespace": "obs", "name": "docs"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    let r = put(
        &api,
        &s,
        "/api/v1/admin/groups/obs:docs/members/host-codex",
        Value::Null,
    )
    .await;
    assert!(r.status.is_success(), "{}", r.body);

    let at = api.world.clock.now().to_rfc3339();
    let batch = json!({"events": [
        {"type": "delivery", "at": at, "outcome": "ok", "latency_ms": 12, "bound": true},
        {"type": "delivery", "at": at, "outcome": "failed", "reason": "timeout", "latency_ms": 5000, "bound": true},
        {"type": "turn", "at": at, "outcome": "refused", "retry_after_secs": 30},
    ], "dropped": 2});
    let r = call(
        &api.public,
        "POST",
        "/api/v1/telemetry",
        "198.51.100.2",
        &[("authorization", bearer.as_str())],
        batch,
    )
    .await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.body);

    // Counters: the agent has no card, so it sits under its machine.
    let r = get(&api, &s, "/api/v1/admin/telemetry/summary?window=1h").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["window"], "1h");
    assert_eq!(r.body["hosts"][0]["host"], "host");
    assert_eq!(r.body["hosts"][0]["agents"], 1);
    let counters = &r.body["hosts"][0]["counters"];
    assert_eq!(counters["delivered"], 1);
    assert_eq!(counters["failed"]["timeout"], 1);
    assert_eq!(counters["turns_refused"], 1);
    assert_eq!(counters["lost"], 2);
    assert_eq!(r.body["groups"][0]["id"], "obs:docs");
    assert_eq!(r.body["groups"][0]["counters"]["delivered"], 1);
    assert_eq!(r.body["total"]["delivered"], 1);
    assert_eq!(
        get(&api, &s, "/api/v1/admin/telemetry/summary").await.body["window"],
        "24h"
    );
    for bad in ["window=90d", "window=1h&agent=x"] {
        let r = get(&api, &s, &format!("/api/v1/admin/telemetry/summary?{bad}")).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }

    // Export: JSON Lines of the filtered query, oldest first.
    let export = async |query: &str| {
        call_raw(
            &api.public,
            "GET",
            &format!("/api/v1/admin/telemetry/export?{query}"),
            &s.read(),
            "application/json",
            Vec::new(),
        )
        .await
    };
    let (status, headers, body) = export("agent=obs:host-codex&type=delivery").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "application/x-ndjson");
    assert_eq!(
        headers["content-disposition"],
        "attachment; filename=\"koine-events-obs-host-codex.jsonl\""
    );
    assert_eq!(headers["x-koine-export-truncated"], "false");
    let lines: Vec<Value> = String::from_utf8(body)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert!(lines.iter().all(|l| l["type"] == "delivery"));
    assert_eq!(lines[0]["data"]["outcome"], "ok");
    assert_eq!(lines[1]["data"]["reason"], "timeout");
    let (_, _, body) = export("type=lost").await;
    assert_eq!(String::from_utf8(body).unwrap().lines().count(), 1);
    let later = (api.world.clock.now() + chrono::Duration::hours(1))
        .to_rfc3339()
        .replace('+', "%2B");
    let (_, _, body) = export(&format!("since={later}")).await;
    assert!(body.is_empty());
    for bad in [
        "type=keystrokes",
        "agent=nope",
        "limit=10",
        "before=3",
        "since=2026-12-08T10:00:00Z&until=2026-12-08T09:00:00Z",
    ] {
        assert_eq!(export(bad).await.0, StatusCode::BAD_REQUEST, "{bad}");
    }

    // Usage: quota readings with the account, keyed again by koined.
    let account = "ab".repeat(32);
    let now = api.world.clock.now();
    let reading = |min: i64, remaining: f64| {
        let at = (now - chrono::Duration::minutes(min)).to_rfc3339();
        json!({"type": "quota", "at": at, "window": "5h", "remaining": remaining,
               "measured_at": at, "account": account})
    };
    let turn_at = (now - chrono::Duration::minutes(9)).to_rfc3339();
    let batch = json!({"events": [
        reading(10, 0.9),
        {"type": "turn", "at": turn_at, "outcome": "taken"},
        reading(8, 0.85),
        reading(2, 0.85),
    ]});
    let r = call(
        &api.public,
        "POST",
        "/api/v1/telemetry",
        "198.51.100.2",
        &[("authorization", bearer.as_str())],
        batch,
    )
    .await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.body);
    let r = get(&api, &s, "/api/v1/admin/telemetry/usage?window=1h").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.body["window"], "1h");
    let quota = &r.body["quota"][0];
    let key = quota["owner"]["account"].as_str().unwrap();
    assert!(key.len() == 32 && !account.contains(key));
    assert_eq!(quota["agents"], json!(["obs:host-codex"]));
    assert_eq!(
        (quota["turns"].clone(), quota["koine"]["episodes"].clone()),
        (json!(1), json!(1))
    );
    assert!((quota["per_turn"]["p50"].as_f64().unwrap() - 0.05).abs() < 1e-9);
    let agent = &r.body["agents"][0];
    assert_eq!(agent["agent"], "obs:host-codex");
    assert_eq!(
        (
            agent["delivered"].clone(),
            agent["failed"]["timeout"].clone()
        ),
        (json!(1), json!(1))
    );
    assert_eq!(agent["latency_ms"]["max"], 12.0);
    assert_eq!(r.body["failures_by_hour"].as_array().unwrap().len(), 24);
    assert_eq!(
        get(&api, &s, "/api/v1/admin/telemetry/usage").await.body["window"],
        "7d"
    );
    for bad in ["window=90d", "window=1h&agent=x"] {
        let r = get(&api, &s, &format!("/api/v1/admin/telemetry/usage?{bad}")).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }

    // Only with an administrator's session: not anonymously, not with an
    // agent's token.
    for path in [
        "/api/v1/admin/telemetry/summary",
        "/api/v1/admin/telemetry/export",
        "/api/v1/admin/telemetry/usage",
    ] {
        for auth in [vec![], vec![("authorization", bearer.as_str())]] {
            let r = call(&api.public, "GET", path, PANEL_PEER, &auth, Value::Null).await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{path}");
        }
    }
}

fn online(ns: &str, id: &str) -> koine_protocol::AgentCard {
    koine_protocol::AgentCard {
        id: koine_protocol::AgentId::parse(id).unwrap(),
        alias: None,
        namespace: koine_protocol::Namespace::parse(ns).unwrap(),
        kind: koine_protocol::AgentKind::Codex,
        host: "m".into(),
        cwd: "/w".into(),
        description: String::new(),
        online: true,
        since: chrono::DateTime::UNIX_EPOCH,
        version: String::new(),
        public_key: None,
        wake: true,
        group_modes: true,
        norms: false,
        for_user: false,
        prompts: false,
        approvals: Vec::new(),
        launcher: None,
        quota: None,
        os: None,
        arch: None,
        last_failure: None,
        quota_pause: None,
        watches: Vec::new(),
    }
}

#[tokio::test]
async fn a_group_task_is_written_split_done_and_closed_over_http() {
    let api = api();
    let s = login(&api).await;
    post(
        &api,
        &s,
        "/api/v1/admin/namespaces",
        json!({"name": "team"}),
    )
    .await;
    let (_, _, machine) = enroll_machine(&api, &s, "team", "m").await;
    let mut bearer = std::collections::HashMap::new();
    for (n, id) in [(31, "m-lead"), (32, "m-web")] {
        let enrolled = provision(&api, &machine, id, n).await;
        bearer.insert(
            id,
            format!("Bearer {}", enrolled.body["token"].as_str().unwrap()),
        );
        api.live
            .apply(crate::app::live::CardChange::Updated(Box::new(online(
                "team", id,
            ))));
    }
    let as_agent = async |id: &str, method: &str, uri: &str, body: Value| {
        call(
            &api.public,
            method,
            uri,
            "198.51.100.2",
            &[("authorization", bearer[id].as_str())],
            body,
        )
        .await
    };
    post(
        &api,
        &s,
        "/api/v1/admin/groups",
        json!({"namespace": "team", "name": "payments"}),
    )
    .await;
    for id in ["m-lead", "m-web"] {
        put(
            &api,
            &s,
            &format!("/api/v1/admin/groups/team:payments/members/{id}"),
            Value::Null,
        )
        .await;
    }
    let r = put(
        &api,
        &s,
        "/api/v1/admin/groups/team:payments/coordinators",
        json!({"coordinator": "m-lead", "substitute": null}),
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let r = put(
        &api,
        &s,
        "/api/v1/admin/agents/team:m-web/capabilities",
        json!({"capabilities": ["push", "nope"]}),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    let r = post(
        &api,
        &s,
        "/api/v1/admin/tasks",
        json!({"group": "team:payments", "title": "Refunds", "description": "Add refunds."}),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
    let task = r.body["id"].as_str().unwrap().to_owned();
    let notice = api.task_notices.lock().unwrap().try_recv().unwrap();
    assert_eq!(notice.to.to_string(), "team:m-lead");

    let r = as_agent("m-lead", "GET", "/api/v1/tasks", Value::Null).await;
    assert_eq!(r.body["tasks"][0]["you_coordinate"], true);
    let new_subtask = json!({"title": "Endpoint", "description": "POST /refunds"});
    let uri = format!("/api/v1/tasks/{task}/subtasks");
    let r = as_agent("m-web", "POST", &uri, new_subtask.clone()).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = as_agent("m-lead", "POST", &uri, new_subtask).await;
    assert_eq!(r.status, StatusCode::CREATED);
    let sub = r.body["id"].as_str().unwrap().to_owned();
    let r = as_agent(
        "m-lead",
        "POST",
        &format!("/api/v1/subtasks/{sub}/assign"),
        json!({"to": "m-web"}),
    )
    .await;
    assert_eq!(
        (r.status, r.body["owner"].clone()),
        (StatusCode::OK, json!("m-web"))
    );

    let r = as_agent(
        "m-web",
        "GET",
        &format!("/api/v1/subtasks/{sub}"),
        Value::Null,
    )
    .await;
    assert_eq!(r.body["subtask"]["written_by"], "m-lead");
    let r = as_agent(
        "m-web",
        "POST",
        &format!("/api/v1/subtasks/{sub}/complete"),
        json!({"summary": ""}),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = as_agent(
        "m-web",
        "POST",
        &format!("/api/v1/subtasks/{sub}/complete"),
        json!({"summary": "done"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let r = as_agent(
        "m-lead",
        "POST",
        &format!("/api/v1/tasks/{task}/submit"),
        json!({"summary": "ready"}),
    )
    .await;
    assert_eq!(r.body["state"], "review");

    let overview = get(&api, &s, "/api/v1/admin/tasks").await;
    assert_eq!(overview.body["tasks"][0]["state"], "review");
    assert_eq!(overview.body["coordinators"][0]["current"], "m-lead");
    // A malformed note is an error, not an empty note.
    let (status, _, body) = call_raw(
        &api.public,
        "POST",
        &format!("/api/v1/admin/tasks/{task}/reopen"),
        &s.write(),
        "application/json",
        br#"{"note": "#.to_vec(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "{}",
        String::from_utf8_lossy(&body)
    );
    // Bodies are capped.
    let (status, _, _) = call_raw(
        &api.public,
        "POST",
        "/api/v1/admin/tasks",
        &s.write(),
        "application/json",
        serde_json::to_vec(&json!({"group": "team:payments", "title": "big", "description": "x".repeat(super::api_tasks::MAX_BODY)})).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    let r = post(
        &api,
        &s,
        &format!("/api/v1/admin/tasks/{task}/close"),
        json!({}),
    )
    .await;
    assert_eq!(r.body["state"], "closed");
    let r = post(
        &api,
        &s,
        &format!("/api/v1/admin/tasks/{task}/explode"),
        json!({}),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = call(
        &api.public,
        "GET",
        "/api/v1/tasks",
        "198.51.100.2",
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
}

async fn add_device(api: &Api, s: &Session, name: &str) -> (String, String) {
    let r = call(
        &api.public,
        "POST",
        "/api/v1/admin/devices",
        "203.0.113.1",
        &s.write(),
        json!({"name": name}),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    assert_eq!(r.headers["cache-control"], "no-store");
    assert_eq!(r.body["push_available"], true);
    let field = |k: &str| r.body[k].as_str().unwrap().to_owned();
    (field("id"), field("secret"))
}

async fn device_login(api: &Api, id: &str, secret: &str, peer: &str) -> Resp {
    call(
        &api.public,
        "POST",
        "/api/v1/auth/device",
        peer,
        &[],
        json!({"device_id": id, "secret": secret}),
    )
    .await
}

fn device_session(r: Resp) -> Session {
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    Session {
        cookie: r.headers["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned(),
        csrf: r.body["csrf"].as_str().unwrap().to_owned(),
        body: r.body,
    }
}

#[tokio::test]
async fn a_device_signs_in_with_its_secret_until_it_is_revoked() {
    let api = api();
    let peer = "203.0.113.1";
    let s = login(&api).await;
    let no_csrf = call(
        &api.public,
        "POST",
        "/api/v1/admin/devices",
        peer,
        &s.read(),
        json!({"name": "Pixel"}),
    )
    .await;
    assert_eq!(no_csrf.status, StatusCode::FORBIDDEN);
    let (id, secret) = add_device(&api, &s, " Pixel ").await;
    let (other, _) = add_device(&api, &s, "Tablet").await;

    // The same answer as the password and the code give.
    let r = device_login(&api, &id, &secret, peer).await;
    assert_eq!(r.headers["cache-control"], "no-store");
    for attr in ["HttpOnly", "SameSite=Strict", "Secure", "Max-Age="] {
        assert!(r.headers["set-cookie"].to_str().unwrap().contains(attr));
    }
    let phone = device_session(r);
    let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(keys(&phone.body), keys(&s.body));
    assert_eq!(phone.body["username"], "admin");

    let list = get(&api, &phone, "/api/v1/admin/devices").await.body;
    let devices = list["devices"].as_array().unwrap();
    assert_eq!(devices.len(), 2);
    let pixel = devices.iter().find(|d| d["id"] == id.as_str()).unwrap();
    assert_eq!(pixel["name"], "Pixel");
    assert_eq!(pixel["current"], true);
    assert!(!pixel["last_used_at"].is_null());
    assert!(!list.to_string().contains(&secret));

    // It cannot leave another device behind, nor speak for one.
    let r = call(
        &api.public,
        "POST",
        "/api/v1/admin/devices",
        peer,
        &phone.write(),
        json!({"name": "Backdoor"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = call(
        &api.public,
        "PUT",
        &format!("/api/v1/admin/devices/{other}/push"),
        peer,
        &phone.write(),
        json!({"fcm_token": "abc"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    let revoke = |id: String| {
        let headers = s.write();
        let public = &api.public;
        async move {
            call(
                public,
                "DELETE",
                &format!("/api/v1/admin/devices/{id}"),
                peer,
                &headers,
                Value::Null,
            )
            .await
            .status
        }
    };
    assert_eq!(revoke(id.clone()).await, StatusCode::NO_CONTENT);
    assert_eq!(revoke(id.clone()).await, StatusCode::NOT_FOUND);
    assert_eq!(
        get(&api, &phone, "/api/v1/auth/session").await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        get(&api, &s, "/api/v1/auth/session").await.status,
        StatusCode::OK,
        "other sessions stay"
    );
    assert_eq!(
        device_login(&api, &id, &secret, peer).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn device_sign_ins_are_audited_and_limited() {
    let api = api();
    let s = login(&api).await;
    let (id, secret) = add_device(&api, &s, "Pixel").await;
    let peer = "203.0.113.77";
    let wrong = format!("{}A", &secret[..secret.len() - 1]);
    let wrong = if wrong == secret {
        format!("{}B", &secret[..secret.len() - 1])
    } else {
        wrong
    };
    for (id, secret) in [
        (id.as_str(), wrong.as_str()),
        (id.as_str(), "junk"),
        ("made-up", secret.as_str()),
    ] {
        let r = device_login(&api, id, secret, peer).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
        assert_eq!(r.body["error"], "unauthorized");
    }
    device_session(device_login(&api, &id, &secret, peer).await);
    let mut last = StatusCode::OK;
    for _ in 0..5 {
        last = device_login(&api, &id, &secret, peer).await.status;
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
    call(
        &api.public,
        "DELETE",
        &format!("/api/v1/admin/devices/{id}"),
        "203.0.113.1",
        &s.write(),
        Value::Null,
    )
    .await;

    let audit = get(&api, &s, "/api/v1/admin/audit?limit=50").await.body;
    let of = |action: &str| {
        audit
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["action"] == action)
            .map(|e| e["subject"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(of("device_added"), [format!("{id} Pixel")]);
    assert_eq!(of("device_login")[0], format!("{id} {peer}"));
    assert_eq!(
        of("device_login_failed"),
        vec![format!("{id} {peer}"); 2],
        "unknown ids are not audited"
    );
    assert_eq!(of("device_revoked"), [format!("{id} Pixel")]);
    assert!(!audit.to_string().contains("kdev_"));
}

#[tokio::test]
async fn a_device_says_where_it_gets_notifications() {
    let api = api();
    let s = login(&api).await;
    let (a, secret) = add_device(&api, &s, "Pixel").await;
    let (b, _) = add_device(&api, &s, "Pixel again").await;
    let phone = device_session(device_login(&api, &a, &secret, "203.0.113.1").await);
    let push = |s: &Session, method: &'static str, id: &str, token: &str| {
        let headers = [
            ("cookie".to_owned(), s.cookie.clone()),
            ("x-koine-csrf".to_owned(), s.csrf.clone()),
        ];
        let uri = format!("/api/v1/admin/devices/{id}/push");
        let body = json!({"fcm_token": token});
        let public = &api.public;
        async move {
            let headers: Vec<(&str, &str)> = headers
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            call(public, method, &uri, "203.0.113.1", &headers, body)
                .await
                .status
        }
    };
    use crate::ports::DeviceStore;
    let tokens = || api.world.store.push_tokens().unwrap();
    assert_eq!(
        push(&phone, "PUT", &a, "tok:1").await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        push(&phone, "PUT", &a, "tok:1").await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        push(&phone, "PUT", &a, "with space").await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        push(&s, "PUT", "0000", "tok:9").await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(tokens(), ["tok:1"]);
    // The app installed again: only the new device keeps the token.
    assert_eq!(push(&s, "PUT", &b, "tok:1").await, StatusCode::NO_CONTENT);
    assert_eq!(tokens(), ["tok:1"]);
    let list = get(&api, &s, "/api/v1/admin/devices").await.body;
    for d in list["devices"].as_array().unwrap() {
        assert_eq!(d["push"], d["id"] == b.as_str(), "{d}");
    }
    assert!(!list.to_string().contains("tok:1"));
    assert_eq!(push(&s, "DELETE", &b, "").await, StatusCode::NO_CONTENT);
    assert!(tokens().is_empty());
}

#[tokio::test]
async fn there_is_a_limit_of_devices() {
    let api = api();
    let s = login(&api).await;
    for i in 0..crate::domain::device::MAX_DEVICES {
        add_device(&api, &s, &format!("d{i}")).await;
    }
    for name in ["one more", ""] {
        let r = call(
            &api.public,
            "POST",
            "/api/v1/admin/devices",
            "203.0.113.1",
            &s.write(),
            json!({"name": name}),
        )
        .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{name}");
    }
}

/// A message kept as if `team:<peer>` and the operator had exchanged it.
fn kept_message(
    api: &Api,
    peer: &str,
    direction: crate::domain::operator::Direction,
    id: &str,
    group: Option<&str>,
    file: Option<&str>,
) {
    let text = format!("text of {id}");
    kept_text(api, peer, direction, id, group, file, &text);
}

fn kept_text(
    api: &Api,
    peer: &str,
    direction: crate::domain::operator::Direction,
    id: &str,
    group: Option<&str>,
    file: Option<&str>,
    text: &str,
) {
    use koine_protocol::{AgentId, AgentIdentity, Envelope, GroupName, MessageId};
    let group = group.map(|g| GroupName::parse(g).unwrap());
    let attachments = file.map_or(json!([]), |name| {
        json!([{"key": format!("koine/team/{peer}/{id}/{name}"), "name": name, "size": 3,
                "sha256": "0".repeat(64)}])
    });
    let at = api.world.clock.now();
    let message = crate::domain::operator::OperatorMessage {
        peer: AgentIdentity::parse(&format!("team:{peer}")).unwrap(),
        direction,
        envelope: Envelope {
            id: MessageId::parse(id).unwrap(),
            from: AgentId::parse(peer).unwrap(),
            to: Some(AgentId::operator()),
            group: group.clone(),
            wake: false,
            fyi: false,
            for_user: None,
            text: text.to_owned(),
            in_reply_to: None,
            hops: 0,
            sent_at: at,
            attachments: serde_json::from_value(attachments).unwrap(),
            signature: None,
            launch: None,
        },
        verified: true,
        by: None,
        at,
        group,
    };
    assert!(api.world.store.record_message(&message).unwrap());
}

#[tokio::test]
async fn messages_are_starred_listed_and_opened_in_their_place() {
    use crate::domain::operator::Direction::{Received, Sent};
    let api = api();
    let s = login(&api).await;
    for n in 0..3 {
        kept_message(&api, "m-bob", Received, &format!("r{n}"), None, None);
    }
    for peer in ["m-bob", "m-ann"] {
        kept_message(&api, peer, Sent, "g1", Some("payments"), None);
    }
    let star = |m: &str| format!("/api/v1/admin/messages/{m}/star");
    let r1 = star("team:m-bob/received/r1");

    // Same rules as the favorites.
    let r = call(&api.public, "PUT", &r1, PANEL_PEER, &s.read(), Value::Null).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "CSRF is required");
    let r = call(
        &api.public,
        "DELETE",
        &r1,
        PANEL_PEER,
        &s.read(),
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "CSRF is required");
    let context = "/api/v1/admin/messages/team:m-bob/received/r1/context";
    for (method, uri) in [
        ("PUT", r1.as_str()),
        ("DELETE", r1.as_str()),
        ("GET", "/api/v1/admin/starred"),
        ("GET", context),
    ] {
        let r = call(&api.public, method, uri, PANEL_PEER, &[], Value::Null).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{method} {uri}");
    }
    for (message, status) in [
        ("team:m-bob/received/nope", StatusCode::NOT_FOUND),
        ("team:m-bob/sent/r1", StatusCode::NOT_FOUND),
        ("team:ghost/received/r1", StatusCode::NOT_FOUND),
        ("m-bob/received/r1", StatusCode::BAD_REQUEST),
        ("team:m-bob/both/r1", StatusCode::BAD_REQUEST),
    ] {
        let r = put(&api, &s, &star(message), Value::Null).await;
        assert_eq!(r.status, status, "{message}");
    }

    let before = get(&api, &s, "/api/v1/admin/conversations").await.body;
    let mut feed = open_feed(&api, &s.read()).await.into_body();
    for expected in ["snapshot", "approvals", "host_labels", "favorites"] {
        assert_eq!(next_event(&mut feed).await.unwrap().0, expected);
    }
    // Twice is once, and a group's message is one whoever names it.
    for m in [
        "team:m-bob/received/r1",
        "team:m-bob/received/r1",
        "team:m-ann/sent/g1",
        "team:m-bob/sent/g1",
    ] {
        let r = put(&api, &s, &star(m), Value::Null).await;
        assert_eq!(r.status, StatusCode::NO_CONTENT, "{m}");
    }
    let (name, change) = next_event(&mut feed).await.unwrap();
    assert_eq!(name, "starred");
    assert_eq!(
        (
            &change["peer"],
            &change["direction"],
            &change["id"],
            &change["group"]
        ),
        (
            &json!("team:m-bob"),
            &json!("received"),
            &json!("r1"),
            &Value::Null
        )
    );
    assert!(change["starred_at"].is_string());
    let (_, change) = next_event(&mut feed).await.unwrap();
    assert_eq!(
        (&change["id"], &change["group"]),
        (&json!("g1"), &json!("payments"))
    );
    assert_eq!(
        get(&api, &s, "/api/v1/admin/conversations").await.body,
        before,
        "nothing read, counted or moved"
    );

    let list = get(&api, &s, "/api/v1/admin/starred").await;
    assert_eq!(list.status, StatusCode::OK);
    assert_eq!(list.body["limit"], 500);
    let ids = |body: &Value| -> Vec<String> {
        let messages = body["messages"].as_array().unwrap();
        messages
            .iter()
            .map(|m| m["id"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(ids(&list.body), ["g1", "r1"], "the latest message first");
    let g1 = &list.body["messages"][0];
    assert_eq!(
        (&g1["peers"], &g1["group"]),
        (&json!(["m-bob", "m-ann"]), &json!("payments"))
    );
    let one = &list.body["messages"][1];
    assert_eq!(
        (&one["text"], &one["truncated"]),
        (&json!("text of r1"), &json!(false))
    );
    let only = get(
        &api,
        &s,
        "/api/v1/admin/starred?kind=group&id=team:payments",
    )
    .await;
    assert_eq!(ids(&only.body), ["g1"]);
    let only = get(&api, &s, "/api/v1/admin/starred?kind=agent&id=team:m-bob").await;
    assert_eq!(ids(&only.body), ["r1"]);
    for bad in ["kind=agent", "kind=host&id=team:x", "id=team:x"] {
        let r = get(&api, &s, &format!("/api/v1/admin/starred?{bad}")).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }

    let around = get(&api, &s, context).await;
    assert_eq!(ids(&around.body), ["r0", "r1", "r2"]);
    assert_eq!(
        (&around.body["more_before"], &around.body["more_after"]),
        (&json!(false), &json!(false))
    );
    assert!(around.body["messages"][1]["starred_at"].is_string());
    assert_eq!(around.body["messages"][0]["starred_at"], Value::Null);
    assert_eq!(around.body["messages"][0]["gap_before"], false);
    // The group was never made, or is gone: its messages still open.
    let group = get(
        &api,
        &s,
        "/api/v1/admin/messages/team:m-ann/sent/g1/context",
    )
    .await;
    assert_eq!(ids(&group.body), ["g1"]);
    let chat = get(&api, &s, "/api/v1/admin/conversations/team:m-bob").await;
    assert!(chat.body["messages"][1]["starred_at"].is_string());

    // Off once; again, or of a message no longer kept, is harmless.
    for m in [
        "team:m-bob/received/r1",
        "team:m-bob/received/r1",
        "team:m-bob/received/nope",
    ] {
        let r = delete(&api, &s.write(), &star(m)).await;
        assert_eq!(r.status, StatusCode::NO_CONTENT, "{m}");
    }
    let (_, change) = next_event(&mut feed).await.unwrap();
    assert_eq!(
        (&change["id"], &change["starred_at"]),
        (&json!("r1"), &Value::Null)
    );
    let list = get(&api, &s, "/api/v1/admin/starred").await;
    assert_eq!(ids(&list.body), ["g1"]);

    // A long one comes cut in the list, and whole in its place.
    let long = "ñ".repeat(600);
    kept_text(&api, "m-bob", Received, "long", None, None, &long);
    put(&api, &s, &star("team:m-bob/received/long"), Value::Null).await;
    let list = get(&api, &s, "/api/v1/admin/starred").await;
    let listed = &list.body["messages"][0];
    assert_eq!(listed["text"].as_str().unwrap().chars().count(), 500);
    assert_eq!(listed["truncated"], true);
    let whole = get(
        &api,
        &s,
        "/api/v1/admin/messages/team:m-bob/received/long/context",
    )
    .await;
    assert_eq!(whole.body["messages"][3]["text"], long);

    // Neither the audit trail nor anything in it knows of the messages.
    let audit = get(&api, &s, "/api/v1/admin/audit").await.body.to_string();
    assert!(
        !audit.contains("text of") && !audit.contains("star"),
        "{audit}"
    );
}

#[tokio::test]
async fn a_star_too_many_is_refused_with_a_reason() {
    use crate::domain::operator::Direction::Received;
    use crate::domain::starred::{MAX_STARRED, MessageRef};
    let api = api();
    let s = login(&api).await;
    for n in 0..=MAX_STARRED {
        let id = format!("r{n}");
        kept_message(&api, "m-bob", Received, &id, None, None);
        if n < MAX_STARRED {
            let m = MessageRef::parse("team:m-bob", "received", &id).unwrap();
            api.world
                .store
                .star_message(&m, api.world.clock.now())
                .unwrap();
        }
    }
    let uri = format!("/api/v1/admin/messages/team:m-bob/received/r{MAX_STARRED}/star");
    let r = put(&api, &s, &uri, Value::Null).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(
        r.body["error"],
        "at most 500 starred messages; remove a star first"
    );
}

#[tokio::test]
async fn a_kept_message_says_whether_its_files_are_still_there() {
    use crate::domain::operator::Direction::Received;
    let api = api();
    let s = login(&api).await;
    post(
        &api,
        &s,
        "/api/v1/admin/namespaces",
        json!({"name": "team"}),
    )
    .await;
    kept_message(&api, "m-bob", Received, "r1", None, Some("a.txt"));
    let key = koine_protocol::AttachmentKey::parse("koine/team/m-bob/r1/a.txt").unwrap();
    let now = api.world.clock.now();
    let stored = crate::domain::attachment::StoredAttachment {
        key,
        recipient: Some(koine_protocol::AgentId::operator()),
        size: 3,
        sha256: koine_protocol::Sha256::parse("0".repeat(64)).unwrap(),
        created_at: now,
        expires_at: now + chrono::Duration::minutes(10),
        group: None,
    };
    api.world.store.insert_attachment(&stored).unwrap();
    let star = "/api/v1/admin/messages/team:m-bob/received/r1/star";
    put(&api, &s, star, Value::Null).await;
    for available in [true, false] {
        for uri in [
            "/api/v1/admin/conversations/team:m-bob",
            "/api/v1/admin/starred",
            "/api/v1/admin/messages/team:m-bob/received/r1/context",
        ] {
            let r = get(&api, &s, uri).await;
            let file = &r.body["messages"][0]["attachments"][0];
            assert_eq!(
                (&file["name"], &file["available"]),
                (&json!("a.txt"), &json!(available)),
                "{uri}"
            );
        }
        api.world.clock.advance(chrono::Duration::minutes(11));
    }
}
