//! MQTT adapter tests: URL rules and guards, plus integration tests against
//! an embedded `rumqttd` broker (optionally behind a TLS terminator or a
//! proxy that can cut connections).

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use koine_protocol::{AgentId, AgentKind, Namespace, SigningKey};
use serde_json::json;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

use super::*;
use crate::adapters::tls::tests::{Pki, tls_proxy};
use crate::adapters::tls::{client_config, install_crypto_provider};
use crate::app::intake::{Intake, VerifyMode};
use crate::ports::Verification;

// ---------------------------------------------------------------- unit tests

#[test]
fn parses_secure_urls_with_default_ports() {
    let u = BrokerUrl::parse("mqtts://bus.example.com", false).unwrap();
    assert_eq!(
        (u.scheme, u.host.as_str(), u.port),
        (Scheme::Mqtts, "bus.example.com", 8883)
    );
    let w = BrokerUrl::parse("wss://bus.example.com", false).unwrap();
    assert_eq!(
        (w.scheme, w.port, w.path.as_str()),
        (Scheme::Wss, 443, "/mqtt")
    );
    let p = BrokerUrl::parse("wss://bus.example.com:8443/custom", false).unwrap();
    assert_eq!((p.port, p.path.as_str()), (8443, "/custom"));
}

#[test]
fn plain_transports_only_to_loopback_unless_allowed() {
    for ok in [
        "mqtt://127.0.0.1",
        "mqtt://localhost:1884",
        "mqtt://[::1]",
        "ws://127.0.0.1:9001",
    ] {
        assert!(BrokerUrl::parse(ok, false).is_ok(), "{ok}");
    }
    for remote in [
        "mqtt://10.0.0.5",
        "mqtt://bus.example.com",
        "ws://bus.example.com/mqtt",
    ] {
        let err = BrokerUrl::parse(remote, false).unwrap_err();
        assert!(
            err.to_string().contains("--allow-insecure"),
            "{remote}: {err}"
        );
        assert!(BrokerUrl::parse(remote, true).is_ok(), "{remote}");
    }
    assert_eq!(
        BrokerUrl::parse("mqtt://127.0.0.1", false).unwrap().port,
        1883
    );
}

#[test]
fn rejects_other_schemes_and_url_credentials() {
    assert!(BrokerUrl::parse("http://127.0.0.1", true).is_err());
    let err = BrokerUrl::parse("mqtts://user:pw@bus.example.com", false).unwrap_err();
    assert!(err.to_string().contains("--token-file"), "{err}");
}

#[test]
fn takeover_guard_flags_only_rapid_flapping() {
    let opts = BusOptions::default();
    let short = Some(Duration::from_secs(1));
    let mut g = TakeoverGuard::new(&opts);
    assert!(!g.on_error(short));
    assert!(!g.on_error(short));
    assert!(g.on_error(short), "third short connection in a row");

    let mut down = TakeoverGuard::new(&opts);
    for _ in 0..10 {
        assert!(!down.on_error(None), "never connected is a down broker");
    }

    let mut stable = TakeoverGuard::new(&opts);
    assert!(!stable.on_error(short));
    assert!(!stable.on_error(short));
    assert!(
        !stable.on_error(Some(Duration::from_secs(60))),
        "a long connection resets"
    );
    assert!(!stable.on_error(short));
    assert!(!stable.on_error(short));
}

#[test]
fn backoff_grows_with_jitter_and_caps() {
    let opts = BusOptions::default();
    for attempt in 0..40 {
        let d = backoff(&opts, attempt);
        let nominal = (opts.reconnect_base * 2u32.pow(attempt.min(16))).min(opts.reconnect_max);
        assert!(d >= nominal / 2 && d <= nominal, "attempt {attempt}: {d:?}");
    }
    assert!(backoff(&opts, 40) <= opts.reconnect_max);
}

#[test]
fn probe_client_ids_never_equal_the_main_one() {
    let identity = AgentIdentity::parse("ns:agent").unwrap();
    let probe = probe_client_id(&identity);
    assert!(probe.starts_with("ns:agent:probe:") && probe.len() == "ns:agent:probe:".len() + 8);
    assert!(ProbeClientId::parse(&probe).is_ok());
    assert_ne!(probe, identity.to_string());
}

