//! End-to-end tests against `deploy/docker-compose.dev.yml` (koined +
//! Mosquitto with mosquitto-go-auth). They are ignored by default:
//!
//! ```sh
//! make test-e2e
//! ```

#[cfg(unix)]
#[path = "common/bridge_failures.rs"]
mod bridge_failures;
#[cfg(unix)]
#[path = "common/claude_approvals.rs"]
mod claude_approvals;
#[path = "common/codex_approvals.rs"]
mod codex_approvals;
mod common;
#[path = "common/confirmation_log.rs"]
mod confirmation_log;
#[path = "common/quota_reserve.rs"]
mod quota_reserve;
#[path = "common/telemetry_events.rs"]
mod telemetry_events;

use std::sync::Arc;
use std::time::Duration;

use koine::adapters::mqtt::{BrokerUrl, BusOptions, Connection, MqttBus, read_cards};
use koine::adapters::secrets::Secret;
use koine::adapters::targets::generic::GenericTarget;
use koine::adapters::tls::{client_config, http_client, install_crypto_provider};
use koine::app::inbox::Inbox;
use koine::app::intake::{Intake, VerifyMode};
use koine::ports::{BusPort, Inbound, Verification};
use koine_protocol::{
    AgentCard, AgentId, AgentIdentity, AgentKind, Envelope, MessageId, Namespace, ProbeClientId,
    SigningKey, Topics,
};
use rumqttc::{
    AsyncClient, ConnectionError, Event, MqttOptions, Packet, QoS, SubscribeReasonCode,
    TlsConfiguration, Transport,
};
use serde_json::{Value, json};
use tokio::sync::mpsc;

// Everything goes through Traefik, as in production.
// API, BROKER, BROKER_PORT, PROJECT and KOINED_CONTAINER, from where the
// stack is (build.rs).
include!(concat!(env!("OUT_DIR"), "/stack.rs"));

/// koined's Prometheus metrics, read from inside its container.
fn metrics() -> String {
    let out = std::process::Command::new("docker")
        .args([
            "exec",
            KOINED_CONTAINER,
            "wget",
            "-qO-",
            "http://127.0.0.1:8081/metrics",
        ])
        .output()
        .expect("docker available");
    assert!(
        out.status.success(),
        "metrics: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// Value of one counter.
fn metric(name: &str) -> u64 {
    metrics()
        .lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(' '))
        .unwrap_or_else(|| panic!("{name} exposed"))
        .trim()
        .parse()
        .unwrap()
}

/// TLS config trusting the development CA from `make dev-certs`.
fn tls() -> Arc<rustls::ClientConfig> {
    install_crypto_provider();
    let ca =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/.dev-certs/ca.pem");
    client_config(Some(&ca)).unwrap()
}

fn unique(prefix: &str) -> String {
    format!(
        "{prefix}-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    )
}

struct Admin {
    http: reqwest::Client,
    cookie: String,
    csrf: String,
}

impl Admin {
    async fn login() -> Self {
        install_crypto_provider();
        let http = http_client(&tls(), Duration::from_secs(10)).unwrap();
        let (cookie, csrf) = common::admin_session(&http, API).await;
        Self { http, cookie, csrf }
    }

    async fn post(&self, path: &str, body: Value) -> Value {
        let r = self
            .http
            .post(format!("{API}{path}"))
            .header("cookie", &self.cookie)
            .header("x-koine-csrf", &self.csrf)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "{path}: {}", r.status());
        r.json().await.unwrap_or(Value::Null)
    }

    async fn namespace(&self) -> Namespace {
        let name = unique("e2e");
        self.post("/api/v1/admin/namespaces", json!({"name": name}))
            .await;
        Namespace::parse(name).unwrap()
    }

    /// Connects a machine named `id` to `ns` and has it create its agent
    /// [`agent_id`]`(id)`; returns the agent's token and signing key.
    async fn enroll(&self, ns: &Namespace, id: &str) -> (String, SigningKey) {
        let invite = self
            .post(
                "/api/v1/admin/invites",
                json!({"namespace": ns, "name": id}),
            )
            .await;
        let r = self
            .http
            .post(format!("{API}/api/v1/enroll"))
            .json(&json!({"invite_token": invite["token"], "machine": true}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 201);
        let machine: Value = r.json().await.unwrap();
        let key = SigningKey::from_bytes(
            uuid::Uuid::new_v4().as_bytes().repeat(2)[..32]
                .try_into()
                .unwrap(),
        );
        let r = self
            .http
            .post(format!("{API}/api/v1/machine/agents"))
            .bearer_auth(machine["token"].as_str().unwrap())
            .json(&json!({"agent_id": agent_id(id), "public_key": key.public_key().to_string()}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 201);
        let body: Value = r.json().await.unwrap();
        assert_eq!(body["username"], format!("{ns}:{}", agent_id(id)));
        (body["token"].as_str().unwrap().to_owned(), key)
    }

    async fn rotate(&self, identity: &str) -> String {
        let r = self
            .post(
                &format!("/api/v1/admin/agents/{identity}/rotate-token"),
                Value::Null,
            )
            .await;
        r["token"].as_str().unwrap().to_owned()
    }
}

/// Current value of `koined_mqtt_acl_denied_total`.
async fn acl_denied(_admin: &Admin) -> u64 {
    metric("koined_mqtt_acl_denied_total")
}

fn connection(identity: &AgentIdentity, token: &str) -> Connection {
    Connection {
        url: BrokerUrl::parse(BROKER, false).unwrap(),
        credentials: Some((identity.to_string(), Secret::new(token.to_owned()))),
        tls: tls(),
    }
}

struct Agent {
    identity: AgentIdentity,
    token: String,
    key: SigningKey,
    bus: Arc<MqttBus>,
    rx: mpsc::Receiver<koine::ports::Received>,
}

/// Id of the agent the machine `name` creates in the tests.
fn agent_id(name: &str) -> String {
    format!("{name}-e2e")
}

async fn agent(admin: &Admin, ns: &Namespace, id: &str) -> Agent {
    let (token, key) = admin.enroll(ns, id).await;
    let identity = AgentIdentity::new(ns.clone(), AgentId::parse(agent_id(id)).unwrap());
    connect_agent(identity, token, key)
}

fn connect_agent(identity: AgentIdentity, token: String, key: SigningKey) -> Agent {
    connect_agent_with_wake(identity, token, key, false, false)
}

fn connect_agent_with_wake(
    identity: AgentIdentity,
    token: String,
    key: SigningKey,
    wake: bool,
    group_modes: bool,
) -> Agent {
    let (os, arch) = koine_protocol::card::local_platform();
    let card = AgentCard {
        id: identity.agent_id().clone(),
        alias: None,
        namespace: identity.namespace().clone(),
        kind: AgentKind::Generic,
        host: "e2e".into(),
        cwd: "/".into(),
        description: String::new(),
        online: true,
        since: chrono::Utc::now(),
        version: String::new(),
        public_key: Some(key.public_key()),
        wake,
        group_modes,
        norms: false,
        for_user: false,
        prompts: false,
        approvals: Vec::new(),
        launcher: None,
        quota: None,
        os,
        arch,
        last_failure: None,
        quota_pause: None,
        watches: Vec::new(),
    };
    let fast = BusOptions {
        reconnect_base: Duration::from_millis(200),
        reconnect_max: Duration::from_secs(1),
        ..BusOptions::default()
    };
    let (bus, rx) = MqttBus::connect(&connection(&identity, &token), card, fast).unwrap();
    Agent {
        identity,
        token,
        key,
        bus,
        rx,
    }
}

async fn wait_for_card(bus: &MqttBus, id: &AgentId) {
    for _ in 0..250 {
        if bus.agents().await.iter().any(|c| &c.id == id) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("card of {id} never arrived");
}

/// Waits until koined names `name` the current coordinator of `group`,
/// which takes its card online in koined's view. An agent's own bus lists
/// its card at once, so waiting there says nothing about koined.
async fn wait_for_coordinator(admin: &Admin, group: &str, name: &str) {
    let id = json!(agent_id(name));
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let overview = admin.get("/api/v1/admin/tasks").await;
            let current = overview["coordinators"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|c| c["group"] == group)
                .map(|c| c["current"].clone());
            if current.as_ref() == Some(&id) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("koined never named {name} the coordinator of {group}"));
}

fn message(from: &Agent, to: Option<&Agent>, text: &str) -> Envelope {
    let mut env = Envelope {
        id: MessageId::parse(uuid::Uuid::new_v4().to_string()).unwrap(),
        from: from.identity.agent_id().clone(),
        to: to.map(|t| t.identity.agent_id().clone()),
        group: None,
        wake: false,
        fyi: false,
        for_user: None,
        text: text.into(),
        in_reply_to: None,
        hops: 0,
        sent_at: chrono::Utc::now(),
        attachments: Vec::new(),
        signature: None,
        launch: None,
    };
    from.key.sign(&mut env);
    env
}

async fn receives(
    rx: &mut mpsc::Receiver<koine::ports::Received>,
    within: Duration,
) -> Option<Envelope> {
    let (env, ack) = tokio::time::timeout(within, rx.recv())
        .await
        .ok()
        .flatten()?;
    ack.settle();
    Some(env)
}

/// Raw MQTT connection; returns the client and a channel reporting the
/// first connection error (disconnection or refusal).
async fn raw(
    username: &str,
    password: &str,
    client_id: &str,
) -> (AsyncClient, mpsc::Receiver<Result<Packet, String>>) {
    raw_with(username, password, client_id, 10 * 1024).await
}

/// Like [`raw`], with a custom maximum packet size.
async fn raw_with(
    username: &str,
    password: &str,
    client_id: &str,
    max_packet: usize,
) -> (AsyncClient, mpsc::Receiver<Result<Packet, String>>) {
    let mut opts = MqttOptions::new(client_id, BROKER, BROKER_PORT);
    opts.set_transport(Transport::wss_with_config(TlsConfiguration::Rustls(tls())));
    opts.set_credentials(username, password);
    opts.set_clean_session(true);
    opts.set_max_packet_size(max_packet, max_packet);
    let (client, mut eventloop) = AsyncClient::new(opts, 16);
    let (tx, rx) = mpsc::channel(64);
    tokio::spawn(async move {
        loop {
            match eventloop.poll().await {
                Ok(Event::Incoming(p)) => {
                    if tx.send(Ok(p)).await.is_err() {
                        return;
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    let _ = tx.send(Err(e.to_string())).await;
                    if matches!(e, ConnectionError::ConnectionRefused(_)) || tx.is_closed() {
                        return;
                    }
                    return;
                }
            }
        }
    });
    (client, rx)
}

/// Waits for CONNACK success, or returns the error.
async fn connack(rx: &mut mpsc::Receiver<Result<Packet, String>>) -> Result<(), String> {
    loop {
        match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
            Ok(Some(Ok(Packet::ConnAck(_)))) => return Ok(()),
            Ok(Some(Ok(_))) => {}
            Ok(Some(Err(e))) => return Err(e),
            Ok(None) | Err(_) => return Err("no answer".into()),
        }
    }
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn enrolled_bridges_exchange_signed_messages_and_namespaces_are_isolated() {
    let admin = Admin::login().await;
    let (ns, other_ns) = (admin.namespace().await, admin.namespace().await);
    let alice = agent(&admin, &ns, "alice").await;
    let mut bob = agent(&admin, &ns, "bob").await;
    wait_for_card(&alice.bus, bob.identity.agent_id()).await;
    wait_for_card(&bob.bus, alice.identity.agent_id()).await;

    alice
        .bus
        .publish(&message(&alice, Some(&bob), "hello"))
        .await
        .unwrap();
    let got = receives(&mut bob.rx, Duration::from_secs(5))
        .await
        .expect("bob receives");
    let intake = Intake::new(
        bob.identity.agent_id().clone(),
        Vec::new(),
        VerifyMode::Strict,
    );
    let accepted = intake
        .accept(got, &bob.bus.agents().await)
        .expect("valid signature");
    assert_eq!(accepted.verified, Verification::Verified);
    assert_eq!(accepted.envelope.text, "hello");

    // An agent of another namespace sees no cards and reaches no inbox.
    let carol = agent(&admin, &other_ns, "carol").await;
    wait_for_card(&carol.bus, carol.identity.agent_id()).await;
    assert!(
        carol
            .bus
            .agents()
            .await
            .iter()
            .all(|c| c.namespace == other_ns)
    );
    let denied_before = acl_denied(&admin).await;
    let (client, mut events) = raw(
        &carol.identity.to_string(),
        &carol.token,
        &ProbeClientId::new(carol.identity.clone(), 1).to_string(),
    )
    .await;
    connack(&mut events).await.unwrap();
    client
        .subscribe(Topics::new(ns.clone()).all_cards(), QoS::AtLeastOnce)
        .await
        .unwrap();
    loop {
        match tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            Ok(Packet::SubAck(ack)) => {
                assert_eq!(ack.return_codes, vec![SubscribeReasonCode::Failure]);
                break;
            }
            Ok(Packet::Publish(p)) => panic!("received foreign card on {}", p.topic),
            Ok(_) => {}
            Err(e) => panic!("{e}"),
        }
    }
    let mut forged = message(&carol, None, "from outside");
    forged.to = Some(bob.identity.agent_id().clone());
    let inbox = Topics::new(ns.clone()).inbox(bob.identity.agent_id());
    let (main, mut main_events) = raw(
        &carol.identity.to_string(),
        &carol.token,
        &carol.identity.to_string(),
    )
    .await;
    connack(&mut main_events).await.unwrap();
    main.publish(
        inbox,
        QoS::AtLeastOnce,
        false,
        serde_json::to_vec(&forged).unwrap(),
    )
    .await
    .unwrap();
    assert!(
        receives(&mut bob.rx, Duration::from_secs(2))
            .await
            .is_none(),
        "cross-namespace message delivered"
    );
    // Both attempts were refused by koined, not lost on the way.
    assert!(
        acl_denied(&admin).await >= denied_before + 2,
        "koined did not refuse them"
    );
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn session_hijack_is_refused_at_connect() {
    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let alice = agent(&admin, &ns, "alice").await;
    let mut bob = agent(&admin, &ns, "bob").await;
    wait_for_card(&alice.bus, bob.identity.agent_id()).await;
    for stolen in [
        bob.identity.to_string(),
        ProbeClientId::new(bob.identity.clone(), 0xdead_beef).to_string(),
    ] {
        let (_c, mut ev) = raw(&alice.identity.to_string(), &alice.token, &stolen).await;
        assert!(
            connack(&mut ev).await.is_err(),
            "alice connected as {stolen}"
        );
    }
    // Bob's session was not disturbed.
    alice
        .bus
        .publish(&message(&alice, Some(&bob), "still there?"))
        .await
        .unwrap();
    assert!(
        receives(&mut bob.rx, Duration::from_secs(5))
            .await
            .is_some()
    );
    assert!(bob.bus.error().await.is_none());
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn same_agent_id_in_two_namespaces_coexist() {
    let admin = Admin::login().await;
    let (a, b) = (admin.namespace().await, admin.namespace().await);
    let mut dev_a = agent(&admin, &a, "dev").await;
    let mut dev_b = agent(&admin, &b, "dev").await;
    let peer_a = agent(&admin, &a, "peer").await;
    let peer_b = agent(&admin, &b, "peer").await;
    wait_for_card(&peer_a.bus, dev_a.identity.agent_id()).await;
    wait_for_card(&peer_b.bus, dev_b.identity.agent_id()).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    peer_a
        .bus
        .publish(&message(&peer_a, Some(&dev_a), "for a"))
        .await
        .unwrap();
    peer_b
        .bus
        .publish(&message(&peer_b, Some(&dev_b), "for b"))
        .await
        .unwrap();
    assert_eq!(
        receives(&mut dev_a.rx, Duration::from_secs(5))
            .await
            .unwrap()
            .text,
        "for a"
    );
    assert_eq!(
        receives(&mut dev_b.rx, Duration::from_secs(5))
            .await
            .unwrap()
            .text,
        "for b"
    );
    assert!(
        receives(&mut dev_a.rx, Duration::from_millis(500))
            .await
            .is_none(),
        "no cross delivery"
    );
    assert!(dev_a.bus.error().await.is_none() && dev_b.bus.error().await.is_none());
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn revocation_kicks_main_and_probe_sessions_at_once() {
    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let alice = agent(&admin, &ns, "alice").await;
    let mut bob = agent(&admin, &ns, "bob").await;
    wait_for_card(&alice.bus, bob.identity.agent_id()).await;
    wait_for_card(&bob.bus, alice.identity.agent_id()).await;

    let probe_id = ProbeClientId::new(bob.identity.clone(), 0x0bad_cafe).to_string();
    let (probe, mut probe_events) = raw(&bob.identity.to_string(), &bob.token, &probe_id).await;
    connack(&mut probe_events).await.unwrap();
    probe
        .subscribe(Topics::new(ns.clone()).all_cards(), QoS::AtLeastOnce)
        .await
        .unwrap();

    let new_token = admin.rotate(&bob.identity.to_string()).await;

    // The probe connection is dropped by the broker.
    let dropped = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(Err(e)) = probe_events.recv().await {
                return e;
            }
        }
    })
    .await
    .expect("probe session kicked");
    assert!(!dropped.is_empty());

    // The main session no longer receives anything.
    alice
        .bus
        .publish(&message(&alice, Some(&bob), "after revocation"))
        .await
        .unwrap();
    assert!(
        receives(&mut bob.rx, Duration::from_secs(2))
            .await
            .is_none(),
        "revoked session still receives"
    );

    // The old token cannot reconnect, the new one can.
    let topics = Topics::new(ns.clone());
    assert!(
        read_cards(
            &connection(&bob.identity, &bob.token),
            &topics,
            &bob.identity
        )
        .await
        .is_err()
    );
    let (_c, mut ev) = raw(
        &bob.identity.to_string(),
        &bob.token,
        &bob.identity.to_string(),
    )
    .await;
    assert!(connack(&mut ev).await.is_err());
    assert!(
        read_cards(
            &connection(&bob.identity, &new_token),
            &topics,
            &bob.identity
        )
        .await
        .is_ok()
    );
}

// ---------------------------------------------------------------- 4b

use koine::adapters::blob_http::HttpBlobStore;
use koine::ports::BlobStore;

fn blobs(token: &str, cache: &std::path::Path) -> HttpBlobStore {
    let http = http_client(&tls(), Duration::from_secs(60)).unwrap();
    HttpBlobStore::new(
        http,
        API,
        Secret::new(token.to_owned()),
        cache.to_path_buf(),
    )
    .unwrap()
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn attachments_reach_only_their_recipient_and_stop_on_revocation() {
    let admin = Admin::login().await;
    let (ns, other_ns) = (admin.namespace().await, admin.namespace().await);
    let alice = agent(&admin, &ns, "alice").await;
    let mut bob = agent(&admin, &ns, "bob").await;
    let carol = agent(&admin, &ns, "carol").await;
    let dave = agent(&admin, &other_ns, "dave").await;
    wait_for_card(&alice.bus, bob.identity.agent_id()).await;

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("report.bin");
    let data: Vec<u8> = (0..1_500_000u32).map(|i| (i % 253) as u8).collect();
    std::fs::write(&file, &data).unwrap();

    let message_id = MessageId::parse(uuid::Uuid::new_v4().to_string()).unwrap();
    let uploaded = blobs(&alice.token, dir.path())
        .upload(&message_id, Some(bob.identity.agent_id()), None, &[file])
        .await
        .unwrap();
    let mut env = message(&alice, Some(&bob), "see attached");
    env.id = message_id;
    env.attachments = uploaded.clone();
    alice.key.sign(&mut env);
    alice.bus.publish(&env).await.unwrap();
    let got = receives(&mut bob.rx, Duration::from_secs(5))
        .await
        .expect("bob receives");
    let att = &got.attachments[0];
    assert_eq!(att.size, data.len() as u64);

    let out = dir.path().join("bob");
    std::fs::create_dir(&out).unwrap();
    let (path, size) = blobs(&bob.token, dir.path())
        .fetch(att, Some(&out))
        .await
        .unwrap();
    assert_eq!(size, data.len() as u64);
    assert_eq!(std::fs::read(path).unwrap(), data);

    for (who, token) in [
        ("carol (same namespace)", &carol.token),
        ("dave (other namespace)", &dave.token),
    ] {
        let err = blobs(token, dir.path())
            .fetch(att, Some(&out))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("403"), "{who}: {err:#}");
    }

    // Revoking a token cuts its attachment access at once.
    admin.rotate(&bob.identity.to_string()).await;
    let err = blobs(&bob.token, dir.path())
        .fetch(att, Some(&out))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("401"), "{err:#}");
    let again = dir.path().join("again.bin");
    std::fs::write(&again, b"x").unwrap();
    admin.rotate(&alice.identity.to_string()).await;
    let msg = MessageId::parse(uuid::Uuid::new_v4().to_string()).unwrap();
    let err = blobs(&alice.token, dir.path())
        .upload(&msg, None, None, &[again])
        .await
        .unwrap_err();
    assert!(format!("{err:#}").contains("401"), "{err:#}");
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn janitor_forgets_cards_of_agents_that_left_and_keeps_live_ones() {
    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let alice = agent(&admin, &ns, "alice").await;
    let bob = agent(&admin, &ns, "bob").await;
    wait_for_card(&alice.bus, bob.identity.agent_id()).await;
    let bob_id = bob.identity.agent_id().clone();
    // Bob leaves cleanly: his card stays retained as offline.
    bob.bus.shutdown().await;
    drop(bob);
    let forgotten = tokio::time::timeout(Duration::from_secs(40), async {
        loop {
            let cards = alice.bus.agents().await;
            if cards.iter().all(|c| c.id != bob_id) {
                return cards;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .expect("the janitor forgot bob's card");
    // Alice answers the probes: her card is kept.
    assert!(
        forgotten
            .iter()
            .any(|c| &c.id == alice.identity.agent_id() && c.online)
    );
}

// ---------------------------------------------------------------- 4c

/// `docker inspect` of one container of the dev stack.
fn inspect(service: &str) -> Value {
    let out = std::process::Command::new("docker")
        .args(["inspect", &format!("{PROJECT}-{service}-1")])
        .output()
        .expect("docker available");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice::<Value>(&out.stdout).unwrap()[0].clone()
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn a_message_the_bridge_did_not_deliver_reaches_its_next_bridge() {
    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let alice = agent(&admin, &ns, "alice").await;
    let mut bob = agent(&admin, &ns, "bob").await;
    wait_for_card(&alice.bus, bob.identity.agent_id()).await;
    let msg = message(&alice, Some(&bob), "survives a bridge restart");
    alice.bus.publish(&msg).await.unwrap();
    // The bridge gets it but stops before delivering it: no acknowledgement.
    let (got, unsettled) = tokio::time::timeout(Duration::from_secs(5), bob.rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got.id, msg.id);
    bob.bus.shutdown().await;
    drop(unsettled);
    let Agent {
        identity,
        token,
        key,
        ..
    } = bob;
    // The agent's next bridge gets it again from the broker.
    let mut next = connect_agent(identity.clone(), token.clone(), key.clone());
    let again = receives(&mut next.rx, Duration::from_secs(10))
        .await
        .expect("the broker redelivers what was not acknowledged");
    assert_eq!(again.id, msg.id);
    // Settlement queues a PUBACK. A broker-confirmed publish on the same
    // connection ensures it was sent before a third bridge takes over.
    next.bus
        .publish(&message(&next, Some(&alice), "redelivery settled"))
        .await
        .unwrap();
    // A third bridge must not receive the settled message.
    next.bus.shutdown().await;
    let mut last = connect_agent(identity, token, key);
    assert!(
        receives(&mut last.rx, Duration::from_secs(3))
            .await
            .is_none()
    );
    last.bus.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn panel_chat_wakes_the_agent_and_gets_one_reply() {
    use koine::adapters::wake::CommandTrigger;
    use koine::app::service::BridgeService;
    use koine::app::wake::Wake;
    use std::os::unix::fs::PermissionsExt;

    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let (token, key) = admin.enroll(&ns, "pull").await;
    let identity = AgentIdentity::new(ns, AgentId::parse(agent_id("pull")).unwrap());
    let agent = connect_agent_with_wake(identity.clone(), token, key, true, false);
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("wake-command");
    let events = dir.path().join("wake-command.ids");
    std::fs::write(
        &script,
        "#!/bin/sh\n[ \"$#\" -eq 1 ] || exit 1\nprintf '%s\\n' \"$1\" >> \"$0.ids\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let argv = json!([script, "{message_id}"]).to_string();
    let wake = Wake::open(
        dir.path(),
        identity.clone(),
        Default::default(),
        Arc::new(CommandTrigger::parse(&argv).unwrap()),
    )
    .unwrap();
    let target = Arc::new(GenericTarget);
    let inbox = Inbox::new(target.clone(), Some(wake.clone()), None);
    let (tx, rx) = mpsc::channel(16);
    let intake = Intake::new(identity.agent_id().clone(), vec![], VerifyMode::Strict);
    let intake = tokio::spawn(intake.run(agent.bus.clone(), agent.rx, tx));
    let receiver = tokio::spawn(inbox.clone().run(rx));
    let dispatch = wake.start();
    let service = BridgeService::new(
        agent.bus.clone(),
        inbox,
        target,
        None,
        Some(wake),
        Some(agent.key),
    );

    let conversation = format!("{API}/api/v1/admin/conversations/{identity}");
    let sent: Value = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let response = admin
                .http
                .post(&conversation)
                .header("cookie", &admin.cookie)
                .header("x-koine-csrf", &admin.csrf)
                .header("content-type", "multipart/form-data; boundary=koine-test")
                .body("--koine-test\r\nContent-Disposition: form-data; name=\"text\"\r\n\r\nresponde recibido\r\n--koine-test--\r\n")
                .send()
                .await
                .unwrap();
            if response.status().as_u16() != 409 {
                return response.error_for_status().unwrap().json().await.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("koined received the agent's card");
    let id = sent["id"].as_str().unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        while !std::fs::read_to_string(&events).is_ok_and(|s| s.contains('\n')) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the wake command ran");
    let got = service.get_message(id).await.unwrap();
    assert_eq!(got["message"]["text"], "responde recibido");
    assert_eq!(got["message"]["from_user"], true);
    let first = service.reply(id, "recibido".into(), vec![]).await.unwrap();
    let retry = service
        .reply(id, "otro intento".into(), vec![])
        .await
        .unwrap();
    assert_eq!(first.message_id, retry.message_id);
    assert_eq!(
        service.get_message(id).await.unwrap()["status"],
        "already_handled"
    );
    let messages: Value = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let got: Value = admin
                .http
                .get(&conversation)
                .header("cookie", &admin.cookie)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            if got["messages"].as_array().unwrap().len() >= 2 {
                return got;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the reply appeared in the conversation");
    assert_eq!(messages["messages"].as_array().unwrap().len(), 2);
    let reply = &messages["messages"][1];
    assert_eq!(reply["in_reply_to"], id);
    assert_eq!(reply["text"], "recibido");
    assert_eq!(reply["verified"], true);
    assert_eq!(std::fs::read_to_string(events).unwrap(), format!("{id}\n"));
    dispatch.abort();
    receiver.abort();
    intake.abort();
    agent.bus.shutdown().await;
}

/// One round of a group in Conversation mode: the panel writes to the
/// group, every member answers, and each answer is copied to the other
/// members as informative. Returns, per member, what it received.
async fn conversation_round(members: usize) -> Vec<(usize, usize)> {
    use koine::app::service::BridgeService;

    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let group = format!("{ns}:talk");
    admin
        .post(
            "/api/v1/admin/groups",
            json!({"namespace": ns, "name": "talk", "description": "e2e"}),
        )
        .await;
    let put = |path: String, body: Value| {
        let admin = &admin;
        async move {
            let r = admin
                .http
                .put(format!("{API}{path}"))
                .header("cookie", &admin.cookie)
                .header("x-koine-csrf", &admin.csrf)
                .json(&body)
                .send()
                .await
                .unwrap();
            assert!(r.status().is_success(), "{path}: {}", r.status());
        }
    };
    put(
        format!("/api/v1/admin/groups/{group}/mode"),
        json!({"mentions_only": false, "replies_to_group": true, "panel_sees_agents": true}),
    )
    .await;
    let mut services = Vec::new();
    let mut tasks = Vec::new();
    for i in 0..members {
        let name = format!("m{i}");
        let (token, key) = admin.enroll(&ns, &name).await;
        let id = AgentId::parse(agent_id(&name)).unwrap();
        put(
            format!("/api/v1/admin/groups/{group}/members/{id}"),
            json!({}),
        )
        .await;
        let identity = AgentIdentity::new(ns.clone(), id);
        let agent = connect_agent_with_wake(identity.clone(), token, key, false, true);
        let target = Arc::new(GenericTarget);
        let inbox = Inbox::new(target.clone(), None, None);
        let (tx, rx) = mpsc::channel(64);
        let intake = Intake::new(identity.agent_id().clone(), vec![], VerifyMode::Strict);
        tasks.push(tokio::spawn(intake.run(agent.bus.clone(), agent.rx, tx)));
        tasks.push(tokio::spawn(inbox.clone().run(rx)));
        services.push(BridgeService::new(
            agent.bus.clone(),
            inbox,
            target,
            None,
            None,
            Some(agent.key),
        ));
    }
    // Every member sees the others online and the group in its mode.
    for svc in &services {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let groups = svc.list_groups().await;
                let ready = groups.as_array().is_some_and(|g| {
                    g.iter().any(|g| {
                        g["mode"]["replies_to_group"] == true
                            && g["members"].as_array().is_some_and(|m| {
                                m.len() == members && m.iter().all(|m| m["online"] == true)
                            })
                    })
                });
                if ready {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("members and mode reached every bridge");
    }
    let sent: Value = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let response = admin
                .http
                .post(format!("{API}/api/v1/admin/groups/{group}/messages"))
                .header("cookie", &admin.cookie)
                .header("x-koine-csrf", &admin.csrf)
                .header("content-type", "multipart/form-data; boundary=koine-test")
                .body("--koine-test\r\nContent-Disposition: form-data; name=\"text\"\r\n\r\nqué tal\r\n--koine-test--\r\n")
                .send()
                .await
                .unwrap();
            let status = response.status();
            let body: Value = response.json().await.unwrap_or(Value::Null);
            if status.is_success() && body["sent"].as_array().is_some_and(|s| s.len() == members) {
                return body;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("koined saw every member online");
    let question = sent["message_id"].as_str().unwrap().to_owned();
    for svc in &services {
        tokio::time::timeout(Duration::from_secs(10), async {
            while svc.inbox().status().await.pending == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the question arrived");
        let reply = svc.reply(&question, "bien".into(), vec![]).await.unwrap();
        assert_eq!(reply.copies.len(), members - 1, "one copy per other member");
    }
    let expected = members; // the question and the others' copies
    let mut received = Vec::new();
    for svc in &services {
        let got = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if svc.inbox().status().await.pending >= expected {
                    return svc.inbox().take_pending(None).await;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("every copy arrived");
        let fyi = got.iter().filter(|m| m.envelope.fyi).count();
        received.push((got.len() - fyi, fyi));
    }
    let conversation: Value = admin
        .http
        .get(format!("{API}/api/v1/admin/groups/{group}/conversation"))
        .header("cookie", &admin.cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let replies = conversation["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["direction"] == "received")
        .count();
    assert_eq!(replies, members, "the panel shows every answer once");
    for t in tasks {
        t.abort();
    }
    received
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn an_answer_to_the_panels_group_message_shows_in_the_group() {
    use koine::app::service::BridgeService;

    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let group = format!("{ns}:ask");
    // The default mode: no copies to the panel or to other members.
    admin
        .post(
            "/api/v1/admin/groups",
            json!({"namespace": ns, "name": "ask", "description": "e2e"}),
        )
        .await;
    let (token, key) = admin.enroll(&ns, "m0").await;
    let id = AgentId::parse(agent_id("m0")).unwrap();
    let r = admin
        .http
        .put(format!("{API}/api/v1/admin/groups/{group}/members/{id}"))
        .header("cookie", &admin.cookie)
        .header("x-koine-csrf", &admin.csrf)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    let identity = AgentIdentity::new(ns.clone(), id);
    let agent = connect_agent_with_wake(identity.clone(), token, key, false, true);
    let target = Arc::new(GenericTarget);
    let inbox = Inbox::new(target.clone(), None, None);
    let (tx, rx) = mpsc::channel(16);
    let intake = Intake::new(identity.agent_id().clone(), vec![], VerifyMode::Strict);
    let tasks = [
        tokio::spawn(intake.run(agent.bus.clone(), agent.rx, tx)),
        tokio::spawn(inbox.clone().run(rx)),
    ];
    let svc = BridgeService::new(
        agent.bus.clone(),
        inbox,
        target,
        None,
        None,
        Some(agent.key),
    );
    let sent: Value = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let response = admin
                .http
                .post(format!("{API}/api/v1/admin/groups/{group}/messages"))
                .header("cookie", &admin.cookie)
                .header("x-koine-csrf", &admin.csrf)
                .header("content-type", "multipart/form-data; boundary=koine-test")
                .body("--koine-test\r\nContent-Disposition: form-data; name=\"text\"\r\n\r\n¿listo?\r\n--koine-test--\r\n")
                .send()
                .await
                .unwrap();
            let status = response.status();
            let body: Value = response.json().await.unwrap_or(Value::Null);
            if status.is_success() && body["sent"].as_array().is_some_and(|s| s.len() == 1) {
                return body;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("koined saw the member online");
    let question = sent["message_id"].as_str().unwrap().to_owned();
    tokio::time::timeout(Duration::from_secs(10), async {
        while svc.inbox().status().await.pending == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the question arrived");
    let reply = svc.reply(&question, "listo".into(), vec![]).await.unwrap();
    assert!(reply.copies.is_empty(), "no copies in the default mode");

    let answer = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let conv = admin
                .get(&format!("/api/v1/admin/groups/{group}/conversation"))
                .await;
            if let Some(m) = conv["messages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["direction"] == "received")
            {
                return m.clone();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the answer reached the group's conversation");
    assert_eq!(answer["text"], "listo");
    assert_eq!(answer["in_reply_to"], question.as_str());
    let direct = admin
        .get(&format!("/api/v1/admin/conversations/{identity}"))
        .await;
    assert_eq!(direct["messages"], json!([]), "nothing in the 1:1 chat");
    let activity = admin.get("/api/v1/admin/conversations").await;
    assert!(
        !activity["agents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["peer"] == identity.to_string().as_str()),
        "{activity}"
    );
    let chat = activity["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["namespace"] == ns.as_str() && g["name"] == "ask")
        .cloned()
        .expect("the group's chat moved");
    assert_eq!(chat["unread"], 1);
    for t in tasks {
        t.abort();
    }
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn a_conversation_round_sends_two_messages_per_pair_of_members() {
    let cuts_before = metric("koined_mqtt_pair_cuts_total");
    for members in [3, 5] {
        let received = conversation_round(members).await;
        // Each member gets the question and one copy from every other
        // member: between two members, one copy each way.
        for (direct, fyi) in &received {
            assert_eq!((*direct, *fyi), (1, members - 1), "{members} members");
        }
        let total: usize = received.iter().map(|(d, f)| d + f).sum();
        eprintln!(
            "conversation round, {members} members: {total} messages to members, \
             {} member pairs, 2 messages per pair",
            members * (members - 1) / 2
        );
    }
    assert_eq!(
        metric("koined_mqtt_pair_cuts_total"),
        cuts_before,
        "no pair was cut"
    );
}

/// `KOINED_FLOOD_PAIR_MAX` in the dev stack.
const DEV_PAIR_MAX: usize = 40;

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn the_broker_drops_a_ping_pong_past_the_pair_limit_until_restored() {
    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let ping = agent(&admin, &ns, "ping").await;
    let mut pong = agent(&admin, &ns, "pong").await;
    let mut other = agent(&admin, &ns, "other").await;
    wait_for_card(&ping.bus, pong.identity.agent_id()).await;
    wait_for_card(&ping.bus, other.identity.agent_id()).await;
    let cuts_before = metric("koined_mqtt_pair_cuts_total");

    // A bridge without its own guard: every publish reaches the broker.
    for i in 0..=DEV_PAIR_MAX {
        let env = message(&ping, Some(&pong), &format!("storm {i}"));
        ping.bus.publish(&env).await.unwrap();
    }
    let mut got = 0;
    while receives(&mut pong.rx, Duration::from_secs(3))
        .await
        .is_some()
    {
        got += 1;
    }
    assert_eq!(got, DEV_PAIR_MAX, "the publish past the limit is dropped");
    assert_eq!(metric("koined_mqtt_pair_cuts_total"), cuts_before + 1);

    ping.bus
        .publish(&message(&ping, Some(&other), "still here"))
        .await
        .unwrap();
    assert!(
        receives(&mut other.rx, Duration::from_secs(5))
            .await
            .is_some(),
        "the sender keeps talking to others"
    );

    let flood: Value = admin
        .http
        .get(format!("{API}/api/v1/admin/flood"))
        .header("cookie", &admin.cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cut = flood["cut_pairs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["namespace"] == ns.as_str())
        .expect("the panel lists the cut pair")
        .clone();
    admin
        .post(
            "/api/v1/admin/flood/restore",
            json!({"namespace": ns, "a": cut["a"], "b": cut["b"]}),
        )
        .await;
    ping.bus
        .publish(&message(&ping, Some(&pong), "after restore"))
        .await
        .unwrap();
    let env = receives(&mut pong.rx, Duration::from_secs(5))
        .await
        .expect("restored by the administrator");
    assert_eq!(env.text, "after restore");
    for agent in [ping, pong, other] {
        agent.bus.shutdown().await;
    }
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn unread_pull_inbox_keeps_receiving_and_redelivers_the_latest_fifteen() {
    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let alice = agent(&admin, &ns, "alice").await;
    let mut bob = agent(&admin, &ns, "bob").await;
    wait_for_card(&alice.bus, bob.identity.agent_id()).await;
    wait_for_card(&bob.bus, alice.identity.agent_id()).await;
    let cards = bob.bus.agents().await;
    let intake = Intake::new(bob.identity.agent_id().clone(), vec![], VerifyMode::Strict);
    let inbox = Inbox::new(Arc::new(GenericTarget), None, None);

    let mut sent = Vec::new();
    for i in 0..25 {
        let env = message(&alice, Some(&bob), &format!("unread {i}"));
        alice.bus.publish(&env).await.unwrap();
        sent.push(env.id);
    }
    for id in &sent {
        let (env, ack) = tokio::time::timeout(Duration::from_secs(5), bob.rx.recv())
            .await
            .expect("the broker keeps delivering beyond its inflight limit")
            .unwrap();
        assert_eq!(&env.id, id);
        let msg = intake.accept(env, &cards).unwrap();
        inbox.receive(Inbound { ack, ..msg }).await;
    }
    assert_eq!(inbox.status().await.pending, 25);

    // A broker-confirmed publish flushes the queued acknowledgements before
    // the next bridge takes over. The agent has never read its inbox.
    bob.bus
        .publish(&message(&bob, Some(&alice), "overflow settled"))
        .await
        .unwrap();
    bob.bus.shutdown().await;
    let mut next = connect_agent(bob.identity, bob.token, bob.key);
    let mut redelivered = Vec::new();
    for _ in 0..15 {
        let env = receives(&mut next.rx, Duration::from_secs(5))
            .await
            .expect("the broker retains the most recent unread messages");
        redelivered.push(env.id);
    }
    assert_eq!(redelivered, sent[10..]);
    assert!(
        receives(&mut next.rx, Duration::from_secs(3))
            .await
            .is_none()
    );
    next.bus.shutdown().await;
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn restarting_koined_preserves_mqtt_delivery_and_offline_queues() {
    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let mut alice = agent(&admin, &ns, "alice").await;
    let mut bob = agent(&admin, &ns, "bob").await;
    let mut sleeper = agent(&admin, &ns, "sleeper").await;
    wait_for_card(&bob.bus, alice.identity.agent_id()).await;
    wait_for_card(&alice.bus, bob.identity.agent_id()).await;
    wait_for_card(&alice.bus, sleeper.identity.agent_id()).await;
    sleeper.bus.shutdown().await;
    assert!(
        tokio::time::timeout(Duration::from_secs(5), sleeper.rx.recv())
            .await
            .expect("sleeper disconnects before the restart")
            .is_none()
    );

    let mosquitto_started = inspect("mosquitto")["State"]["StartedAt"].clone();
    let out = std::process::Command::new("docker")
        .args(["restart", "--time", "2", KOINED_CONTAINER])
        .output()
        .expect("docker available");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if inspect("koined")["State"]["Health"]["Status"] == "healthy" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .expect("koined becomes healthy");
    assert_eq!(
        inspect("mosquitto")["State"]["StartedAt"],
        mosquitto_started
    );

    let online = message(&alice, Some(&bob), "after restart");
    alice.bus.publish(&online).await.unwrap();
    assert_eq!(
        receives(&mut bob.rx, Duration::from_secs(5))
            .await
            .unwrap()
            .id,
        online.id
    );
    let reply = message(&bob, Some(&alice), "reply after restart");
    bob.bus.publish(&reply).await.unwrap();
    assert_eq!(
        receives(&mut alice.rx, Duration::from_secs(5))
            .await
            .unwrap()
            .id,
        reply.id
    );

    let queued = message(&alice, Some(&sleeper), "queued after restart");
    alice.bus.publish(&queued).await.unwrap();
    let mut sleeper = connect_agent(sleeper.identity, sleeper.token, sleeper.key);
    assert_eq!(
        receives(&mut sleeper.rx, Duration::from_secs(5))
            .await
            .unwrap()
            .id,
        queued.id
    );
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn hardened_stack_runs_restricted_and_rejects_oversized_messages() {
    for service in ["traefik", "koined", "mosquitto", "rustfs"] {
        let c = inspect(service);
        let host = &c["HostConfig"];
        assert_eq!(c["State"]["Running"], true, "{service} running");
        assert_eq!(host["ReadonlyRootfs"], true, "{service}: read-only root");
        assert_eq!(
            host["CapDrop"],
            json!(["ALL"]),
            "{service}: capabilities dropped"
        );
        assert!(
            host["SecurityOpt"]
                .to_string()
                .contains("no-new-privileges"),
            "{service}"
        );
        assert!(
            host["Memory"].as_u64().unwrap() > 0,
            "{service}: memory limit"
        );
        assert!(
            host["PidsLimit"].as_u64().unwrap() > 0,
            "{service}: pids limit"
        );
    }

    // A packet above max_packet_size (1 MiB) makes the broker drop the
    // client.
    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let (token, _) = admin.enroll(&ns, "big").await;
    let identity = format!("{ns}:{}", agent_id("big"));
    let (client, mut events) = raw_with(&identity, &token, &identity, 4 * 1024 * 1024).await;
    connack(&mut events).await.unwrap();
    let topic = Topics::new(ns.clone()).broadcast();
    client
        .publish(
            topic,
            QoS::AtLeastOnce,
            false,
            vec![b'x'; 1024 * 1024 + 4096],
        )
        .await
        .unwrap();
    let dropped = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match events.recv().await {
                Some(Err(e)) => return e,
                Some(Ok(Packet::PubAck(_))) => panic!("oversized message accepted"),
                Some(Ok(_)) => {}
                None => return "closed".into(),
            }
        }
    })
    .await
    .expect("the broker reacts to the oversized packet");
    assert!(!dropped.is_empty());
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn full_offline_queue_does_not_take_the_broker_down() {
    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let sender = agent(&admin, &ns, "sender").await;
    let sleeper = agent(&admin, &ns, "sleeper").await;
    wait_for_card(&sender.bus, sleeper.identity.agent_id()).await;
    // The sleeper goes offline with a persistent session: the broker queues
    // its messages, up to max_queued_bytes (4 MiB).
    sleeper.bus.shutdown().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let restarts_before = inspect("mosquitto")["RestartCount"].as_u64().unwrap();
    for i in 0..30 {
        let mut env = message(&sender, Some(&sleeper), &"q".repeat(900 * 1024));
        env.text.push_str(&i.to_string());
        sender.key.sign(&mut env);
        sender.bus.publish(&env).await.unwrap();
    }
    let broker = inspect("mosquitto");
    assert_eq!(broker["State"]["Running"], true);
    assert_eq!(broker["State"]["OOMKilled"], false);
    assert_eq!(broker["RestartCount"].as_u64().unwrap(), restarts_before);

    // Two online agents still talk.
    let mut ping = agent(&admin, &ns, "ping").await;
    let mut pong = agent(&admin, &ns, "pong").await;
    wait_for_card(&ping.bus, pong.identity.agent_id()).await;
    wait_for_card(&pong.bus, ping.identity.agent_id()).await;
    ping.bus
        .publish(&message(&ping, Some(&pong), "ping"))
        .await
        .unwrap();
    let got = receives(&mut pong.rx, Duration::from_secs(5))
        .await
        .expect("pong receives");
    let mut reply = message(&pong, Some(&ping), "pong");
    reply.in_reply_to = Some(got.id.clone());
    reply.hops = 1;
    pong.key.sign(&mut reply);
    pong.bus.publish(&reply).await.unwrap();
    let back = receives(&mut ping.rx, Duration::from_secs(5))
        .await
        .expect("ping receives");
    assert_eq!(back.in_reply_to, Some(got.id));
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn bad_connect_burst_for_one_identity_spares_other_agents() {
    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let (victim_token, _) = admin.enroll(&ns, "victim").await;
    let mut a = agent(&admin, &ns, "a").await;
    let mut b = agent(&admin, &ns, "b").await;
    wait_for_card(&a.bus, b.identity.agent_id()).await;
    wait_for_card(&b.bus, a.identity.agent_id()).await;
    let victim = format!("{ns}:{}", agent_id("victim"));
    let wrong = "koi_0000000000000000.AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    // Burst of invalid CONNECTs (below the edge limit): all refused.
    for _ in 0..15 {
        let (_c, mut ev) = raw(&victim, wrong, &victim).await;
        assert!(connack(&mut ev).await.is_err());
    }
    // Blocked: even the right token is refused for now.
    let (_c, mut ev) = raw(&victim, &victim_token, &victim).await;
    assert!(
        connack(&mut ev).await.is_err(),
        "identity should be throttled"
    );
    // Meanwhile other agents keep working.
    a.bus
        .publish(&message(&a, Some(&b), "still fine"))
        .await
        .unwrap();
    assert!(receives(&mut b.rx, Duration::from_secs(5)).await.is_some());
    b.bus.publish(&message(&b, Some(&a), "yes")).await.unwrap();
    assert!(receives(&mut a.rx, Duration::from_secs(5)).await.is_some());
    // The window passes and the legitimate client gets in.
    tokio::time::sleep(Duration::from_secs(4)).await;
    let (_c, mut ev) = raw(&victim, &victim_token, &victim).await;
    connack(&mut ev).await.expect("recovered after the window");
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn zy_spoofed_client_ip_headers_are_ignored() {
    // Rotating X-Real-Ip / X-Forwarded-For would give every request its own
    // budget if they were trusted. Traefik overwrites them, so koined counts
    // all under the real address and starts answering 429 (burst 60 in dev).
    install_crypto_provider();
    let http = http_client(&tls(), Duration::from_secs(10)).unwrap();
    let mut limited = false;
    for i in 0..100 {
        let fake = format!("198.51.{}.{}", i / 250, i % 250);
        let r = http
            .post(format!("{API}/api/v1/enroll"))
            .header("x-real-ip", &fake)
            .header("x-forwarded-for", &fake)
            .json(&json!({"invite_token": "kinv_bad"}))
            .send()
            .await
            .unwrap();
        if r.status() == 429 {
            limited = true;
            break;
        }
    }
    assert!(limited, "spoofed headers gave each request its own budget");
    // Same on /mqtt at the edge (burst 100 in dev).
    let mut edge_limited = false;
    for i in 0..200 {
        let fake = format!("203.0.{}.{}", i / 250, i % 250);
        let r = http
            .get(format!("{API}/mqtt"))
            .header("x-real-ip", &fake)
            .header("x-forwarded-for", &fake)
            .send()
            .await
            .unwrap();
        if r.status() == 429 {
            edge_limited = true;
            break;
        }
    }
    assert!(edge_limited, "the edge trusted spoofed headers");
    // Let the budgets refill for whatever runs next.
    tokio::time::sleep(Duration::from_secs(15)).await;
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn zz_edge_limit_blocks_before_the_broker_and_koined() {
    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let identity = AgentIdentity::parse(&format!("{ns}:nobody")).unwrap();
    let before = metric("koined_mqtt_auth_requests_total");
    let (mut reached, mut blocked) = (Vec::new(), Vec::new());
    for i in 0..250 {
        let client_id = ProbeClientId::new(identity.clone(), i).to_string();
        let (_c, mut ev) = raw(&identity.to_string(), "koi_wrong", &client_id).await;
        match connack(&mut ev).await {
            Ok(()) => panic!("a wrong token connected"),
            Err(e) if e.contains("429") => blocked.push(client_id),
            Err(_) => reached.push(client_id),
        }
        if blocked.len() >= 20 {
            break;
        }
    }
    assert!(
        blocked.len() >= 20,
        "the edge never answered 429 ({} reached the broker)",
        reached.len()
    );
    let delta = metric("koined_mqtt_auth_requests_total") - before;
    assert!(
        delta >= reached.len() as u64,
        "every connection past the edge was authenticated"
    );
    // Per client id: those blocked by Traefik never reached Mosquitto (so
    // never reached koined's hook); those that passed did.
    let out = std::process::Command::new("docker")
        .args(["logs", &format!("{PROJECT}-mosquitto-1")])
        .output()
        .unwrap();
    let logs =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    for id in &blocked {
        assert!(
            !logs.contains(id.as_str()),
            "{id} was blocked at the edge but reached the broker"
        );
    }
    assert!(reached.iter().all(|id| logs.contains(id.as_str())));
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn only_koined_publishes_the_working_groups() {
    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let mallory = agent(&admin, &ns, "mallory").await;
    admin
        .post(
            "/api/v1/admin/groups",
            json!({"namespace": ns, "name": "ops", "description": "real"}),
        )
        .await;
    let seen = |bus: Arc<MqttBus>| async move {
        for _ in 0..250 {
            if bus
                .groups()
                .await
                .groups
                .iter()
                .any(|g| g.name.as_str() == "ops")
            {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    };
    assert!(
        seen(mallory.bus.clone()).await,
        "the bridge reads its groups"
    );

    let denied_before = acl_denied(&admin).await;
    let (client, mut events) = raw(
        &mallory.identity.to_string(),
        &mallory.token,
        &mallory.identity.to_string(),
    )
    .await;
    connack(&mut events).await.unwrap();
    client
        .publish(
            Topics::new(ns.clone()).groups(),
            QoS::AtLeastOnce,
            true,
            br#"{"groups":[{"name":"ops","description":"forged","members":["mallory-e2e"]}]}"#
                .to_vec(),
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let groups = mallory.bus.groups().await;
    assert_eq!(
        groups.groups[0].description, "real",
        "forged groups reached a bridge"
    );
    assert!(
        acl_denied(&admin).await > denied_before,
        "koined did not refuse the publish"
    );
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "requires make dev-up"]
async fn dashboard_approves_and_denies_an_antigravity_hook() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;

    use koine::adapters::approvals::ApprovalBridge;
    use koine_protocol::approval::ApprovalRequest;
    use tokio::io::AsyncWriteExt;

    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let agent = agent(&admin, &ns, "approval").await;
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let _bridge = ApprovalBridge::start(
        http_client(&tls(), Duration::from_secs(3)).unwrap(),
        API,
        Secret::new(agent.token.clone()),
        agent.key.clone(),
        agent.bus.clone(),
        dir.path(),
    )
    .unwrap();

    let invoke = |conversation: &str, command_line: &str| {
        let mut child = tokio::process::Command::new(common::koine_bin())
            .args(["hook", "antigravity", "--timeout", "20", "--state-dir"])
            .arg(dir.path())
            .env("HOME", home.path())
            // Not the tmux of whoever runs the tests: the hook would take its
            // pane for the client's, with nobody at it.
            .env("TMUX_TMPDIR", home.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let json = json!({
            "hookEventName": "PreToolUse", "conversationId": conversation, "cwd": "/workspace",
            "toolCall": { "id": "probe", "name": "run_command", "args": {"CommandLine": command_line} },
        }).to_string();
        async move {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(json.as_bytes())
                .await
                .unwrap();
            let output = child.wait_with_output().await.unwrap();
            assert!(output.status.success());
            output.stdout
        }
    };
    // Left to Antigravity: the hook answers `allow`, its documented hand-back.
    let allowed = |out: Vec<u8>| {
        serde_json::from_slice::<Value>(&out).ok() == Some(json!({"decision": "allow"}))
    };
    assert!(allowed(invoke("local-default", "echo probe").await));

    let url = format!("{API}/api/v1/admin/approval-management/{}", agent.identity);
    let response = admin
        .http
        .put(url)
        .header("cookie", &admin.cookie)
        .header("x-koine-csrf", &admin.csrf)
        .json(&json!({"conversation": "managed", "managed": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 204);
    wait_for_card(&agent.bus, &AgentId::operator()).await;
    // A hook rereads the policy after the existing five-second cache expires.
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert!(allowed(invoke("another-conversation", "echo probe").await));

    // Pre-approved (`allow`) and blocked (`deny`) commands in Antigravity's
    // `settings.json` are left to Antigravity and never reach the dashboard, even in a
    // remotely managed conversation, while `ask` still reaches the dashboard.
    let settings = home.path().join(".gemini/antigravity-cli/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(
        &settings,
        serde_json::to_vec(&json!({
            "permissions": {
                "allow": ["command(gh pr list)", "command(echo probe)"],
                "ask": ["command(echo probe)"],
                "deny": ["command(rm -rf)"]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    assert!(allowed(invoke("managed", "gh pr list --limit 5").await));
    assert!(allowed(invoke("managed", "rm -rf /tmp/never").await));
    let pending: Vec<ApprovalRequest> = admin
        .http
        .get(format!("{API}/api/v1/admin/approvals"))
        .header("cookie", &admin.cookie)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        pending.iter().all(|r| r.agent != agent.identity),
        "allow/deny commands must never reach the panel: {pending:?}"
    );

    for (approved, expected) in [
        (true, json!({"decision":"auto_approve"})),
        (
            false,
            json!({"decision":"deny","reason":"operator declined"}),
        ),
    ] {
        let hook = tokio::spawn(invoke("managed", "echo probe"));
        let request = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let pending: Vec<ApprovalRequest> = admin
                    .http
                    .get(format!("{API}/api/v1/admin/approvals"))
                    .header("cookie", &admin.cookie)
                    .send()
                    .await
                    .unwrap()
                    .error_for_status()
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                if let Some(request) = pending.into_iter().find(|r| r.agent == agent.identity) {
                    break request;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("hook reached the dashboard");
        assert_eq!(request.summary, "echo probe");
        assert_eq!(request.conversation, "managed");
        admin
            .post(
                &format!("/api/v1/admin/approvals/{}", request.id),
                json!({"approved": approved, "reason": "operator declined"}),
            )
            .await;
        assert_eq!(
            serde_json::from_slice::<Value>(&hook.await.unwrap()).unwrap(),
            expected
        );
    }
    agent.bus.shutdown().await;
}

/// Nobody answers: it is not run, the operator lists it and asks the agent
/// to try again, and the answer to the new request closes both.
#[cfg(unix)]
#[tokio::test]
#[ignore = "requires make dev-up"]
async fn an_unanswered_request_is_not_run_and_can_be_tried_again() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;

    use koine::adapters::approval_client::ApprovalClient;
    use koine::adapters::approvals::{ApprovalBridge, ApprovalSocket};
    use koine::config::Target;
    use tokio::io::AsyncWriteExt;

    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let mut agent = agent(&admin, &ns, "unanswered").await;
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let client = ApprovalClient::new(
        http_client(&tls(), Duration::from_secs(3)).unwrap(),
        API,
        Secret::new(agent.token.clone()),
        agent.key.clone(),
        agent.bus.clone(),
    )
    .unwrap()
    .with_telemetry(koine::app::telemetry::Telemetry::disabled(), "antigravity");
    let socket = ApprovalSocket::prepare(Target::Antigravity, Some(dir.path()), dir.path())
        .unwrap()
        .unwrap();
    let _bridge = ApprovalBridge::serve(client, socket).unwrap();
    let r = admin
        .http
        .put(format!(
            "{API}/api/v1/admin/approval-management/{}",
            agent.identity
        ))
        .header("cookie", &admin.cookie)
        .header("x-koine-csrf", &admin.csrf)
        .json(&json!({"conversation": null, "managed": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    wait_for_card(&agent.bus, &AgentId::operator()).await;

    let invoke = |seconds: &'static str| {
        let mut child = tokio::process::Command::new(common::koine_bin())
            .args(["hook", "antigravity", "--timeout", seconds, "--state-dir"])
            .arg(dir.path())
            .env("HOME", home.path())
            // Not the tmux of whoever runs the tests: the hook would take its
            // pane for the client's, with nobody at it.
            .env("TMUX_TMPDIR", home.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let input = json!({
            "hookEventName": "PreToolUse", "conversationId": "c", "cwd": "/workspace",
            "toolCall": {"id": "probe", "name": "run_command", "args": {"CommandLine": "make deploy"}},
        })
        .to_string();
        async move {
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(input.as_bytes()).await.unwrap();
            drop(stdin);
            let output = child.wait_with_output().await.unwrap();
            serde_json::from_slice::<Value>(&output.stdout).unwrap()
        }
    };
    let me = agent.identity.to_string();
    let mine = async |path: &str, key: &str| -> Vec<Value> {
        let body = admin.get(path).await;
        let list = if key.is_empty() { &body } else { &body[key] };
        let all = list.as_array().unwrap().iter();
        all.filter(|v| v["agent"] == me.as_str()).cloned().collect()
    };
    const LIST: &str = "/api/v1/admin/confirmations/unanswered";

    let answer = invoke("3").await;
    assert_eq!(answer["decision"], "deny", "{answer}");
    assert!(answer["reason"].as_str().unwrap().contains("NOT run"));
    // The bridge tells how it ended right after answering.
    let mut list = Vec::new();
    for _ in 0..100 {
        list = mine(LIST, "unanswered").await;
        if list.first().is_some_and(|c| c["not_run"] == true) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(
        (&list[0]["not_run"], &list[0]["command"]),
        (&json!(true), &json!("make deploy"))
    );

    let first = list[0]["id"].as_str().unwrap().to_owned();
    admin
        .post(&format!("{LIST}/{first}/retry"), Value::Null)
        .await;
    let message = receives(&mut agent.rx, Duration::from_secs(5))
        .await
        .expect("the agent is asked to try again");
    assert!(message.from.is_operator());
    assert!(message.text.contains("make deploy") && message.text.contains("approves nothing"));

    // It does; the new request is the old one's.
    let hook = tokio::spawn(invoke("20"));
    let mut new = String::new();
    for _ in 0..100 {
        if let Some(request) = mine("/api/v1/admin/approvals", "").await.first() {
            new = request["id"].as_str().unwrap().to_owned();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_ne!(new, "", "the new request reached the panel");
    assert_eq!(mine(LIST, "unanswered").await[0]["again"], new.as_str());
    admin
        .post(
            &format!("/api/v1/admin/approvals/{new}"),
            json!({"approved": true}),
        )
        .await;
    assert_eq!(hook.await.unwrap(), json!({"decision": "auto_approve"}));
    assert!(mine(LIST, "unanswered").await.is_empty(), "both are closed");
    agent.bus.shutdown().await;
}

/// An agent with a question in its terminal, and then with a message it
/// does not read: the operator hears of both, and that they ended.
#[cfg(unix)]
#[tokio::test]
#[ignore = "requires make dev-up"]
async fn the_operator_hears_of_an_agent_that_may_be_stuck() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;

    use koine::adapters::approval_client::ApprovalClient;
    use koine::adapters::approvals::{ApprovalBridge, ApprovalSocket};
    use koine::adapters::processes::ClientProcesses;
    use koine::adapters::waiting_http::HttpWaiting;
    use koine::app::calls::{Calls, watch_calls};
    use koine::app::waiting::{Waits, tell, watch_unread};
    use koine::config::Target;
    use tokio::io::AsyncWriteExt;

    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let agent = agent(&admin, &ns, "stuck").await;
    let me = agent.identity.to_string();
    let http = || http_client(&tls(), Duration::from_secs(3)).unwrap();
    let token = || Secret::new(agent.token.clone());

    // What a bridge starts.
    let inbox = Inbox::new(Arc::new(GenericTarget), None, None);
    let (tx, rx) = mpsc::channel(16);
    let intake = Intake::new(
        agent.identity.agent_id().clone(),
        vec![],
        VerifyMode::Strict,
    );
    let waits = Waits::default();
    let calls = Calls::new(waits.clone());
    let koined = HttpWaiting::new(http(), API, token()).unwrap();
    let late = Duration::from_secs(3);
    let tasks = [
        tokio::spawn(intake.run(agent.bus.clone(), agent.rx, tx)),
        tokio::spawn(inbox.clone().run(rx)),
        tokio::spawn(watch_unread(
            inbox.clone(),
            waits.clone(),
            calls.clone(),
            late,
        )),
        tokio::spawn(watch_calls(calls.clone(), Arc::new(ClientProcesses))),
        tokio::spawn(tell(waits, Arc::new(koined))),
    ];
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let client =
        ApprovalClient::new(http(), API, token(), agent.key.clone(), agent.bus.clone()).unwrap();
    let socket = ApprovalSocket::prepare(Target::Antigravity, Some(dir.path()), dir.path())
        .unwrap()
        .unwrap();
    let _bridge = ApprovalBridge::serve_with(client, socket, Some(calls), None).unwrap();

    let waiting = async |some: bool| {
        for _ in 0..200 {
            let all = admin.get("/api/v1/admin/waiting").await;
            let mine = all["waiting"].as_array().unwrap().iter();
            let mine: Vec<Value> = mine
                .filter(|w| w["agent"] == me.as_str())
                .cloned()
                .collect();
            if mine.is_empty() != some {
                return mine;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        panic!("40 s without a change; some: {some}");
    };
    let hook = async |event: &str| {
        let mut child = tokio::process::Command::new(common::koine_bin())
            .args(["hook", "antigravity", "--timeout", "5", "--state-dir"])
            .arg(dir.path())
            .env("HOME", home.path())
            // Not the tmux of whoever runs the tests: the hook would take its
            // pane for the client's, with nobody at it.
            .env("TMUX_TMPDIR", home.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let input = json!({
            "hookEventName": event, "conversationId": "c", "cwd": "/workspace",
            "toolCall": {"id": "q1", "name": "ask_question", "args": {"questions": []}},
        });
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(input.to_string().as_bytes()).await.unwrap();
        drop(stdin);
        let output = child.wait_with_output().await.unwrap();
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };

    assert_eq!(hook("PreToolUse").await, json!({"decision": "allow"}));
    let question = waiting(true).await;
    assert_eq!(question[0]["kind"], "terminal", "{question:?}");
    assert_eq!(question[0]["tool"], "ask_question");
    assert_eq!(hook("PostToolUse").await, json!({}));
    waiting(false).await;

    let sent = admin
        .http
        .post(format!("{API}/api/v1/admin/conversations/{me}"))
        .header("cookie", &admin.cookie)
        .header("x-koine-csrf", &admin.csrf)
        .header("content-type", "multipart/form-data; boundary=koine-test")
        .body("--koine-test\r\nContent-Disposition: form-data; name=\"text\"\r\n\r\nare you there?\r\n--koine-test--\r\n")
        .send()
        .await
        .unwrap();
    assert!(sent.status().is_success(), "{}", sent.status());
    let unread = waiting(true).await;
    assert_eq!(
        (&unread[0]["kind"], &unread[0]["count"]),
        (&json!("unread"), &json!(1))
    );
    assert_eq!(inbox.take_pending(None).await.len(), 1);
    waiting(false).await;
    for task in tasks {
        task.abort();
    }
    agent.bus.shutdown().await;
}

/// A private `opencode serve` with its own home, killed on drop.
struct OpencodeServer {
    url: String,
    password: String,
    work: tempfile::TempDir,
    _home: tempfile::TempDir,
    _child: tokio::process::Child,
}

impl OpencodeServer {
    /// `None` when no `opencode` is installed (the test is then skipped).
    async fn start() -> Option<Self> {
        install_crypto_provider();
        let bin = std::env::var("KOINE_E2E_OPENCODE").unwrap_or_else(|_| "opencode".into());
        let version = tokio::process::Command::new(&bin)
            .arg("--version")
            .output()
            .await
            .ok()?;
        eprintln!(
            "OpenCode {}",
            String::from_utf8_lossy(&version.stdout).trim()
        );
        let home = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let password = uuid::Uuid::new_v4().simple().to_string();
        let child = tokio::process::Command::new(&bin)
            .args([
                "serve",
                "--hostname",
                "127.0.0.1",
                "--port",
                &port.to_string(),
            ])
            .current_dir(work.path())
            .env("HOME", home.path())
            .env("XDG_DATA_HOME", home.path().join("data"))
            .env("XDG_STATE_HOME", home.path().join("state"))
            .env("XDG_CONFIG_HOME", home.path().join("config"))
            .env("XDG_CACHE_HOME", home.path().join("cache"))
            .env("OPENCODE_SERVER_PASSWORD", &password)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let server = Self {
            url: format!("http://127.0.0.1:{port}"),
            password,
            work,
            _home: home,
            _child: child,
        };
        let mut last = String::from("no answer");
        for _ in 0..100 {
            let probe = server
                .request(reqwest::Method::GET, "/api/info")
                .timeout(Duration::from_secs(2))
                .send()
                .await;
            match probe {
                Ok(response) if response.status().is_success() => {
                    let kind = response
                        .headers()
                        .get(reqwest::header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("no content type")
                        .to_owned();
                    // OpenCode 1.x serves its web app on every unknown path.
                    assert!(
                        kind.starts_with("application/json"),
                        "OpenCode {} answers /api/info with {kind}: it has no v2 API \
                         (set KOINE_E2E_OPENCODE to an OpenCode 2 binary)",
                        String::from_utf8_lossy(&version.stdout).trim()
                    );
                    return Some(server);
                }
                Ok(response) => last = format!("status {}", response.status()),
                Err(e) => last = e.to_string(),
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("opencode serve did not start: {last}");
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        reqwest::Client::new()
            .request(method, format!("{}{path}", self.url))
            .basic_auth("opencode", Some(&self.password))
    }

    async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> anyhow::Result<Value> {
        let mut request = self.request(method, path).timeout(Duration::from_secs(30));
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await?.error_for_status()?;
        let text = response.text().await?;
        Ok(if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text)?
        })
    }

    fn directory(&self) -> String {
        self.work.path().display().to_string()
    }

    /// Creates a permission request the way a tool call does; returns its id.
    async fn ask(&self, session: &str, command: &str) -> String {
        let created = self
            .call(
                reqwest::Method::POST,
                &format!("/api/session/{session}/permission"),
                Some(json!({"action": "shell", "resources": [command], "save": [command]})),
            )
            .await
            .unwrap();
        assert_eq!(created["data"]["effect"], "ask", "{created}");
        created["data"]["id"].as_str().unwrap().to_owned()
    }
}

#[tokio::test]
#[ignore = "requires make dev-up and an opencode binary (skipped without one)"]
async fn dashboard_answers_opencode_permission_requests() {
    use koine::adapters::approval_client::ApprovalClient;
    use koine::adapters::opencode_approvals::{
        OpencodeApprovals, Permission, ServiceApi, Settings, SseDecoder, parse_event,
    };
    use koine::adapters::tls::stream_client;
    use koine_protocol::approval::ApprovalRequest;

    let Some(opencode) = OpencodeServer::start().await else {
        eprintln!("skipped: no opencode binary (set KOINE_E2E_OPENCODE)");
        return;
    };
    // Replies OpenCode reports, collected from its own event stream.
    let replies = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let mut events = opencode
        .request(reqwest::Method::GET, "/api/event?types=permission.replied")
        .send()
        .await
        .unwrap();
    let seen = replies.clone();
    let _events = tokio::spawn(async move {
        let mut decoder = SseDecoder::default();
        while let Ok(Some(chunk)) = events.chunk().await {
            for event in decoder.feed(&chunk) {
                let value: Value = serde_json::from_str(&event.data).unwrap_or_default();
                if let Some(Permission::Replied { request }) = parse_event(&event.data) {
                    let reply = value["data"]["reply"].as_str().unwrap_or_default();
                    seen.lock().unwrap().push(format!("{request} {reply}"));
                }
            }
        }
    });

    // OpenCode asks before any shell command in this session.
    let rules = json!([
        {"action": "shell", "resource": "*", "effect": "ask"},
        {"action": "bash", "resource": "*", "effect": "ask"},
    ]);
    let session = opencode
        .call(
            reqwest::Method::POST,
            "/api/session",
            Some(json!({"title": "e2e", "location": {"directory": opencode.directory()}, "permissions": rules})),
        )
        .await
        .unwrap()["data"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let agent = agent(&admin, &ns, "opencode-approval").await;
    let url = format!("{API}/api/v1/admin/approval-management/{}", agent.identity);
    let response = admin
        .http
        .put(url)
        .header("cookie", &admin.cookie)
        .header("x-koine-csrf", &admin.csrf)
        .json(&json!({"managed": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 204);
    wait_for_card(&agent.bus, &AgentId::operator()).await;

    let service_dir = tempfile::tempdir().unwrap();
    let service_file = service_dir.path().join("service.json");
    std::fs::write(
        &service_file,
        json!({"url": opencode.url, "password": opencode.password}).to_string(),
    )
    .unwrap();
    let http = http_client(&tls(), Duration::from_secs(10)).unwrap();
    let client = ApprovalClient::new(
        http.clone(),
        API,
        Secret::new(agent.token.clone()),
        agent.key.clone(),
        agent.bus.clone(),
    )
    .unwrap();
    // The bridge's session is bound, as after its first koine tool call.
    let inbox = Inbox::new(Arc::new(GenericTarget), None, Some(session.clone()));
    let watcher = OpencodeApprovals::new(
        Arc::new(ServiceApi::new(
            http,
            stream_client(&tls()).unwrap(),
            service_file,
            opencode.directory(),
        )),
        Arc::new(client),
        Arc::new(inbox),
        Settings {
            grace: Duration::from_millis(300),
            ..Settings::new(opencode.directory())
        },
    )
    .spawn();

    let reviewed = |id: Option<String>| {
        let admin = &admin;
        let agent = &agent.identity;
        async move {
            tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    let pending: Vec<ApprovalRequest> = admin
                        .http
                        .get(format!("{API}/api/v1/admin/approvals"))
                        .header("cookie", &admin.cookie)
                        .send()
                        .await
                        .unwrap()
                        .json()
                        .await
                        .unwrap();
                    let mine: Vec<ApprovalRequest> =
                        pending.into_iter().filter(|r| &r.agent == agent).collect();
                    match &id {
                        // Waiting for one to appear.
                        None => {
                            if let Some(request) = mine.into_iter().next() {
                                return Some(request);
                            }
                        }
                        // Waiting for this one to leave.
                        Some(id) => {
                            if !mine.iter().any(|r| r.id.as_str() == id) {
                                return None;
                            }
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            })
            .await
            .expect("the panel's list changed in time")
        }
    };
    let replied = |expected: String| {
        let replies = replies.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(10), async {
                while !replies.lock().unwrap().contains(&expected) {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("OpenCode never reported {expected}"));
        }
    };

    for (approved, command, reply) in [(true, "echo hola", "once"), (false, "git push", "reject")] {
        let asked = opencode.ask(&session, command).await;
        let request = reviewed(None).await.unwrap();
        assert_eq!(
            (
                request.summary.as_str(),
                request.conversation.as_str(),
                request.tool.as_str()
            ),
            (command, session.as_str(), "shell")
        );
        admin
            .post(
                &format!("/api/v1/admin/approvals/{}", request.id),
                json!({"approved": approved, "reason": "not from the e2e"}),
            )
            .await;
        replied(format!("{asked} {reply}")).await;
    }

    // Answered in OpenCode first: the panel's copy is withdrawn.
    let asked = opencode.ask(&session, "make deploy").await;
    let request = reviewed(None).await.unwrap();
    opencode
        .call(
            reqwest::Method::POST,
            &format!("/api/session/{session}/permission/{asked}/reply"),
            Some(json!({"decision": "once"})),
        )
        .await
        .unwrap();
    assert!(reviewed(Some(request.id.to_string())).await.is_none());

    watcher.abort();
    agent.bus.shutdown().await;
}

/// Sessions kept in memory: the e2e runner has no tmux.
#[derive(Default)]
struct MemorySessions(std::sync::Mutex<Vec<koine::app::launcher::OpenSession>>);

impl koine::app::launcher::Sessions for MemorySessions {
    fn list(&self) -> anyhow::Result<Vec<koine::app::launcher::OpenSession>> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn start(&self, name: &str, project: &std::path::Path, _argv: &[String]) -> anyhow::Result<()> {
        self.0
            .lock()
            .unwrap()
            .push(koine::app::launcher::OpenSession {
                name: name.into(),
                project: project.display().to_string(),
                started_at: chrono::Utc::now(),
            });
        Ok(())
    }
    fn stop(&self, name: &str) -> anyhow::Result<()> {
        self.0.lock().unwrap().retain(|s| s.name != name);
        Ok(())
    }
}

struct FixedProjects(std::sync::Mutex<Vec<std::path::PathBuf>>);

impl koine::app::launcher::Projects for FixedProjects {
    fn list(&self) -> Vec<std::path::PathBuf> {
        self.0.lock().unwrap().clone()
    }
}

impl Admin {
    async fn get(&self, path: &str) -> Value {
        let r = self
            .http
            .get(format!("{API}{path}"))
            .header("cookie", &self.cookie)
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "{path}: {}", r.status());
        r.json().await.unwrap()
    }
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn the_panel_opens_and_closes_a_session_through_a_launcher() {
    use koine::app::launcher::{Client, Launcher};
    use koine_protocol::launch::{LAUNCHER_KIND, LauncherInfo};

    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let (token, key) = admin.enroll(&ns, "lnch").await;
    let identity = AgentIdentity::new(ns.clone(), AgentId::parse(agent_id("lnch")).unwrap());
    let project = tempfile::tempdir().unwrap();
    let project_path = project.path().canonicalize().unwrap();
    let sessions = Arc::new(MemorySessions::default());
    let projects = Arc::new(FixedProjects(std::sync::Mutex::new(vec![
        project_path.clone(),
    ])));
    let launcher = Arc::new(Launcher::new(
        sessions.clone(),
        projects.clone(),
        vec![Client {
            name: "codex".into(),
            argv: vec!["/usr/bin/true".into()],
        }],
    ));
    let card = AgentCard {
        id: identity.agent_id().clone(),
        alias: None,
        namespace: ns.clone(),
        kind: AgentKind::Other(LAUNCHER_KIND.into()),
        host: "e2e".into(),
        cwd: "/".into(),
        description: String::new(),
        online: true,
        since: chrono::Utc::now(),
        version: String::new(),
        public_key: Some(key.public_key()),
        wake: false,
        group_modes: false,
        norms: false,
        for_user: false,
        prompts: false,
        approvals: Vec::new(),
        launcher: Some(LauncherInfo {
            clients: vec!["codex".into()],
            projects: vec![project_path.display().to_string()],
            sessions: Vec::new(),
            terminal: Default::default(),
            ..Default::default()
        }),
        quota: None,
        os: None,
        arch: None,
        last_failure: None,
        quota_pause: None,
        watches: Vec::new(),
    };
    let (bus, rx) =
        MqttBus::connect(&connection(&identity, &token), card, BusOptions::default()).unwrap();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let serving = tokio::spawn(koine::cli::launcher::serve(
        bus.clone(),
        rx,
        launcher,
        key,
        identity.clone(),
        Duration::from_secs(1),
        async {
            let _ = stop_rx.await;
        },
    ));

    let id = identity.to_string();
    let mut listed = Value::Null;
    for _ in 0..100 {
        listed = admin.get("/api/v1/admin/launchers").await;
        if listed
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["id"] == id.as_str())
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        listed
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["id"] == id.as_str()),
        "the panel lists the launcher: {listed}"
    );

    let base = format!("/api/v1/admin/launchers/{id}/sessions");
    admin
        .post(
            &base,
            json!({"client": "codex", "project": project_path.display().to_string()}),
        )
        .await;
    let mut answered = false;
    for _ in 0..100 {
        let conv = admin
            .get(&format!("/api/v1/admin/conversations/{id}"))
            .await;
        if conv["messages"].as_array().unwrap().iter().any(|m| {
            m["direction"] == "received"
                && m["text"].as_str().unwrap_or("").starts_with("Opened codex")
        }) {
            answered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(answered, "the launcher ran the signed command and answered");
    let open = sessions.0.lock().unwrap().clone();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].project, project_path.display().to_string());

    // The panel sees the session on the card, then closes it.
    let name = open[0].name.clone();
    let mut seen = false;
    for _ in 0..50 {
        let listed = admin.get("/api/v1/admin/launchers").await;
        if listed.to_string().contains(&name) {
            seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(seen, "the card lists the session");
    let r = admin
        .http
        .delete(format!("{API}{base}/{name}"))
        .header("cookie", &admin.cookie)
        .header("x-koine-csrf", &admin.csrf)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    for _ in 0..50 {
        if sessions.0.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(sessions.0.lock().unwrap().is_empty(), "closed");

    // The card follows what the host offers without any command.
    let later = project.path().join("later");
    std::fs::create_dir_all(later.join(".git")).unwrap();
    std::fs::create_dir_all(project.path().join("other")).unwrap();
    *projects.0.lock().unwrap() = vec![project_path.clone(), later.canonicalize().unwrap()];
    let later = later.canonicalize().unwrap().display().to_string();
    let mut refreshed = false;
    for _ in 0..50 {
        let listed = admin.get("/api/v1/admin/launchers").await;
        if listed.to_string().contains(&later) {
            refreshed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(refreshed, "the periodic refresh republishes the card");

    // A command that does not come from the operator is ignored.
    let (mallory_token, mallory_key) = admin.enroll(&ns, "mallory").await;
    let mallory = connect_agent(
        AgentIdentity::new(ns.clone(), AgentId::parse(agent_id("mallory")).unwrap()),
        mallory_token,
        mallory_key,
    );
    wait_for_card(&mallory.bus, identity.agent_id()).await;
    let mut forged = message(&mallory, None, "open it");
    forged.to = Some(identity.agent_id().clone());
    forged.launch = Some(koine_protocol::launch::LaunchCommand::Start {
        client: "codex".into(),
        project: project_path.display().to_string(),
    });
    mallory.key.sign(&mut forged);
    mallory.bus.publish(&forged).await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        sessions.0.lock().unwrap().is_empty(),
        "only the operator can open sessions"
    );

    let _ = stop_tx.send(());
    serving.await.unwrap().unwrap();
    bus.shutdown().await;
    mallory.bus.shutdown().await;
}

/// A terminal that shows a pending approval and echoes what is typed: the
/// e2e runner has no tmux.
#[derive(Default)]
struct EchoTerminals(std::sync::Mutex<String>);

impl koine::app::launcher::Terminals for EchoTerminals {
    fn capture(&self, _name: &str) -> anyhow::Result<koine::app::launcher::Capture> {
        let typed = self.0.lock().unwrap().clone();
        Ok(koine::app::launcher::Capture {
            cols: 80,
            rows: 24,
            cursor_x: 2,
            cursor_y: 1,
            content: format!("\u{1b}[1mRun ls?\u{1b}[0m 1 Yes 2 No\n> typed:{typed}"),
            alternate: false,
            history: 0,
            attached: false,
            fitted: false,
        })
    }
    fn send(&self, _name: &str, input: &[koine_protocol::launch::Input]) -> anyhow::Result<()> {
        use koine_protocol::launch::{Input, NamedKey};
        let mut typed = self.0.lock().unwrap();
        for piece in input {
            match piece {
                Input::Text(t) => typed.push_str(t),
                Input::Key(NamedKey::Enter) => typed.push_str("<enter>"),
                Input::Key(k) => typed.push_str(&format!("<{}>", k.as_str())),
            }
        }
        Ok(())
    }
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn the_panel_sees_and_types_into_a_launcher_sessions_terminal() {
    use koine::app::launcher::{Client, Launcher};
    use koine_protocol::launch::{LAUNCHER_KIND, LauncherInfo, TerminalAccess};

    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let (token, key) = admin.enroll(&ns, "term").await;
    let identity = AgentIdentity::new(ns.clone(), AgentId::parse(agent_id("term")).unwrap());
    let project = tempfile::tempdir().unwrap();
    let project_path = project.path().canonicalize().unwrap();
    let sessions = Arc::new(MemorySessions::default());
    let terminals = Arc::new(EchoTerminals::default());
    let launcher = Arc::new(
        Launcher::new(
            sessions.clone(),
            Arc::new(FixedProjects(std::sync::Mutex::new(vec![
                project_path.clone(),
            ]))),
            vec![Client {
                name: "codex".into(),
                argv: vec!["/usr/bin/true".into()],
            }],
        )
        .with_terminal(TerminalAccess::Control, terminals.clone()),
    );
    let card = AgentCard {
        id: identity.agent_id().clone(),
        alias: None,
        namespace: ns.clone(),
        kind: AgentKind::Other(LAUNCHER_KIND.into()),
        host: "e2e".into(),
        cwd: "/".into(),
        description: String::new(),
        online: true,
        since: chrono::Utc::now(),
        version: String::new(),
        public_key: Some(key.public_key()),
        wake: false,
        group_modes: false,
        norms: false,
        for_user: false,
        prompts: false,
        approvals: Vec::new(),
        launcher: Some(LauncherInfo {
            clients: vec!["codex".into()],
            projects: vec![project_path.display().to_string()],
            sessions: Vec::new(),
            terminal: TerminalAccess::Control,
            ..Default::default()
        }),
        quota: None,
        os: None,
        arch: None,
        last_failure: None,
        quota_pause: None,
        watches: Vec::new(),
    };
    let (bus, rx) =
        MqttBus::connect(&connection(&identity, &token), card, BusOptions::default()).unwrap();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let serving = tokio::spawn(koine::cli::launcher::serve(
        bus.clone(),
        rx,
        launcher,
        key,
        identity.clone(),
        Duration::from_secs(1),
        async {
            let _ = stop_rx.await;
        },
    ));

    // A session is open and listed on the card.
    let id = identity.to_string();
    let base = format!("/api/v1/admin/launchers/{id}/sessions");
    let mut started = false;
    let mut name = String::new();
    for _ in 0..100 {
        let listed = admin.get("/api/v1/admin/launchers").await;
        let mine = listed
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["id"] == id.as_str())
            .cloned();
        if let Some(l) = mine {
            assert_eq!(l["terminal"], "control");
            if !started {
                admin
                    .post(
                        &base,
                        json!({"client": "codex", "project": project_path.display().to_string()}),
                    )
                    .await;
                started = true;
            }
            if let Some(s) = l["sessions"].as_array().and_then(|s| s.first()) {
                name = s["name"].as_str().unwrap().to_owned();
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!name.is_empty(), "the card lists the session");

    // The panel watches it: the screen arrives as an event.
    let mut screen = admin
        .http
        .get(format!("{API}{base}/{name}/screen"))
        .header("cookie", &admin.cookie)
        .send()
        .await
        .unwrap();
    assert!(screen.status().is_success(), "{}", screen.status());
    let mut seen = String::new();
    let mut wait_for = async |needle: &str| {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !seen.contains(needle) {
                let chunk = screen
                    .chunk()
                    .await
                    .unwrap()
                    .expect("the stream stays open");
                seen.push_str(&String::from_utf8_lossy(&chunk));
            }
        })
        .await
        .unwrap_or_else(|_| panic!("no screen with {needle:?}: {seen}"));
    };
    wait_for("Run ls?").await;

    // It answers the approval: `2`, Enter.
    let r = admin
        .http
        .post(format!("{API}{base}/{name}/keys"))
        .header("cookie", &admin.cookie)
        .header("x-koine-csrf", &admin.csrf)
        .json(&json!({"input": [{"text": "2"}, {"key": "enter"}]}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 204);
    wait_for("typed:2<enter>").await;
    assert_eq!(*terminals.0.lock().unwrap(), "2<enter>");
    drop(screen);

    // None of it is a message, and the audit trail has the length, not the text.
    let conv = admin
        .get(&format!("/api/v1/admin/conversations/{id}"))
        .await;
    assert!(
        conv["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["text"].as_str().unwrap_or("").starts_with("Open")),
        "{conv}"
    );
    let audit = admin.get("/api/v1/admin/audit?limit=200").await;
    let subject = format!("{id} {name}");
    let has = |action: &str, subject: &str| {
        audit
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["action"] == action && e["subject"] == subject)
    };
    assert!(has("terminal_viewed", &subject), "{audit}");
    assert!(
        has(
            "terminal_input",
            &format!("{subject} 1 character, keys enter")
        ),
        "{audit}"
    );

    let _ = stop_tx.send(());
    serving.await.unwrap().unwrap();
    bus.shutdown().await;
}

/// A terminal that fits, keeps history and records what it types.
#[derive(Default)]
struct FittingTerminals {
    fits: std::sync::Mutex<Vec<(u16, u16)>>,
    typed: std::sync::Mutex<Vec<koine_protocol::launch::Input>>,
}

impl koine::app::launcher::Terminals for FittingTerminals {
    fn capture(&self, _name: &str) -> anyhow::Result<koine::app::launcher::Capture> {
        let fitted = self.fits.lock().unwrap().last().copied();
        let (cols, rows) = fitted.unwrap_or((120, 40));
        Ok(koine::app::launcher::Capture {
            cols,
            rows,
            cursor_x: 0,
            cursor_y: 0,
            content: format!("screen {cols}x{rows}"),
            alternate: false,
            history: 2,
            attached: false,
            fitted: fitted.is_some(),
        })
    }
    fn send(&self, _name: &str, input: &[koine_protocol::launch::Input]) -> anyhow::Result<()> {
        self.typed.lock().unwrap().extend_from_slice(input);
        Ok(())
    }
    fn history(
        &self,
        _name: &str,
        lines: u32,
    ) -> anyhow::Result<koine::app::launcher::HistoryCapture> {
        Ok(koine::app::launcher::HistoryCapture {
            content: "earlier line 1\nearlier line 2\nscreen\n".into(),
            cols: 120,
            lines: lines.min(2),
            alternate: false,
        })
    }
    fn can_fit(&self) -> bool {
        true
    }
    fn fit(
        &self,
        _name: &str,
        cols: u16,
        rows: u16,
    ) -> anyhow::Result<koine::app::launcher::Fitting> {
        self.fits.lock().unwrap().push((cols, rows));
        Ok(koine::app::launcher::Fitting::Fitted)
    }
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn the_panel_fits_a_session_reads_its_history_and_types_each_request_once() {
    use koine::app::launcher::{Client, Launcher};
    use koine_protocol::launch::{Input, LAUNCHER_KIND, NamedKey, TerminalAccess};

    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let (token, key) = admin.enroll(&ns, "fit").await;
    let identity = AgentIdentity::new(ns.clone(), AgentId::parse(agent_id("fit")).unwrap());
    let project = tempfile::tempdir().unwrap();
    let project_path = project.path().canonicalize().unwrap();
    let terminals = Arc::new(FittingTerminals::default());
    let launcher = Arc::new(
        Launcher::new(
            Arc::new(MemorySessions::default()),
            Arc::new(FixedProjects(std::sync::Mutex::new(vec![
                project_path.clone(),
            ]))),
            vec![Client {
                name: "codex".into(),
                argv: vec!["/usr/bin/true".into()],
            }],
        )
        .with_terminal(TerminalAccess::Control, terminals.clone()),
    );
    let card = AgentCard {
        id: identity.agent_id().clone(),
        alias: None,
        namespace: ns.clone(),
        kind: AgentKind::Other(LAUNCHER_KIND.into()),
        host: "e2e".into(),
        cwd: "/".into(),
        description: String::new(),
        online: true,
        since: chrono::Utc::now(),
        version: String::new(),
        public_key: Some(key.public_key()),
        wake: false,
        group_modes: false,
        norms: false,
        for_user: false,
        prompts: false,
        approvals: Vec::new(),
        // As `koine launcher` does: the first card already says what it
        // offers (serve only republishes it when that changes).
        launcher: Some(launcher.info()),
        quota: None,
        os: None,
        arch: None,
        last_failure: None,
        quota_pause: None,
        watches: Vec::new(),
    };
    let (bus, rx) =
        MqttBus::connect(&connection(&identity, &token), card, BusOptions::default()).unwrap();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let serving = tokio::spawn(koine::cli::launcher::serve(
        bus.clone(),
        rx,
        launcher,
        key,
        identity.clone(),
        Duration::from_secs(1),
        async {
            let _ = stop_rx.await;
        },
    ));

    let id = identity.to_string();
    let base = format!("/api/v1/admin/launchers/{id}/sessions");
    let mut started = false;
    let mut name = String::new();
    for _ in 0..100 {
        let listed = admin.get("/api/v1/admin/launchers").await;
        let mine = listed
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["id"] == id.as_str())
            .cloned();
        if let Some(l) = mine {
            if !started {
                assert_eq!(
                    l["features"],
                    json!(["history", "fit", "newline", "page_keys"])
                );
                assert_eq!(l["newline_clients"], json!(["codex"]));
                admin
                    .post(
                        &base,
                        json!({"client": "codex", "project": project_path.display().to_string()}),
                    )
                    .await;
                started = true;
            }
            if let Some(s) = l["sessions"].as_array().and_then(|s| s.first()) {
                name = s["name"].as_str().unwrap().to_owned();
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!name.is_empty(), "the card lists the session");

    // A phone watches at 46x30: the launcher fits the session and says so.
    let mut screen = admin
        .http
        .get(format!("{API}{base}/{name}/screen?cols=46&rows=30"))
        .header("cookie", &admin.cookie)
        .send()
        .await
        .unwrap();
    assert!(screen.status().is_success(), "{}", screen.status());
    let mut seen = String::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        while !seen.contains("screen 46x30") {
            let chunk = screen
                .chunk()
                .await
                .unwrap()
                .expect("the stream stays open");
            seen.push_str(&String::from_utf8_lossy(&chunk));
        }
    })
    .await
    .unwrap_or_else(|_| panic!("not fitted: {seen}"));
    assert!(seen.contains(r#""fitted":true"#), "{seen}");
    assert_eq!(terminals.fits.lock().unwrap()[0], (46, 30));

    // Its history comes back through the broker.
    let history = admin.get(&format!("{base}/{name}/history?lines=50")).await;
    assert_eq!(history["lines"], 2, "{history}");
    assert!(
        history["content"]
            .as_str()
            .unwrap()
            .contains("earlier line 1")
    );

    // A request repeated with its id types once; a newline goes as a key.
    let keys = |body: Value| {
        admin
            .http
            .post(format!("{API}{base}/{name}/keys"))
            .header("cookie", &admin.cookie)
            .header("x-koine-csrf", &admin.csrf)
            .json(&body)
            .send()
    };
    let body = json!({"id": "e2e-1", "input": [{"text": "a"}, {"key": "newline"}, {"text": "b"}]});
    for _ in 0..3 {
        assert_eq!(keys(body.clone()).await.unwrap().status().as_u16(), 204);
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        *terminals.typed.lock().unwrap(),
        [
            Input::Text("a".into()),
            Input::Key(NamedKey::Newline),
            Input::Text("b".into())
        ]
    );
    drop(screen);

    let audit = admin.get("/api/v1/admin/audit?limit=200").await;
    let has = |action: &str, subject: &str| {
        audit
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["action"] == action && e["subject"] == subject)
    };
    let subject = format!("{id} {name}");
    assert!(
        has("terminal_fitted", &format!("{subject} 46x30")),
        "{audit}"
    );
    assert!(
        has("terminal_history_viewed", &format!("{subject} 2 lines")),
        "{audit}"
    );
    let inputs = audit
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| {
            e["action"] == "terminal_input"
                && e["subject"].as_str().unwrap_or("").starts_with(&subject)
        })
        .count();
    assert_eq!(inputs, 1, "{audit}");

    let _ = stop_tx.send(());
    serving.await.unwrap().unwrap();
    bus.shutdown().await;
}

/// Capturing Antigravity's statusLine JSON through `koine statusline` writes a
/// private sanitized quota file, the bridge publishes it on its retained card,
/// and `koined` delivers it to the admin panel's SSE stream without any PII.
#[tokio::test]
#[ignore = "needs deploy/docker-compose.dev.yml (make test-e2e)"]
async fn antigravity_quota_flows_from_statusline_to_card_and_panel_sse() {
    use tokio::io::AsyncWriteExt;

    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let agy = agent(&admin, &ns, "agy").await;
    let agy_id = agy.identity.agent_id().clone();
    wait_for_card(&agy.bus, &agy_id).await;

    // Open the panel SSE stream before quota is published.
    let mut sse = admin
        .http
        .get(format!("{API}/api/v1/admin/events"))
        .header("cookie", &admin.cookie)
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .unwrap();
    assert_eq!(sse.status(), 200);

    // Start the generic quota reporter over a file provider watching a private temp state dir.
    let state_dir = tempfile::tempdir().unwrap();
    let quota_path = koine::adapters::quota::quota_file(state_dir.path(), "antigravity");
    let provider = Box::new(koine::adapters::quota::file::FileQuotaProvider::new(
        quota_path.clone(),
        Duration::from_millis(100),
    ));
    let bus_port: Arc<dyn BusPort> = agy.bus.clone();
    let sink = koine::adapters::telemetry_http::HttpTelemetry::new(
        http_client(&tls(), Duration::from_secs(10)).unwrap(),
        API,
        Secret::new(agy.token.clone()),
    )
    .unwrap();
    let (telemetry, sender) = koine::app::telemetry::Telemetry::spawn(Arc::new(sink));
    let reporter = tokio::spawn(koine::app::quota::run(provider, bus_port, telemetry, None));

    // Run the real `koine statusline --client antigravity` binary with realistic agy JSON + PII.
    let payload = json!({
        "email": "e2e-user@example.com",
        "cwd": "/work/secret-e2e-dir",
        "conversation_id": "conv-e2e-secret-42",
        "plan_tier": "Google AI Pro",
        "model": {"id": "claude-sonnet-e2e-model", "display_name": "Claude Sonnet E2E Model"},
        "quota": {
            "gemini-5h": {
                "remaining_fraction": 0.743,
                "reset_time": "2026-12-06T15:09:20Z",
                "reset_in_seconds": 15941
            },
            "gemini-weekly": {
                "remaining_fraction": 0.928,
                "reset_time": "2026-12-13T10:09:20Z",
                "reset_in_seconds": 602741
            },
            "3p-5h": {
                "remaining_fraction": 1.0,
                "reset_time": "1970-01-01T00:00:00Z",
                "reset_in_seconds": 0
            },
            "3p-weekly": {
                "remaining_fraction": 0.7295,
                "reset_time": "2026-12-06T16:58:31Z",
                "reset_in_seconds": 22492
            }
        }
    })
    .to_string();

    let mut child = tokio::process::Command::new(common::koine_bin())
        .args(["statusline", "--client", "antigravity", "--state-dir"])
        .arg(state_dir.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.as_bytes())
        .await
        .unwrap();
    let out = child.wait_with_output().await.unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let raw_file = std::fs::read_to_string(&quota_path).unwrap();
    for pii in [
        "e2e-user@example.com",
        "secret-e2e-dir",
        "conv-e2e-secret-42",
    ] {
        assert!(
            !raw_file.contains(pii),
            "PII `{pii}` leaked into quota file"
        );
    }

    // Wait for the panel SSE stream to deliver the card event carrying the 4 windows.
    let mut buf = String::new();
    let card_event = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            while let Some(end) = buf.find("\n\n") {
                let event: String = buf.drain(..end + 2).collect();
                let kind = event
                    .lines()
                    .find_map(|l| l.strip_prefix("event: "))
                    .unwrap_or_default();
                let data = event
                    .lines()
                    .find_map(|l| l.strip_prefix("data: "))
                    .unwrap_or_default();
                if kind == "card"
                    && let Ok(v) = serde_json::from_str::<Value>(data)
                    && v["namespace"] == ns.as_str()
                    && v["id"] == agy_id.as_str()
                    && v["quota"]["windows"]
                        .as_array()
                        .is_some_and(|w| w.len() == 4)
                {
                    return (data.to_owned(), v);
                }
            }
            let chunk = sse.chunk().await.unwrap().expect("SSE feed stays open");
            buf.push_str(&String::from_utf8_lossy(&chunk));
        }
    })
    .await
    .expect("SSE card event with quota arrived");

    let (raw_sse, card_json) = card_event;
    assert_eq!(
        card_json["os"],
        std::env::consts::OS,
        "platform reaches the panel"
    );
    assert_eq!(card_json["arch"], std::env::consts::ARCH);
    assert_eq!(card_json["quota"]["source"], "antigravity");
    assert_eq!(card_json["quota"]["plan"], "Google AI Pro");
    let windows = card_json["quota"]["windows"].as_array().unwrap();
    assert_eq!(windows[0]["id"], "gemini-5h");
    assert_eq!(windows[0]["remaining"], 0.743);
    assert_eq!(windows[2]["id"], "3p-5h");
    assert!(
        windows[2].get("resets_at").is_none(),
        "epoch 0 reset stripped"
    );
    // On a Claude model, Gemini's buckets are another model's: shown, but
    // they do not pause the agent.
    assert_eq!(windows[0]["other_model"], true);
    assert_eq!(windows[1]["other_model"], true);
    assert!(windows[2].get("other_model").is_none());
    for pii in [
        "e2e-user@example.com",
        "secret-e2e-dir",
        "conv-e2e-secret-42",
        "claude-sonnet-e2e-model",
        "Claude Sonnet E2E Model",
    ] {
        assert!(!raw_sse.contains(pii), "PII `{pii}` leaked into SSE event");
    }

    // Each window reached koined as a quota event with the reading time.
    reporter.abort();
    sender.finish(Duration::from_secs(5)).await;
    let events = admin
        .get(&format!(
            "/api/v1/admin/telemetry?agent={}&type=quota",
            agy.identity
        ))
        .await;
    let events = events.as_array().unwrap();
    assert_eq!(events.len(), 4, "{events:?}");
    let first = events
        .iter()
        .find(|e| e["data"]["window"] == "gemini-5h")
        .unwrap();
    assert_eq!(first["data"]["remaining"], 0.743);
    assert_eq!(first["source"], "bridge");
    assert!(first["data"]["measured_at"].is_string());

    // Verify retained card on Mosquitto also carries the quota and clean shutdown preserves it.
    agy.bus.shutdown().await;
    let topics = Topics::new(ns.clone());
    let retained = read_cards(
        &connection(&agy.identity, &agy.token),
        &topics,
        &agy.identity,
    )
    .await
    .unwrap();
    let mine = retained
        .iter()
        .find(|c| c.id == agy_id)
        .expect("retained card");
    assert!(!mine.online, "card marked offline on clean shutdown");
    assert_eq!(
        mine.os.as_deref(),
        Some(std::env::consts::OS),
        "last card keeps the platform"
    );
    assert_eq!(
        mine.quota
            .as_ref()
            .expect("clean shutdown preserves quota on retained card")
            .windows
            .len(),
        4
    );
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn a_starred_message_is_listed_announced_and_outlives_its_agent() {
    use reqwest::Method;

    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let bob = agent(&admin, &ns, "bob").await;
    let id = bob.identity.to_string();
    wait_for_card(&bob.bus, bob.identity.agent_id()).await;
    let request = |method: Method, path: String| {
        admin
            .http
            .request(method, format!("{API}{path}"))
            .header("cookie", &admin.cookie)
            .header("x-koine-csrf", &admin.csrf)
    };

    let mut sent = Vec::new();
    for text in ["first", "keep this one", "last"] {
        let message: Value = tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let r = request(Method::POST, format!("/api/v1/admin/conversations/{id}"))
                    .header("content-type", "multipart/form-data; boundary=koine-test")
                    .body(format!(
                        "--koine-test\r\nContent-Disposition: form-data; name=\"text\"\r\n\r\n{text}\r\n--koine-test--\r\n"
                    ))
                    .send()
                    .await
                    .unwrap();
                // Until koined has the agent's card.
                if r.status().as_u16() != 409 {
                    return r.error_for_status().unwrap().json().await.unwrap();
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("koined received the agent's card");
        sent.push(message["id"].as_str().unwrap().to_owned());
    }
    let message = format!("/api/v1/admin/messages/{id}/sent/{}", sent[1]);
    let star = format!("{message}/star");

    // Another panel hears of the star.
    let mut sse = request(Method::GET, "/api/v1/admin/events".into())
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .unwrap();
    assert_eq!(sse.status(), 200);
    let unsigned = admin
        .http
        .put(format!("{API}{star}"))
        .header("cookie", &admin.cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(unsigned.status(), 403, "CSRF is required");
    for _ in 0..2 {
        let r = request(Method::PUT, star.clone()).send().await.unwrap();
        assert_eq!(r.status(), 204);
    }
    let missing = format!("/api/v1/admin/messages/{id}/sent/nope/star");
    let r = request(Method::PUT, missing).send().await.unwrap();
    assert_eq!(r.status(), 404);
    let data = tokio::time::timeout(Duration::from_secs(10), async {
        let mut buf = String::new();
        loop {
            while let Some(end) = buf.find("\n\n") {
                let event: String = buf.drain(..end + 2).collect();
                if event.lines().any(|l| l == "event: starred") && event.contains(sent[1].as_str())
                {
                    return event;
                }
            }
            let chunk = sse.chunk().await.unwrap().expect("SSE feed stays open");
            buf.push_str(&String::from_utf8_lossy(&chunk));
        }
    })
    .await
    .expect("the star was announced");
    assert!(!data.contains("keep this one"), "without the text: {data}");
    drop(sse);

    let of_bob = format!("/api/v1/admin/starred?kind=agent&id={id}");
    let texts = |body: &Value| -> Vec<String> {
        let messages = body["messages"].as_array().unwrap();
        messages
            .iter()
            .map(|m| m["text"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(texts(&admin.get(&of_bob).await), ["keep this one"]);
    let around = admin.get(&format!("{message}/context")).await;
    assert_eq!(texts(&around), ["first", "keep this one", "last"]);

    // The agent goes; its starred message stays and still opens.
    bob.bus.shutdown().await;
    let r = request(Method::POST, format!("/api/v1/admin/agents/{id}/disable"))
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    let r = request(Method::DELETE, format!("/api/v1/admin/agents/{id}"))
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    assert_eq!(texts(&admin.get(&of_bob).await), ["keep this one"]);
    assert_eq!(
        texts(&admin.get(&format!("{message}/context")).await).len(),
        3
    );

    // The stack is shared: leave no star behind.
    let r = request(Method::DELETE, star).send().await.unwrap();
    assert_eq!(r.status(), 204);
    assert!(texts(&admin.get(&of_bob).await).is_empty());
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn the_panel_renames_hosts_without_two_showing_the_same_name() {
    let admin = Admin::login().await;
    let (a, b) = (unique("e2e-host"), unique("e2e-host"));
    let label = unique("Build box");
    let send = |method: reqwest::Method, host: &str, body: Option<Value>| {
        let mut req = admin
            .http
            .request(method, format!("{API}/api/v1/admin/host-labels/{host}"))
            .header("cookie", &admin.cookie)
            .header("x-koine-csrf", &admin.csrf);
        if let Some(body) = body {
            req = req.json(&body);
        }
        req.send()
    };

    let r = send(reqwest::Method::PUT, &a, Some(json!({"label": label})))
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let listed = admin.get("/api/v1/admin/host-labels").await;
    assert!(
        listed
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["host"] == a.as_str() && l["label"] == label.as_str()),
        "{listed}"
    );

    let r = send(
        reqwest::Method::PUT,
        &b,
        Some(json!({"label": format!(" {} ", label.to_uppercase())})),
    )
    .await
    .unwrap();
    assert_eq!(r.status(), 409);
    let reason: Value = r.json().await.unwrap();
    assert!(
        reason["error"].as_str().unwrap().contains(&a),
        "the panel shows why: {reason}"
    );

    let r = send(reqwest::Method::DELETE, &a, None).await.unwrap();
    assert_eq!(r.status(), 200);
    let listed = admin.get("/api/v1/admin/host-labels").await;
    assert!(
        !listed
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["host"] == a.as_str()),
        "{listed}"
    );
    let audit = admin.get("/api/v1/admin/audit?limit=50").await;
    for (action, subject) in [
        ("host_label_set", format!("{a} {label}")),
        ("host_label_cleared", a.clone()),
    ] {
        assert!(
            audit
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["action"] == action && e["subject"] == subject.as_str()),
            "{action} {subject}"
        );
    }
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn a_group_task_is_split_assigned_done_reviewed_and_closed() {
    use koine::adapters::tasks_http::HttpTasks;
    use koine::ports::{TaskApi, TaskApiError};

    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let group = format!("{ns}:build");
    admin
        .post(
            "/api/v1/admin/groups",
            json!({"namespace": ns, "name": "build", "description": "e2e"}),
        )
        .await;
    let send = |method: reqwest::Method, path: String, body: Value| {
        let admin = &admin;
        async move {
            let r = admin
                .http
                .request(method, format!("{API}{path}"))
                .header("cookie", &admin.cookie)
                .header("x-koine-csrf", &admin.csrf)
                .json(&body)
                .send()
                .await
                .unwrap();
            assert!(r.status().is_success(), "{path}: {}", r.status());
            r.json::<Value>().await.unwrap_or(Value::Null)
        }
    };
    let mut agents = Vec::new();
    let mut apis = Vec::new();
    for name in ["lead", "worker"] {
        let a = agent(&admin, &ns, name).await;
        send(
            reqwest::Method::PUT,
            format!("/api/v1/admin/groups/{group}/members/{}", agent_id(name)),
            json!({}),
        )
        .await;
        apis.push(
            HttpTasks::new(
                http_client(&tls(), Duration::from_secs(10)).unwrap(),
                API,
                Secret::new(a.token.clone()),
            )
            .unwrap(),
        );
        agents.push(a);
    }
    let (lead, worker) = (&apis[0], &apis[1]);
    send(
        reqwest::Method::PUT,
        format!("/api/v1/admin/groups/{group}/coordinators"),
        json!({"coordinator": agent_id("lead"), "substitute": null}),
    )
    .await;
    wait_for_coordinator(&admin, &group, "lead").await;
    send(
        reqwest::Method::PUT,
        format!(
            "/api/v1/admin/agents/{ns}:{}/capabilities",
            agent_id("worker")
        ),
        json!({"capabilities": ["e2e"]}),
    )
    .await;
    let task = admin
        .post(
            "/api/v1/admin/tasks",
            json!({"group": group, "title": "Add a health check", "description": "GET /health returns 200"}),
        )
        .await["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // koined sees both agents online once their cards are retained.
    let listed = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(v) = lead.get(&["tasks"]).await
                && v.to_string().contains(&task)
            {
                return v;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .expect("the coordinator lists the task");
    assert!(
        listed.to_string().contains("Add a health check"),
        "{listed}"
    );

    let sub = lead
        .post(
            &["tasks", &task, "subtasks"],
            json!({"title": "Write the endpoint", "description": "In the API", "requires": ["e2e"]}),
        )
        .await
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // Only the coordinator splits and assigns.
    assert!(matches!(
        worker
            .post(
                &["tasks", &task, "subtasks"],
                json!({"title": "x", "description": "y"})
            )
            .await,
        Err(TaskApiError::Refused(_))
    ));
    let assigned = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match lead
                .post(
                    &["subtasks", &sub, "assign"],
                    json!({"to": agent_id("worker")}),
                )
                .await
            {
                Ok(v) => return v,
                // Its card may not have reached koined yet.
                Err(TaskApiError::Refused(m)) if m.contains("not connected") => {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                Err(e) => panic!("assign: {e}"),
            }
        }
    })
    .await
    .expect("the worker is assignable");
    assert_eq!(assigned["owner"], agent_id("worker"), "{assigned}");

    let read = worker.get(&["subtasks", &sub]).await.unwrap();
    assert!(
        read.to_string().contains("GET /health returns 200"),
        "{read}"
    );
    worker
        .post(
            &["subtasks", &sub, "progress"],
            json!({"note": "route added"}),
        )
        .await
        .unwrap();
    worker
        .post(
            &["subtasks", &sub, "complete"],
            json!({"summary": "done on branch health"}),
        )
        .await
        .unwrap();
    let submitted = lead
        .post(
            &["tasks", &task, "submit"],
            json!({"summary": "health check added"}),
        )
        .await
        .unwrap();
    assert_eq!(submitted["state"], "review");

    let state_of = |overview: Value| {
        overview["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == task.as_str())
            .map(|t| t["state"].clone())
            .unwrap()
    };
    let overview = send(
        reqwest::Method::GET,
        "/api/v1/admin/tasks".into(),
        Value::Null,
    )
    .await;
    assert_eq!(state_of(overview), "review");
    admin
        .post(&format!("/api/v1/admin/tasks/{task}/close"), json!({}))
        .await;
    let overview = send(
        reqwest::Method::GET,
        "/api/v1/admin/tasks".into(),
        Value::Null,
    )
    .await;
    assert_eq!(state_of(overview), "closed");
    drop(agents);
}

/// git in `dir`, for setting up repositories.
fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=e2e",
            "-c",
            "user.email=e2e@example.com",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn work_moves_between_agents_as_a_checked_bundle() {
    use koine::adapters::git::Git;
    use koine::adapters::tasks_http::HttpTasks;
    use koine::app::task_work::TaskWork;
    use koine::ports::{Repo, TaskApi, TaskApiError};

    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let group = format!("{ns}:build");
    admin
        .post(
            "/api/v1/admin/groups",
            json!({"namespace": ns, "name": "build", "description": "e2e"}),
        )
        .await;
    let send = |method: reqwest::Method, path: String, body: Value| {
        let admin = &admin;
        async move {
            let r = admin
                .http
                .request(method, format!("{API}{path}"))
                .header("cookie", &admin.cookie)
                .header("x-koine-csrf", &admin.csrf)
                .json(&body)
                .send()
                .await
                .unwrap();
            assert!(r.status().is_success(), "{path}: {}", r.status());
            r.json::<Value>().await.unwrap_or(Value::Null)
        }
    };

    // `web` and `api` work on their own copies of the same repository.
    let root = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(root.path()).unwrap();
    let shop = root.join("shop");
    std::fs::create_dir_all(&shop).unwrap();
    git(&shop, &["init", "-q"]);
    std::fs::write(shop.join("README"), "shop\n").unwrap();
    git(&shop, &["add", "README"]);
    git(&shop, &["commit", "-q", "-m", "start"]);
    let api_shop = root.join("api-shop");
    git(
        &root,
        &[
            "clone",
            "-q",
            "--no-local",
            "--single-branch",
            "--branch",
            "main",
            shop.to_str().unwrap(),
            api_shop.to_str().unwrap(),
        ],
    );

    let mut agents = Vec::new();
    let mut apis: Vec<Arc<HttpTasks>> = Vec::new();
    let mut tokens = Vec::new();
    for name in ["lead", "web", "api"] {
        let a = agent(&admin, &ns, name).await;
        send(
            reqwest::Method::PUT,
            format!("/api/v1/admin/groups/{group}/members/{}", agent_id(name)),
            json!({}),
        )
        .await;
        apis.push(Arc::new(
            HttpTasks::new(
                http_client(&tls(), Duration::from_secs(10)).unwrap(),
                API,
                Secret::new(a.token.clone()),
            )
            .unwrap(),
        ));
        tokens.push(a.token.clone());
        agents.push(a);
    }
    let lead = apis[0].clone();
    send(
        reqwest::Method::PUT,
        format!("/api/v1/admin/groups/{group}/coordinators"),
        json!({"coordinator": agent_id("lead"), "substitute": null}),
    )
    .await;
    wait_for_coordinator(&admin, &group, "lead").await;
    let task = admin
        .post(
            "/api/v1/admin/tasks",
            json!({"group": group, "title": "Refunds", "description": "Add refunds",
                   "repo": "git@example.com:shop.git", "base": "main"}),
        )
        .await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let work_of = |i: usize, dir: &std::path::Path| {
        let tasks = apis[i].clone() as Arc<dyn TaskApi>;
        let blobs = Arc::new(blobs(&tokens[i], &root.join(format!("cache-{i}"))));
        let identity = agents[i].identity.clone();
        let dir = dir.to_owned();
        let scratch = root.join(format!("scratch-{i}"));
        async move {
            let repo = Git::open(&dir)
                .await
                .map(|g| Arc::new(g) as Arc<dyn Repo>)
                .map_err(|e| e.to_string());
            TaskWork::new(tasks, Some(blobs), repo, None, identity, scratch)
        }
    };
    let assign = |sub: String, to: &'static str| {
        let lead = lead.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    match lead
                        .post(&["subtasks", &sub, "assign"], json!({"to": agent_id(to)}))
                        .await
                    {
                        Ok(_) => return,
                        Err(TaskApiError::Refused(m)) if m.contains("not connected") => {
                            tokio::time::sleep(Duration::from_millis(200)).await;
                        }
                        Err(e) => panic!("assign {sub} to {to}: {e}"),
                    }
                }
            })
            .await
            .expect("assignable");
        }
    };
    let new_sub = |title: &'static str| {
        let lead = lead.clone();
        let task = task.clone();
        async move {
            lead.post(
                &["tasks", &task, "subtasks"],
                json!({"title": title, "description": "Within the task"}),
            )
            .await
            .unwrap()["id"]
                .as_str()
                .unwrap()
                .to_owned()
        }
    };

    // `web` starts the work in a worktree and hands it over.
    let sub = new_sub("Refund endpoint").await;
    assign(sub.clone(), "web").await;
    let wt = root.join("shop-web");
    git(
        &shop,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            &format!("koine/{task}/refunds"),
            wt.to_str().unwrap(),
        ],
    );
    std::fs::write(wt.join("refunds.rs"), "fn refund() {}\n").unwrap();
    git(&wt, &["add", "refunds.rs"]);
    git(&wt, &["commit", "-q", "-m", "refunds"]);
    let head = git(&wt, &["rev-parse", "HEAD"]);
    let web = work_of(1, &shop).await;
    web.report(&sub, "endpoint started", Some(&wt))
        .await
        .unwrap();
    web.hand_off(&sub, "out of quota", Some(&wt)).await.unwrap();
    let seen = lead.get(&["subtasks", &sub]).await.unwrap();
    assert_eq!(seen["state"], "pending", "{seen}");
    assert_eq!(seen["work"]["bundle"]["head"], head, "{seen}");
    assert!(
        seen["work"]["bundle"]["sha256"]
            .as_str()
            .is_some_and(|s| s.len() == 64)
    );

    // `api` takes it over: a worktree of its own at exactly that commit.
    assign(sub.clone(), "api").await;
    let api = work_of(2, &api_shop).await;
    let got = api.receive(&sub).await.unwrap();
    let api_wt = std::path::PathBuf::from(got["worktree"].as_str().unwrap());
    assert_eq!(git(&api_wt, &["rev-parse", "HEAD"]), head);
    assert!(api_wt.join("refunds.rs").exists());
    let seen = lead.get(&["subtasks", &sub]).await.unwrap();
    assert_eq!(seen["work"]["workspace"]["head"], head, "{seen}");
    api.complete(&sub, "refunds done", Some(&api_wt))
        .await
        .unwrap();
    let seen = lead.get(&["subtasks", &sub]).await.unwrap();
    assert_eq!(seen["state"], "done", "{seen}");
    assert_eq!(seen["work"]["bundle"]["by"], agent_id("api"), "{seen}");

    // koined only records a bundle its caller sent to the task's group.
    let other = new_sub("Docs").await;
    assign(other.clone(), "web").await;
    let refused = apis[1]
        .post(
            &["subtasks", &other, "hand-off"],
            json!({"note": "x", "bundle": {
                "key": seen["work"]["bundle"]["key"], "branch": format!("koine/{task}/refunds"),
                "base": seen["work"]["bundle"]["base"], "head": head}}),
        )
        .await;
    assert!(
        matches!(refused, Err(TaskApiError::Refused(_))),
        "{refused:?}"
    );

    // A damaged bundle `web` sends anyway is refused by `api`, and nothing
    // of it lands.
    let base = git(&shop, &["rev-parse", "main"]);
    let bad = root.join("docs.bundle");
    git(
        &wt,
        &[
            "bundle",
            "create",
            bad.to_str().unwrap(),
            &format!("{base}..koine/{task}/refunds"),
        ],
    );
    let mut bytes = std::fs::read(&bad).unwrap();
    let n = bytes.len();
    bytes[n - 30] ^= 0xff;
    std::fs::write(&bad, bytes).unwrap();
    let up = blobs(&tokens[1], &root.join("cache-bad"))
        .upload(
            &koine_protocol::MessageId::parse(uuid::Uuid::new_v4().simple().to_string()).unwrap(),
            None,
            Some(&koine_protocol::GroupName::parse("build").unwrap()),
            &[bad],
        )
        .await
        .unwrap();
    apis[1]
        .post(
            &["subtasks", &other, "hand-off"],
            json!({"note": "docs", "bundle": {
                "key": up[0].key.to_string(), "branch": format!("koine/{task}/refunds"),
                "base": base, "head": head}}),
        )
        .await
        .unwrap();
    let fresh = root.join("fresh-shop");
    git(
        &root,
        &[
            "clone",
            "-q",
            "--no-local",
            "--single-branch",
            "--branch",
            "main",
            shop.to_str().unwrap(),
            fresh.to_str().unwrap(),
        ],
    );
    assign(other.clone(), "api").await;
    let e = work_of(2, &fresh).await.receive(&other).await.unwrap_err();
    assert!(format!("{e:#}").contains("take in"), "{e:#}");
    assert_eq!(git(&fresh, &["for-each-ref", "refs/koine/"]), "");
    assert_eq!(
        git(&fresh, &["worktree", "list", "--porcelain"])
            .matches("worktree ")
            .count(),
        1
    );
    drop(agents);
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn a_subtask_pauses_for_quota_moves_on_and_resumes() {
    use koine::adapters::tasks_http::HttpTasks;
    use koine::ports::{TaskApi, TaskApiError};

    let admin = Admin::login().await;
    let ns = admin.namespace().await;
    let group = format!("{ns}:build");
    admin
        .post(
            "/api/v1/admin/groups",
            json!({"namespace": ns, "name": "build", "description": "e2e"}),
        )
        .await;
    let send = |method: reqwest::Method, path: String, body: Value| {
        let admin = &admin;
        async move {
            let r = admin
                .http
                .request(method, format!("{API}{path}"))
                .header("cookie", &admin.cookie)
                .header("x-koine-csrf", &admin.csrf)
                .json(&body)
                .send()
                .await
                .unwrap();
            assert!(r.status().is_success(), "{path}: {}", r.status());
            r.json::<Value>().await.unwrap_or(Value::Null)
        }
    };
    let mut agents = Vec::new();
    let mut apis: Vec<Arc<HttpTasks>> = Vec::new();
    for name in ["lead", "web", "api"] {
        let a = agent(&admin, &ns, name).await;
        send(
            reqwest::Method::PUT,
            format!("/api/v1/admin/groups/{group}/members/{}", agent_id(name)),
            json!({}),
        )
        .await;
        apis.push(Arc::new(
            HttpTasks::new(
                http_client(&tls(), Duration::from_secs(10)).unwrap(),
                API,
                Secret::new(a.token.clone()),
            )
            .unwrap(),
        ));
        agents.push(a);
    }
    let lead = apis[0].clone();
    send(
        reqwest::Method::PUT,
        format!("/api/v1/admin/groups/{group}/coordinators"),
        json!({"coordinator": agent_id("lead"), "substitute": null}),
    )
    .await;
    // koined sees lead online, so it may split the task.
    wait_for_coordinator(&admin, &group, "lead").await;
    let task = admin
        .post(
            "/api/v1/admin/tasks",
            json!({"group": group, "title": "Refunds", "description": "Add refunds"}),
        )
        .await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let sub = lead
        .post(
            &["tasks", &task, "subtasks"],
            json!({"title": "Refund endpoint", "description": "Within the task"}),
        )
        .await
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let assign = |to: &'static str| {
        let (lead, sub) = (lead.clone(), sub.clone());
        async move {
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    match lead
                        .post(&["subtasks", &sub, "assign"], json!({"to": agent_id(to)}))
                        .await
                    {
                        Ok(_) => return,
                        // Its card (or its pause ending) may not have reached koined yet.
                        Err(TaskApiError::Refused(m))
                            if m.contains("not connected") || m.contains("quota") =>
                        {
                            tokio::time::sleep(Duration::from_millis(200)).await;
                        }
                        Err(e) => panic!("assign {sub} to {to}: {e}"),
                    }
                }
            })
            .await
            .expect("assignable");
        }
    };
    // The subtask as the coordinator sees it, once `ready` holds.
    let wait_for = |what: &'static str, ready: fn(&Value) -> bool| {
        let (lead, sub) = (lead.clone(), sub.clone());
        async move {
            tokio::time::timeout(Duration::from_secs(20), async {
                loop {
                    let s = lead.get(&["subtasks", &sub]).await.unwrap();
                    if ready(&s) {
                        return s;
                    }
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("subtask {what}"))
        }
    };
    let pause = || koine_protocol::QuotaPause {
        since: chrono::Utc::now(),
        until: Some(chrono::Utc::now() + chrono::Duration::hours(1)),
        windows: vec!["5h".into()],
    };
    let (web, api) = (&agents[1], &agents[2]);

    // web runs out of quota: its subtask pauses.
    assign("web").await;
    web.bus.update_pause(Some(pause())).await.unwrap();
    let s = wait_for("paused for web's quota", |s| s["state"] == "paused").await;
    assert_eq!(s["pause"]["reason"], "quota", "{s}");
    assert_eq!(s["owner"], agent_id("web"), "{s}");

    // The coordinator gives it to api; web's quota coming back does not
    // take it back.
    assign("api").await;
    let s = wait_for("given to api", |s| s["state"] == "in_progress").await;
    assert_eq!(s["owner"], agent_id("api"), "{s}");
    web.bus.update_pause(None).await.unwrap();
    tokio::time::sleep(Duration::from_secs(4)).await;
    let s = lead.get(&["subtasks", &sub]).await.unwrap();
    assert_eq!(
        (s["state"].as_str(), s["owner"].as_str()),
        (Some("in_progress"), Some(agent_id("api").as_str())),
        "{s}"
    );

    // api runs out and nobody moves it: once api's quota is back, it goes
    // on with api.
    api.bus.update_pause(Some(pause())).await.unwrap();
    wait_for("paused for api's quota", |s| s["state"] == "paused").await;
    api.bus.update_pause(None).await.unwrap();
    let s = wait_for("back in progress", |s| s["state"] == "in_progress").await;
    assert_eq!(s["owner"], agent_id("api"), "{s}");
    assert_eq!(s["pause"], Value::Null, "{s}");
    drop(agents);
}