// ---------------------------------------------------------- broker harness

static NEXT: AtomicU64 = AtomicU64::new(0);

/// Starts an in-process `rumqttd` broker on a free loopback port.
async fn broker() -> SocketAddr {
    let port = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config: rumqttd::Config = serde_json::from_value(json!({
        "id": 0,
        "router": {
            "max_connections": 1000,
            "max_outgoing_packet_count": 200,
            "max_segment_size": 104_857_600,
            "max_segment_count": 10
        },
        "v4": { "1": {
            "name": "v4-1",
            "listen": format!("127.0.0.1:{port}"),
            "next_connection_delay_ms": 1,
            "connections": {
                "connection_timeout_ms": 60000,
                "max_payload_size": MAX_PACKET_BYTES,
                "max_inflight_count": 100,
                "dynamic_filters": true
            }
        }}
    }))
    .unwrap();
    std::thread::spawn(move || {
        let _ = rumqttd::Broker::new(config).start();
    });
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    for _ in 0..100 {
        if TcpStream::connect(addr).await.is_ok() {
            return addr;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("broker did not start");
}

fn conn(url: &str, ca: Option<&std::path::Path>) -> Connection {
    install_crypto_provider();
    Connection {
        url: BrokerUrl::parse(url, false).unwrap(),
        credentials: None,
        tls: client_config(ca).unwrap(),
    }
}

fn plain(addr: SocketAddr) -> Connection {
    conn(&format!("mqtt://127.0.0.1:{}", addr.port()), None)
}

fn card(id: &str) -> AgentCard {
    AgentCard {
        id: AgentId::parse(id).unwrap(),
        alias: None,
        namespace: Namespace::parse("t").unwrap(),
        kind: AgentKind::Generic,
        host: "h".into(),
        cwd: "/".into(),
        description: String::new(),
        online: true,
        since: chrono::Utc::now(),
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
    }
}

fn unique(prefix: &str) -> String {
    format!("{prefix}-{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

fn envelope(id: &str, from: &AgentId, to: Option<&AgentId>) -> Envelope {
    Envelope {
        id: koine_protocol::MessageId::parse(id).unwrap(),
        from: from.clone(),
        to: to.cloned(),
        group: None,
        wake: false,
        fyi: false,
        for_user: None,
        launch: None,
        text: format!("body of {id}"),
        in_reply_to: None,
        hops: 0,
        sent_at: chrono::Utc::now(),
        attachments: Vec::new(),
        signature: None,
    }
}

/// Waits until `bus` sees the card of `id` (its subscriptions are live).
async fn wait_for_card(bus: &MqttBus, id: &AgentId) {
    for _ in 0..200 {
        if bus.agents().await.iter().any(|c| &c.id == id) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("card of {id} never arrived");
}

fn fast() -> BusOptions {
    BusOptions {
        reconnect_base: Duration::from_millis(50),
        reconnect_max: Duration::from_millis(200),
        recent_connection: Duration::from_millis(300),
        max_flaps: 3,
    }
}

// ------------------------------------------------------- integration tests

#[tokio::test]
async fn two_bridges_exchange_direct_and_broadcast_messages() {
    let addr = broker().await;
    let c = plain(addr);
    let (alice_id, bob_id) = (unique("alice"), unique("bob"));
    let (alice, _alice_rx) = MqttBus::connect(&c, card(&alice_id), fast()).unwrap();
    let (bob, mut bob_rx) = MqttBus::connect(&c, card(&bob_id), fast()).unwrap();
    let (a, b) = (
        alice.identity.agent_id().clone(),
        bob.identity.agent_id().clone(),
    );
    wait_for_card(&alice, &b).await;
    wait_for_card(&bob, &a).await;

    alice.publish(&envelope("d1", &a, Some(&b))).await.unwrap();
    alice.publish(&envelope("b1", &a, None)).await.unwrap();
    let got: Vec<String> = vec![
        settle(bob_rx.recv().await.unwrap()).id.to_string(),
        settle(bob_rx.recv().await.unwrap()).id.to_string(),
    ];
    assert_eq!(got, ["d1", "b1"]);

    // read_cards and is_alive from a probe connection.
    let topics = Topics::new(Namespace::parse("t").unwrap());
    let cards = read_cards(&c, &topics, &bob.identity).await.unwrap();
    assert!(cards.iter().any(|k| k.id == a) && cards.iter().any(|k| k.id == b));
    assert!(is_alive(&c, &topics, &bob.identity).await.unwrap());
    let ghost = AgentIdentity::new(
        Namespace::parse("t").unwrap(),
        AgentId::parse("nobody").unwrap(),
    );
    assert!(!is_alive(&c, &topics, &ghost).await.unwrap());

    // Clean shutdown marks the card offline for the others.
    bob.shutdown().await;
    for _ in 0..100 {
        if alice.agents().await.iter().any(|k| k.id == b && !k.online) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("bob's offline card never arrived");
}

#[tokio::test]
async fn strict_intake_accepts_offline_messages_when_the_sender_key_arrives_late() {
    let c = plain(broker().await);
    let mut alice_card = card(&unique("alice"));
    let bob_card = card(&unique("bob"));
    let key = SigningKey::from_bytes(&[1; 32]);
    let (alice, _alice_rx) = MqttBus::connect(&c, alice_card.clone(), fast()).unwrap();
    let (bob, mut bob_rx) = MqttBus::connect(&c, bob_card.clone(), fast()).unwrap();
    wait_for_card(&alice, &bob_card.id).await;
    bob.shutdown().await;
    assert!(
        tokio::time::timeout(Duration::from_secs(5), bob_rx.recv())
            .await
            .expect("Bob disconnects before the messages are sent")
            .is_none()
    );

    let ids = ["offline-1", "offline-2", "offline-3"];
    for id in ids {
        let mut env = envelope(id, &alice_card.id, Some(&bob_card.id));
        key.sign(&mut env);
        alice.publish(&env).await.unwrap();
    }

    let (bob, mut replay) = MqttBus::connect(&c, bob_card.clone(), fast()).unwrap();
    let (in_tx, in_rx) = mpsc::channel(ids.len());
    let (out_tx, mut out_rx) = mpsc::channel(ids.len());
    let intake = Intake::new(bob_card.id, vec![], VerifyMode::Strict);
    tokio::spawn(intake.run(bob.clone(), in_rx, out_tx));
    let mut acks = Vec::new();
    for id in ids {
        let (env, ack) = tokio::time::timeout(Duration::from_secs(5), replay.recv())
            .await
            .expect("the broker replays the offline messages")
            .unwrap();
        assert_eq!(env.id.as_str(), id);
        acks.push(ack.clone());
        in_tx.send((env, ack)).await.unwrap();
    }

    // Let intake see the replay before publishing the card's key.
    assert!(
        tokio::time::timeout(Duration::from_millis(100), out_rx.recv())
            .await
            .is_err()
    );
    assert!(acks.iter().all(|ack| !ack.is_settled()));
    alice_card.public_key = Some(key.public_key());
    // Control the card's arrival through the MQTT publish handler. The test
    // broker enforces PUBACK order and can cut the socket after offline replay.
    assert!(
        bob.on_publish(
            &bob.topics.card(&alice_card.id),
            &serde_json::to_vec(&alice_card).unwrap(),
        )
        .await
        .is_none()
    );

    for id in ids {
        let message = tokio::time::timeout(Duration::from_secs(2), out_rx.recv())
            .await
            .expect("intake verifies each message once the key arrives")
            .unwrap();
        assert_eq!(message.envelope.id.as_str(), id);
        assert_eq!(message.verified, Verification::Verified);
        assert!(!message.ack.is_settled());
    }
    bob.shutdown().await;
    alice.shutdown().await;
}

#[tokio::test]
async fn oversized_messages_are_refused_before_publishing() {
    let addr = broker().await;
    let (bus, _rx) = MqttBus::connect(&plain(addr), card(&unique("big")), fast()).unwrap();
    let me = bus.identity.agent_id().clone();
    let mut env = envelope("huge", &me, None);
    env.text = "x".repeat(MAX_PACKET_BYTES);
    let err = bus.publish(&env).await.unwrap_err();
    assert!(err.to_string().contains("too large"), "{err}");
}

#[tokio::test]
async fn full_inbound_queue_applies_backpressure_without_losing_order() {
    let addr = broker().await;
    let c = plain(addr);
    let (receiver, mut rx) = MqttBus::connect(&c, card(&unique("slow")), fast()).unwrap();
    let (sender, _srx) = MqttBus::connect(&c, card(&unique("fast")), fast()).unwrap();
    let to = receiver.identity.agent_id().clone();
    let from = sender.identity.agent_id().clone();
    wait_for_card(&sender, &to).await;
    wait_for_card(&receiver, &from).await;

    let total = INBOUND_CAPACITY + 150;
    for i in 0..total {
        sender
            .publish(&envelope(&format!("m{i}"), &from, Some(&to)))
            .await
            .unwrap();
    }
    // Nobody consumed yet: the channel is full and the event loop waits.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut ids = Vec::with_capacity(total);
    while ids.len() < total {
        let env = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("messages keep flowing after the consumer resumes")
            .unwrap();
        ids.push(settle(env).id.to_string());
    }
    let expected: Vec<String> = (0..total).map(|i| format!("m{i}")).collect();
    assert_eq!(ids, expected);
    assert!(receiver.error().await.is_none());
}

/// TCP proxy whose live connections can be cut on demand.
struct CuttableProxy {
    addr: SocketAddr,
    cut: watch::Sender<u64>,
    accepted: watch::Receiver<u64>,
}

impl CuttableProxy {
    /// `kill_after`: cut every connection this long after it opens.
    async fn start(backend: SocketAddr, kill_after: Option<Duration>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (cut, cut_rx) = watch::channel(0u64);
        let (accepted_tx, accepted) = watch::channel(0u64);
        tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                accepted_tx.send_modify(|n| *n += 1);
                let mut cut_rx = cut_rx.clone();
                cut_rx.borrow_and_update();
                tokio::spawn(async move {
                    let Ok(mut upstream) = TcpStream::connect(backend).await else {
                        return;
                    };
                    let killer = async {
                        match kill_after {
                            Some(d) => tokio::time::sleep(d).await,
                            None => std::future::pending().await,
                        }
                    };
                    tokio::select! {
                        _ = tokio::io::copy_bidirectional(&mut client, &mut upstream) => {}
                        _ = cut_rx.changed() => {}
                        () = killer => {}
                    }
                });
            }
        });
        Self {
            addr,
            cut,
            accepted,
        }
    }

    fn cut_all(&self) {
        self.cut.send_modify(|n| *n += 1);
    }

    async fn wait_connections(&mut self, n: u64) {
        let ok = tokio::time::timeout(Duration::from_secs(10), self.accepted.wait_for(|c| *c >= n))
            .await;
        assert!(ok.is_ok(), "expected {n} connections");
    }
}

#[tokio::test]
async fn recovers_after_broker_drops_without_false_takeover() {
    let addr = broker().await;
    let mut proxy = CuttableProxy::start(addr, None).await;
    let via_proxy = plain(proxy.addr);
    let (bus, mut rx) = MqttBus::connect(&via_proxy, card(&unique("resilient")), fast()).unwrap();
    let me = bus.identity.agent_id().clone();
    wait_for_card(&bus, &me).await;

    // Three drops, each after the connection lived longer than the flap
    // threshold: ordinary outages, not a takeover.
    for round in 1..=3 {
        tokio::time::sleep(fast().recent_connection * 2).await;
        proxy.cut_all();
        proxy.wait_connections(round + 1).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(bus.error().await.is_none(), "{:?}", bus.error().await);

    // Subscriptions are back: a message sent now is delivered.
    let (peer, _prx) = MqttBus::connect(&plain(addr), card(&unique("peer")), fast()).unwrap();
    let peer_id = peer.identity.agent_id().clone();
    wait_for_card(&peer, &me).await;
    peer.publish(&envelope("after-outage", &peer_id, Some(&me)))
        .await
        .unwrap();
    let got = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(settle(got).id.as_str(), "after-outage");
}

#[tokio::test]
async fn rapid_flapping_is_reported_as_takeover() {
    let addr = broker().await;
    let proxy = CuttableProxy::start(addr, Some(Duration::from_millis(80))).await;
    let (bus, _rx) = MqttBus::connect(&plain(proxy.addr), card(&unique("victim")), fast()).unwrap();
    for _ in 0..200 {
        if let Some(e) = bus.error().await {
            assert!(e.contains("taken over"), "{e}");
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("takeover was never reported");
}

#[tokio::test]
async fn mqtts_verifies_ca_and_hostname() {
    let addr = broker().await;
    let pki = Pki::new();
    let tls_addr = tls_proxy(pki.server.clone(), addr).await;
    let identity = AgentIdentity::parse(&format!("t:{}", unique("tls"))).unwrap();
    let topics = Topics::new(Namespace::parse("t").unwrap());
    let port = tls_addr.port();

    let trusted = conn(&format!("mqtts://localhost:{port}"), Some(&pki.ca_file));
    read_cards(&trusted, &topics, &identity).await.unwrap();

    let untrusted = conn(&format!("mqtts://localhost:{port}"), None);
    assert!(read_cards(&untrusted, &topics, &identity).await.is_err());

    // The certificate names `localhost`, not 127.0.0.1.
    let wrong_host = conn(&format!("mqtts://127.0.0.1:{port}"), Some(&pki.ca_file));
    assert!(read_cards(&wrong_host, &topics, &identity).await.is_err());
}

#[tokio::test]
async fn update_quota_publishes_and_republishes_after_reconnect() {
    let addr = broker().await;
    let mut proxy = CuttableProxy::start(addr, None).await;
    let (bus, _rx) = MqttBus::connect(&plain(proxy.addr), card(&unique("agy")), fast()).unwrap();
    let me = bus.identity.agent_id().clone();
    proxy.wait_connections(1).await;

    let (observer, _orx) = MqttBus::connect(&plain(addr), card(&unique("obs")), fast()).unwrap();
    wait_for_card(&observer, &me).await;

    let quota = koine_protocol::AgentQuota {
        source: AgentKind::Antigravity,
        plan: Some("Google AI Pro".into()),
        measured_at: chrono::DateTime::parse_from_rfc3339("2026-12-06T10:00:00Z")
            .unwrap()
            .to_utc(),
        windows: vec![
            koine_protocol::QuotaWindow::normalized(
                "gemini-5h",
                Some("Gemini 5h"),
                0.72,
                None,
                Some(18_000),
                false,
            )
            .unwrap(),
        ],
        account: None,
    };
    bus.update_quota(Some(quota.clone())).await.unwrap();

    // Observer receives the updated card carrying quota.
    let mut seen = false;
    for _ in 0..100 {
        if observer
            .agents()
            .await
            .iter()
            .any(|c| c.id == me && c.quota.as_ref() == Some(&quota))
        {
            seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(seen, "updated quota card never arrived");

    // After a network drop and reconnect, on_connect republishes the current card with quota.
    tokio::time::sleep(fast().recent_connection * 2).await;
    proxy.cut_all();
    proxy.wait_connections(2).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let topics = Topics::new(Namespace::parse("t").unwrap());
    let cards = read_cards(&plain(addr), &topics, &observer.identity)
        .await
        .unwrap();
    let retained = cards.iter().find(|c| c.id == me).expect("retained card");
    assert!(retained.online);
    assert_eq!(retained.quota.as_ref(), Some(&quota));
}

/// More cards than the test broker hands a new subscription
/// (`max_inflight_count` 100).
const MANY_CARDS: usize = 150;

/// Publishes `messages` retained, as other bridges and koined would, and
/// waits until the broker acknowledged them all.
async fn retain(addr: SocketAddr, messages: Vec<(String, Vec<u8>)>) {
    let opts = plain(addr).options(unique("seed"), true);
    let (client, mut eventloop) = AsyncClient::new(opts, 16);
    let total = messages.len();
    tokio::spawn(async move {
        for (topic, payload) in messages {
            client
                .publish(topic, QoS::AtLeastOnce, true, payload)
                .await
                .unwrap();
        }
    });
    let mut acked = 0;
    while acked < total {
        if let Event::Incoming(Packet::PubAck(_)) = eventloop.poll().await.unwrap() {
            acked += 1;
        }
    }
}

/// `MANY_CARDS` retained cards in namespace `t`, and the roster koined
/// would publish for them and the agents in `also`.
async fn many_cards(addr: SocketAddr, also: &[&str]) -> (String, Vec<u8>) {
    let topics = Topics::new(Namespace::parse("t").unwrap());
    let cards: Vec<AgentCard> = (0..MANY_CARDS).map(|i| card(&format!("a{i:03}"))).collect();
    let messages = cards
        .iter()
        .map(|c| (topics.card(&c.id), serde_json::to_vec(c).unwrap()))
        .collect();
    retain(addr, messages).await;
    let roster = Roster::new(
        cards
            .iter()
            .map(|c| c.id.clone())
            .chain(also.iter().map(|id| AgentId::parse(*id).unwrap())),
    );
    (topics.roster(), serde_json::to_vec(&roster).unwrap())
}

#[tokio::test]
async fn read_cards_gets_every_card_the_roster_lists_when_the_broker_drops_some() {
    let addr = broker().await;
    let roster = many_cards(addr, &[]).await;
    let topics = Topics::new(Namespace::parse("t").unwrap());
    let reader = card("reader").identity();

    // Without a roster the wildcard read is all there is: the broker cuts it.
    let wildcard = read_cards(&plain(addr), &topics, &reader).await.unwrap();
    assert!(
        wildcard.len() < MANY_CARDS,
        "the test broker must drop part of the burst ({} of {MANY_CARDS})",
        wildcard.len()
    );

    retain(addr, vec![roster]).await;
    let cards = read_cards(&plain(addr), &topics, &reader).await.unwrap();
    assert_eq!(cards.len(), MANY_CARDS);
}

#[tokio::test]
async fn exact_reads_end_once_every_card_came() {
    let addr = broker().await;
    let roster = many_cards(addr, &[]).await;
    retain(addr, vec![roster]).await;
    let topics = Topics::new(Namespace::parse("t").unwrap());
    let started = tokio::time::Instant::now();
    let cards = read_roster_cards(&plain(addr), &topics, &card("reader").identity())
        .await
        .unwrap();
    assert_eq!(cards.len(), MANY_CARDS);
    // The roster and three batches, none waiting for quiet.
    assert!(
        started.elapsed() < READ_CARDS_QUIET,
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn a_bridge_fetches_the_cards_its_subscription_missed() {
    let addr = broker().await;
    // koined lists every enabled agent, this one included.
    let roster = many_cards(addr, &["watcher"]).await;
    retain(addr, vec![roster]).await;
    let (bus, _rx) = MqttBus::connect(&plain(addr), card("watcher"), fast()).unwrap();
    let want = MANY_CARDS + 1;
    let mut seen = 0;
    for _ in 0..250 {
        seen = bus.agents().await.len();
        if seen == want {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(seen, want);
}

/// Acknowledges a received message, as the inbox does once delivered.
fn settle((env, ack): crate::ports::Received) -> Envelope {
    ack.settle();
    env
}

#[test]
fn retained_cards_fill_gaps_and_replace_older_copies_only() {
    let ns = Namespace::parse("t").unwrap();
    let at = |card: AgentCard, minutes: i64| AgentCard {
        since: chrono::DateTime::UNIX_EPOCH + chrono::Duration::minutes(minutes),
        ..card
    };
    let mut cards: BTreeMap<AgentId, AgentCard> = [
        at(card("stale"), 1),
        at(card("fresh"), 5),
        at(card("busy"), 1),
        // The last will of a start whose card is online again.
        AgentCard {
            online: false,
            ..at(card("will"), 4)
        },
        at(card("same"), 4),
    ]
    .into_iter()
    .map(|c| (c.id.clone(), c))
    .collect();
    let elsewhere = AgentCard {
        namespace: Namespace::parse("other").unwrap(),
        ..at(card("far"), 9)
    };
    let fetched = vec![
        at(card("stale"), 2),
        at(card("fresh"), 3),
        at(card("busy"), 9),
        at(card("new"), 1),
        at(card("will"), 4),
        at(card("same"), 4),
        elsewhere,
    ];
    let touched = HashSet::from([AgentId::parse("busy").unwrap()]);
    let merged = merge_retained(&mut cards, fetched, &touched, &ns);
    assert_eq!(
        merged,
        Merged {
            added: 1,
            refreshed: 2
        }
    );
    assert!(
        cards[&AgentId::parse("will").unwrap()].online,
        "on a tie the retained copy wins"
    );
    let minute = |id: &str| {
        (cards[&AgentId::parse(id).unwrap()].since - chrono::DateTime::UNIX_EPOCH).num_minutes()
    };
    assert_eq!(minute("stale"), 2, "an older copy is replaced");
    assert_eq!(minute("fresh"), 5, "a newer copy is kept");
    assert_eq!(
        minute("busy"),
        1,
        "a card changed during the read is left alone"
    );
    assert_eq!(minute("new"), 1);
    assert!(!cards.contains_key(&AgentId::parse("far").unwrap()));
}

#[tokio::test]
async fn a_bridge_lists_its_own_card_as_it_publishes_it() {
    let addr = broker().await;
    // What a full queue left in the cache: this agent's old last will.
    let stale = AgentCard {
        online: false,
        version: "0.3.5".into(),
        ..card("me")
    };
    let current = AgentCard {
        version: "0.13.1".into(),
        ..card("me")
    };
    let (bus, _rx) =
        MqttBus::connect_with_cards(&plain(addr), current, fast(), vec![stale]).unwrap();
    let me = bus
        .agents()
        .await
        .into_iter()
        .find(|c| c.id.as_str() == "me")
        .unwrap();
    assert!(me.online);
    assert_eq!(me.version, "0.13.1");
}

/// Card updates from several tasks at once (the quota reading and the quota
/// pause change together on a resume) reach the broker in the order their
/// copies were taken: a later publish never carries an older card.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_card_updates_are_published_in_the_order_they_were_made() {
    let addr = broker().await;
    let (bus, _rx) = MqttBus::connect(&plain(addr), card(&unique("agy")), fast()).unwrap();
    let me = bus.identity.agent_id().clone();
    let topics = Topics::new(Namespace::parse("t").unwrap());

    // A plain subscriber records every copy of the card, in arrival order.
    let (client, mut eventloop) = AsyncClient::new(plain(addr).options(unique("rec"), true), 64);
    client
        .subscribe(topics.card(&me), QoS::AtLeastOnce)
        .await
        .unwrap();
    // Subscribed before anything is published: the retained copy comes
    // first, then the live ones in order.
    while !matches!(
        eventloop.poll().await.unwrap(),
        Event::Incoming(Packet::SubAck(_))
    ) {}
    wait_for_card(&bus, &me).await;
    let (tx, mut copies) = mpsc::unbounded_channel::<AgentCard>();
    tokio::spawn(async move {
        while let Ok(event) = eventloop.poll().await {
            if let Event::Incoming(Packet::Publish(p)) = event
                && let Ok(card) = serde_json::from_slice::<AgentCard>(&p.payload)
            {
                let _ = tx.send(card);
            }
        }
    });
    let pause = |n: i64| koine_protocol::QuotaPause {
        since: chrono::DateTime::UNIX_EPOCH + chrono::Duration::seconds(n),
        until: None,
        windows: vec!["5h".into()],
    };
    bus.update_pause(Some(pause(0))).await.unwrap();
    while copies.recv().await.unwrap().quota_pause.is_none() {}

    const ROUNDS: i64 = 300;
    for n in 1..=ROUNDS {
        let (a, b) = tokio::join!(
            tokio::spawn({
                let bus = bus.clone();
                async move { bus.update_pause(Some(pause(n))).await }
            }),
            tokio::spawn({
                let bus = bus.clone();
                async move {
                    bus.update_card(|c| c.description = format!("round {n}"))
                        .await
                }
            }),
        );
        a.unwrap().unwrap();
        b.unwrap().unwrap();
    }
    // Every copy up to the final card is newer than the one before.
    let done = |c: &AgentCard| {
        c.quota_pause == Some(pause(ROUNDS)) && c.description == format!("round {ROUNDS}")
    };
    let mut last: Option<AgentCard> = None;
    while !last.as_ref().is_some_and(done) {
        let card = tokio::time::timeout(Duration::from_secs(10), copies.recv())
            .await
            .expect("the final card arrives")
            .unwrap();
        if let Some(prev) = &last {
            assert!(
                card.since >= prev.since,
                "an older copy of the card was published after a newer one: {:?} after {:?}",
                card.since,
                prev.since
            );
        }
        last = Some(card);
    }
}

/// A new alias goes out on the card at once. The last will is fixed at
/// CONNECT: a bridge that dies on that connection leaves the old alias, and
/// its next start takes the saved one; after a reconnection the last will
/// carries the new one.
#[tokio::test]
async fn a_changed_alias_survives_a_crash_and_reaches_the_next_last_will() {
    use crate::adapters::alias_file::{AliasFile, starting_alias};
    use crate::ports::AliasStore as _;

    let addr = broker().await;
    let mut proxy = CuttableProxy::start(addr, None).await;
    let alias = |text: &str| Alias::parse(text).unwrap();
    let mine = AgentCard {
        alias: Some(alias("faro")),
        ..card(&unique("renamed"))
    };
    let (bus, _rx) = MqttBus::connect(&plain(proxy.addr), mine, fast()).unwrap();
    let me = bus.identity.clone();
    let (peer, _prx) = MqttBus::connect(&plain(addr), card(&unique("peer")), fast()).unwrap();
    let mut seen = peer.cards.subscribe();
    let mut wait = async |online: bool, name: &str| {
        let shown = seen.wait_for(|cards| {
            cards
                .get(me.agent_id())
                .is_some_and(|c| c.online == online && c.alias == Some(alias(name)))
        });
        let shown = tokio::time::timeout(Duration::from_secs(10), shown).await;
        assert!(shown.is_ok(), "no card with online={online} alias={name}");
        shown
            .unwrap()
            .unwrap()
            .values()
            .cloned()
            .collect::<Vec<_>>()
    };
    wait(true, "faro").await;

    let dir = tempfile::tempdir().unwrap();
    let file = AliasFile::new(dir.path(), &me, None);
    bus.set_alias(alias("payments")).await.unwrap();
    file.save(&alias("payments")).unwrap();
    assert_eq!(bus.alias(), alias("payments"));
    wait(true, "payments").await;

    tokio::time::sleep(fast().recent_connection * 2).await;
    proxy.cut_all();
    let left = wait(false, "faro").await;
    assert_eq!(starting_alias(&me, None, None, &left), alias("faro"));
    assert_eq!(
        starting_alias(&me, None, Some(&file), &left),
        alias("payments")
    );

    // This bridge did not die: it is back with its alias, also in the will.
    proxy.wait_connections(2).await;
    wait(true, "payments").await;
    tokio::time::sleep(fast().recent_connection * 2).await;
    proxy.cut_all();
    wait(false, "payments").await;
}

/// Two agents that take the same alias at once both keep it, shown as a
/// conflict; nobody loses its card.
#[tokio::test]
async fn an_alias_taken_twice_at_once_is_only_a_conflict() {
    let addr = broker().await;
    let (a, _ra) = MqttBus::connect(&plain(addr), card(&unique("twin")), fast()).unwrap();
    let (b, _rb) = MqttBus::connect(&plain(addr), card(&unique("twin")), fast()).unwrap();
    let same = Alias::parse("same").unwrap();
    let (x, y) = tokio::join!(a.set_alias(same.clone()), b.set_alias(same.clone()));
    x.unwrap();
    y.unwrap();
    for _ in 0..200 {
        let cards = a.read_agents().await.unwrap();
        let conflicts = koine_protocol::alias::conflicts(&cards);
        if conflicts.contains_key(a.identity.agent_id())
            && conflicts.contains_key(b.identity.agent_id())
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the conflict never showed");
}
