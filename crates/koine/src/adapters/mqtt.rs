//! MQTT adapter: implements [`BusPort`] over `rumqttc` (MQTT 3.1.1).
//!
//! Transports: `mqtts://` (TLS, default port 8883), `wss://` (MQTT over TLS
//! WebSocket, default port 443, default path `/mqtt`), and the plain
//! `mqtt://` / `ws://` only towards loopback unless `--allow-insecure`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use async_trait::async_trait;
use koine_protocol::{
    AgentCard, AgentId, AgentIdentity, AgentQuota, Alias, Envelope, Namespace, ProbeClientId,
    Roster, Topic, Topics,
};
use rumqttc::{
    AsyncClient, Event, EventLoop, LastWill, MqttOptions, Outgoing, Packet, Publish, QoS,
    SubscribeFilter, TlsConfiguration, Transport,
};
use tokio::sync::{Mutex, mpsc, oneshot, watch};

use super::secrets::Secret;
use crate::ports::{Ack, BusPort, Received};

/// Largest MQTT packet, both directions.
pub const MAX_PACKET_BYTES: usize = koine_protocol::envelope::MAX_PACKET_BYTES;
/// How long `publish` waits for the PUBACK.
pub const ACK_TIMEOUT: Duration = Duration::from_secs(10);
/// MQTT keep-alive.
pub const KEEP_ALIVE: Duration = Duration::from_secs(20);
/// How long to wait for the broker's first answer when reading cards.
pub const READ_CARDS_TIMEOUT: Duration = Duration::from_secs(5);
/// Retained cards arrive after the SUBACK with no end marker: stop after
/// this long without a new one.
pub const READ_CARDS_QUIET: Duration = Duration::from_millis(500);
/// After a (re)connection, the retained cards stop arriving after this
/// long without one; then the bridge fetches those the broker dropped.
pub const CARDS_BURST_QUIET: Duration = Duration::from_secs(1);
/// How long the liveness probe waits for an answer.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
/// Capacity of the channel between the MQTT event loop and the inbox. When
/// it is full the event loop waits, so the broker holds the backlog.
pub const INBOUND_CAPACITY: usize = 256;

/// Transport of a broker URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    /// Plain TCP (loopback or `--allow-insecure` only).
    Mqtt,
    /// TLS.
    Mqtts,
    /// Plain WebSocket (loopback or `--allow-insecure` only).
    Ws,
    /// TLS WebSocket.
    Wss,
}

/// A parsed broker URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerUrl {
    /// Transport.
    pub scheme: Scheme,
    /// Host name or IP.
    pub host: String,
    /// Port.
    pub port: u16,
    /// WebSocket path (`/mqtt` by default).
    pub path: String,
}

/// Whether `host` is `localhost` or a loopback address.
pub fn is_loopback(host: &str) -> bool {
    host == "localhost"
        || host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

impl BrokerUrl {
    /// Parses `url`. Plain transports towards a non-loopback host are refused
    /// unless `allow_insecure`.
    pub fn parse(url: &str, allow_insecure: bool) -> anyhow::Result<Self> {
        let parsed =
            reqwest::Url::parse(url).with_context(|| format!("invalid broker URL {url}"))?;
        let (scheme, default_port) = match parsed.scheme() {
            "mqtt" => (Scheme::Mqtt, 1883),
            "mqtts" => (Scheme::Mqtts, 8883),
            "ws" => (Scheme::Ws, 80),
            "wss" => (Scheme::Wss, 443),
            other => bail!(
                "unsupported broker scheme `{other}` (use mqtts://, wss://, or mqtt:// on loopback)"
            ),
        };
        if !parsed.username().is_empty() || parsed.password().is_some() {
            bail!("put no credentials in the broker URL; use --token-file");
        }
        let host = parsed
            .host_str()
            .context("broker URL has no host")?
            .to_owned();
        if matches!(scheme, Scheme::Mqtt | Scheme::Ws) && !allow_insecure && !is_loopback(&host) {
            bail!(
                "refusing unencrypted {} to {host}: use mqtts:// or wss://, or pass --allow-insecure",
                parsed.scheme()
            );
        }
        let path = match parsed.path() {
            "" | "/" => "/mqtt".to_owned(),
            p => p.to_owned(),
        };
        Ok(Self {
            scheme,
            host,
            port: parsed.port().unwrap_or(default_port),
            path,
        })
    }

    fn uses_tls(&self) -> bool {
        matches!(self.scheme, Scheme::Mqtts | Scheme::Wss)
    }
}

/// Everything needed to open a connection to the broker.
#[derive(Clone)]
pub struct Connection {
    /// Where the broker is.
    pub url: BrokerUrl,
    /// MQTT username and password (`<ns>:<agent_id>` and the agent token).
    pub credentials: Option<(String, Secret)>,
    /// TLS client config for `mqtts://` and `wss://`.
    pub tls: Arc<rustls::ClientConfig>,
}

impl Connection {
    fn options(&self, client_id: String, clean_session: bool) -> MqttOptions {
        let mut opts = match self.url.scheme {
            Scheme::Mqtt | Scheme::Mqtts => {
                MqttOptions::new(client_id, self.url.host.clone(), self.url.port)
            }
            Scheme::Ws | Scheme::Wss => {
                let proto = if self.url.uses_tls() { "wss" } else { "ws" };
                let host = if self.url.host.contains(':') {
                    format!("[{}]", self.url.host)
                } else {
                    self.url.host.clone()
                };
                let url = format!("{proto}://{host}:{}{}", self.url.port, self.url.path);
                MqttOptions::new(client_id, url, self.url.port)
            }
        };
        let tls = || TlsConfiguration::Rustls(self.tls.clone());
        match self.url.scheme {
            Scheme::Mqtt => {}
            Scheme::Mqtts => {
                opts.set_transport(Transport::tls_with_config(tls()));
            }
            Scheme::Ws => {
                opts.set_transport(Transport::Ws);
            }
            Scheme::Wss => {
                opts.set_transport(Transport::wss_with_config(tls()));
            }
        }
        opts.set_keep_alive(KEEP_ALIVE);
        opts.set_clean_session(clean_session);
        opts.set_max_packet_size(MAX_PACKET_BYTES, MAX_PACKET_BYTES);
        if let Some((user, password)) = &self.credentials {
            opts.set_credentials(user.clone(), password.expose().to_owned());
        }
        opts
    }
}

/// Reconnection and takeover detection settings.
#[derive(Debug, Clone, Copy)]
pub struct BusOptions {
    /// First reconnection delay.
    pub reconnect_base: Duration,
    /// Largest reconnection delay.
    pub reconnect_max: Duration,
    /// A connection that drops sooner than this counts as a flap.
    pub recent_connection: Duration,
    /// Consecutive flaps that mean another bridge took the id.
    pub max_flaps: u32,
}

impl Default for BusOptions {
    fn default() -> Self {
        Self {
            reconnect_base: Duration::from_secs(2),
            reconnect_max: Duration::from_secs(30),
            recent_connection: Duration::from_secs(5),
            max_flaps: 3,
        }
    }
}

/// Detects another bridge stealing the id. MQTT 3.1.1 disconnects carry no
/// reason, so being kicked by a duplicate looks like a network drop; the
/// tell is flapping: several connections in a row that die right away.
#[derive(Debug)]
pub struct TakeoverGuard {
    flaps: u32,
    recent: Duration,
    max: u32,
}

impl TakeoverGuard {
    /// Guard with the thresholds of `opts`.
    pub fn new(opts: &BusOptions) -> Self {
        Self {
            flaps: 0,
            recent: opts.recent_connection,
            max: opts.max_flaps,
        }
    }

    /// `since_connect` is how long the last connection lived (`None` if it
    /// never connected). True when the id looks taken over.
    pub fn on_error(&mut self, since_connect: Option<Duration>) -> bool {
        match since_connect {
            None => {}
            Some(d) if d < self.recent => self.flaps += 1,
            Some(_) => self.flaps = 0,
        }
        self.flaps >= self.max
    }
}

/// Exponential backoff with jitter: `base * 2^attempt`, capped, then a
/// random 50–100 % of it.
fn backoff(opts: &BusOptions, attempt: u32) -> Duration {
    let exp = opts
        .reconnect_base
        .saturating_mul(1u32 << attempt.min(16))
        .min(opts.reconnect_max);
    let jitter = f64::from(uuid::Uuid::new_v4().as_bytes()[0]) / 255.0;
    exp.mul_f64(0.5 + jitter / 2.0)
}

fn probe_client_id(identity: &AgentIdentity) -> String {
    let bytes = uuid::Uuid::new_v4().into_bytes();
    let nonce = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    ProbeClientId::new(identity.clone(), nonce).to_string()
}

async fn close(client: &AsyncClient, eventloop: &mut EventLoop) {
    let _ = client.disconnect().await;
    // Drive the loop until DISCONNECT is written; bounded courtesy.
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        while let Ok(ev) = eventloop.poll().await {
            if matches!(ev, Event::Outgoing(Outgoing::Disconnect)) {
                break;
            }
        }
    })
    .await;
}

/// Subscribes `filters` in one SUBSCRIBE and hands `on` every message until
/// none has come for [`READ_CARDS_QUIET`] after the SUBACK. Retained
/// messages come right after it, with no end marker; but an exact topic
/// holds at most one, so when every filter is exact the read ends as soon
/// as each has sent one.
async fn read_retained(
    client: &AsyncClient,
    eventloop: &mut EventLoop,
    filters: Vec<String>,
    mut on: impl FnMut(&Publish),
) -> anyhow::Result<()> {
    let mut pending: Option<HashSet<String>> = filters
        .iter()
        .all(|f| !f.contains(['+', '#']))
        .then(|| filters.iter().cloned().collect());
    client
        .subscribe_many(
            filters
                .into_iter()
                .map(|f| SubscribeFilter::new(f, QoS::AtLeastOnce)),
        )
        .await
        .context("subscribe failed")?;
    let mut wait = READ_CARDS_TIMEOUT;
    let mut subscribed = false;
    loop {
        if subscribed && pending.as_ref().is_some_and(HashSet::is_empty) {
            return Ok(());
        }
        match tokio::time::timeout(wait, eventloop.poll()).await {
            Err(_) if subscribed => return Ok(()),
            Err(_) => bail!(
                "broker did not answer within {}s",
                READ_CARDS_TIMEOUT.as_secs()
            ),
            Ok(Err(e)) => return Err(e).context("broker connection failed"),
            Ok(Ok(Event::Incoming(Packet::SubAck(_)))) => {
                subscribed = true;
                wait = READ_CARDS_QUIET;
            }
            Ok(Ok(Event::Incoming(Packet::Publish(p)))) => {
                if let Some(pending) = &mut pending {
                    pending.remove(p.topic.as_str());
                }
                on(&p);
            }
            Ok(Ok(_)) => {}
        }
    }
}

/// The card in `p`, if it is a well-formed card on its owner's topic.
fn retained_card(topics: &Topics, p: &Publish) -> Option<AgentCard> {
    match topics.parse(&p.topic) {
        Some(Topic::Card(owner)) => serde_json::from_slice::<AgentCard>(&p.payload)
            .ok()
            .filter(|card| card.id == owner),
        _ => None,
    }
}

/// The roster in `p`, if `p` is the namespace's roster.
fn retained_roster(topics: &Topics, p: &Publish) -> Option<Roster> {
    match topics.parse(&p.topic) {
        Some(Topic::Roster) => serde_json::from_slice(&p.payload).ok(),
        _ => None,
    }
}

/// Reads the cards of `ids` by their exact topics,
/// [`koine_protocol::roster::CARDS_PER_READ`] at a time, so the broker
/// never has more to queue than fits, into `cards`. Returns how many came
/// only as retained copies: a card published meanwhile comes live first
/// through any wildcard subscription still open.
async fn read_exact_cards(
    client: &AsyncClient,
    eventloop: &mut EventLoop,
    topics: &Topics,
    ids: &[&AgentId],
    cards: &mut BTreeMap<AgentId, AgentCard>,
) -> anyhow::Result<usize> {
    let mut missed = 0;
    for batch in ids.chunks(koine_protocol::roster::CARDS_PER_READ) {
        let filters = batch.iter().map(|id| topics.card(id)).collect();
        read_retained(client, eventloop, filters, |p| {
            if let Some(card) = retained_card(topics, p) {
                if !p.retain {
                    cards.insert(card.id.clone(), card);
                } else if let std::collections::btree_map::Entry::Vacant(e) =
                    cards.entry(card.id.clone())
                {
                    e.insert(card);
                    missed += 1;
                }
            }
        })
        .await?;
    }
    Ok(missed)
}

/// What [`merge_retained`] changed.
#[derive(Debug, Default, PartialEq, Eq)]
struct Merged {
    /// Cards the cache lacked.
    added: usize,
    /// Cards the cache held in an older copy.
    refreshed: usize,
}

/// Adds the retained cards `cards` lacks and replaces those it holds in an
/// older copy. The retained copy is the broker's latest: it wins unless the
/// held one is newer (`since` later), so it also settles two copies of the
/// same start, such as a card and its last will. Leaves alone the cards
/// `touched` (changed on the live connection during the read) and other
/// namespaces.
fn merge_retained(
    cards: &mut BTreeMap<AgentId, AgentCard>,
    fetched: Vec<AgentCard>,
    touched: &HashSet<AgentId>,
    namespace: &Namespace,
) -> Merged {
    let mut merged = Merged::default();
    for card in fetched {
        if &card.namespace != namespace || touched.contains(&card.id) {
            continue;
        }
        match cards.get(&card.id) {
            None => merged.added += 1,
            Some(held) if held.since <= card.since && *held != card => merged.refreshed += 1,
            Some(_) => continue,
        }
        cards.insert(card.id.clone(), card);
    }
    merged
}

fn report_missed(identity: &AgentIdentity, missed: usize) {
    if missed > 0 {
        tracing::warn!(
            id = %identity,
            missed,
            "the broker dropped retained cards from the namespace read (its queue was full); \
             fetched them one by one"
        );
    }
}

/// Reads the cards retained in the namespace over a short-lived probe
/// connection (clean session, no last will).
///
/// A broker hands a new subscription only the retained messages that fit
/// the subscriber's queue. The namespace's roster, subscribed first so it
/// fits, says which cards to expect; those the wildcard missed are read by
/// their exact topics on the same connection.
pub async fn read_cards(
    conn: &Connection,
    topics: &Topics,
    identity: &AgentIdentity,
) -> anyhow::Result<Vec<AgentCard>> {
    let (client, mut eventloop) =
        AsyncClient::new(conn.options(probe_client_id(identity), true), 16);
    let mut cards = BTreeMap::new();
    let mut roster = None;
    read_retained(
        &client,
        &mut eventloop,
        vec![topics.roster(), topics.all_cards()],
        |p| {
            if let Some(card) = retained_card(topics, p) {
                cards.insert(card.id.clone(), card);
            } else if let Some(r) = retained_roster(topics, p) {
                roster = Some(r);
            }
        },
    )
    .await?;
    if let Some(roster) = roster {
        let seen: BTreeSet<&AgentId> = cards.keys().collect();
        let missing: Vec<AgentId> = roster.missing(&seen).into_iter().cloned().collect();
        let missing: Vec<&AgentId> = missing.iter().collect();
        let missed =
            read_exact_cards(&client, &mut eventloop, topics, &missing, &mut cards).await?;
        report_missed(identity, missed);
    }
    close(&client, &mut eventloop).await;
    Ok(cards.into_values().collect())
}

/// Reads, over a short-lived probe connection, the retained card of every
/// agent the namespace's roster lists. Nothing without a roster.
async fn read_roster_cards(
    conn: &Connection,
    topics: &Topics,
    identity: &AgentIdentity,
) -> anyhow::Result<Vec<AgentCard>> {
    let (client, mut eventloop) =
        AsyncClient::new(conn.options(probe_client_id(identity), true), 16);
    let mut roster = None;
    read_retained(&client, &mut eventloop, vec![topics.roster()], |p| {
        if let Some(r) = retained_roster(topics, p) {
            roster = Some(r);
        }
    })
    .await?;
    let mut cards = BTreeMap::new();
    if let Some(roster) = roster {
        let all: Vec<&AgentId> = roster.agents.iter().collect();
        read_exact_cards(&client, &mut eventloop, topics, &all, &mut cards).await?;
    }
    close(&client, &mut eventloop).await;
    Ok(cards.into_values().collect())
}

/// Asks the live owner of `identity` to echo a nonce. `Ok(false)` means an
/// online card is a ghost (dead bridge whose last will has not fired yet).
pub async fn is_alive(
    conn: &Connection,
    topics: &Topics,
    identity: &AgentIdentity,
) -> anyhow::Result<bool> {
    let id = identity.agent_id();
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let (client, mut eventloop) =
        AsyncClient::new(conn.options(probe_client_id(identity), true), 16);
    client
        .subscribe(topics.probe_ack(id), QoS::AtLeastOnce)
        .await
        .context("subscribe failed")?;
    client
        .publish(topics.probe(id), QoS::AtLeastOnce, false, nonce.clone())
        .await
        .context("probe publish failed")?;
    let deadline = tokio::time::Instant::now() + PROBE_TIMEOUT;
    let mut answered = false;
    while let Ok(polled) = tokio::time::timeout_at(deadline, eventloop.poll()).await {
        match polled.context("probe connection failed")? {
            Event::Incoming(Packet::Publish(p))
                if p.topic == topics.probe_ack(id) && p.payload.as_ref() == nonce.as_bytes() =>
            {
                answered = true;
                break;
            }
            _ => {}
        }
    }
    close(&client, &mut eventloop).await;
    Ok(answered)
}

/// Matches QoS 1 publishes with their PUBACK: each publish queues a slot in
/// call order, the event loop binds it to the packet id when the packet goes
/// out and resolves it on PUBACK.
#[derive(Default)]
struct Acks {
    queued: VecDeque<Option<oneshot::Sender<()>>>,
    inflight: HashMap<u16, Option<oneshot::Sender<()>>>,
}

/// The last will that marks `card` offline.
fn last_will(topics: &Topics, card: AgentCard) -> anyhow::Result<LastWill> {
    let offline = AgentCard {
        online: false,
        ..card
    };
    Ok(LastWill::new(
        topics.card(&offline.id),
        serde_json::to_vec(&offline)?,
        QoS::AtLeastOnce,
        true,
    ))
}

/// Bus connection over MQTT.
pub struct MqttBus {
    client: AsyncClient,
    /// For the probe connections that fetch the cards a (re)subscription
    /// missed.
    conn: Connection,
    /// When the last card arrived on the main connection.
    last_card: std::sync::Mutex<tokio::time::Instant>,
    /// Cards changed or removed while missing ones are fetched: the fetched
    /// copy would be older. `None` when no fetch runs.
    touched: std::sync::Mutex<Option<HashSet<AgentId>>>,
    /// One fetch at a time.
    filling: Mutex<()>,
    identity: AgentIdentity,
    topics: Topics,
    /// The card this bridge publishes; a launcher updates it as its
    /// sessions change.
    card: std::sync::Mutex<AgentCard>,
    cards: watch::Sender<BTreeMap<AgentId, AgentCard>>,
    groups: Mutex<koine_protocol::Groups>,
    /// Whether the groups were received at least once.
    groups_seen: tokio::sync::watch::Sender<bool>,
    /// Set to `true` once the MQTT event loop has exited (e.g. after sending DISCONNECT).
    closed: tokio::sync::watch::Sender<bool>,
    acks: std::sync::Mutex<Acks>,
    publish_lock: Mutex<()>,
    error: Mutex<Option<String>>,
}

impl MqttBus {
    /// Connects with a persistent session and a last will marking the card
    /// offline, and spawns the event loop. Inbound envelopes go to the
    /// returned receiver.
    pub fn connect(
        conn: &Connection,
        card: AgentCard,
        opts: BusOptions,
    ) -> anyhow::Result<(Arc<Self>, mpsc::Receiver<Received>)> {
        Self::connect_with_cards(conn, card, opts, Vec::new())
    }

    /// Connects with the retained cards read before opening the persistent
    /// session. Their keys are available even if a full inflight window
    /// delays card updates on the main connection.
    pub fn connect_with_cards(
        conn: &Connection,
        card: AgentCard,
        opts: BusOptions,
        known: Vec<AgentCard>,
    ) -> anyhow::Result<(Arc<Self>, mpsc::Receiver<Received>)> {
        let identity = card.identity();
        let cards = known
            .into_iter()
            .filter(|card| &card.namespace == identity.namespace())
            .map(|card| (card.id.clone(), card))
            .collect();
        let topics = Topics::new(identity.namespace().clone());
        let mut mqtt = conn.options(identity.to_string(), false);
        // The inbox controls acknowledgement. The broker retains unsettled
        // messages in the persistent session for redelivery.
        mqtt.set_manual_acks(true);
        mqtt.set_last_will(last_will(&topics, card.clone())?);
        let (client, eventloop) = AsyncClient::new(mqtt, 64);
        let bus = Arc::new(Self {
            client,
            conn: conn.clone(),
            last_card: std::sync::Mutex::new(tokio::time::Instant::now()),
            touched: std::sync::Mutex::default(),
            filling: Mutex::default(),
            identity,
            topics,
            card: std::sync::Mutex::new(card),
            cards: watch::Sender::new(cards),
            groups: Mutex::default(),
            groups_seen: tokio::sync::watch::Sender::new(false),
            closed: tokio::sync::watch::Sender::new(false),
            acks: std::sync::Mutex::default(),
            publish_lock: Mutex::default(),
            error: Mutex::default(),
        });
        let (tx, rx) = mpsc::channel(INBOUND_CAPACITY);
        tokio::spawn(bus.clone().run(eventloop, tx, opts));
        Ok((bus, rx))
    }

    fn card(&self) -> AgentCard {
        self.card.lock().expect("card lock").clone()
    }

    /// Publishes a launcher session's screen on this agent's screen topic,
    /// at most once and not retained: a lost screen is replaced by the
    /// next one.
    pub async fn publish_screen(
        &self,
        screen: &koine_protocol::launch::Screen,
    ) -> anyhow::Result<()> {
        self.publish_on_screen_topic(serde_json::to_vec(screen)?, &screen.session)
            .await
    }

    /// Publishes a session's history, asked for by the operator, on this
    /// launcher's screen topic.
    pub async fn publish_screen_history(
        &self,
        history: &koine_protocol::launch::ScreenHistory,
    ) -> anyhow::Result<()> {
        self.publish_on_screen_topic(serde_json::to_vec(history)?, &history.session)
            .await
    }

    async fn publish_on_screen_topic(&self, payload: Vec<u8>, session: &str) -> anyhow::Result<()> {
        if payload.len() > koine_protocol::envelope::MAX_ENVELOPE_BYTES {
            bail!("the screen of {session} is too large to publish");
        }
        self.client
            .publish(
                self.topics.screen(self.identity.agent_id()),
                QoS::AtMostOnce,
                false,
                payload,
            )
            .await
            .context("publish failed")
    }

    /// Replaces this bridge's card with `change` applied and republishes it,
    /// retained. Its id and namespace never change. The copy is taken in
    /// publish order, so two updates at once never leave the older copy on
    /// the broker.
    pub async fn update_card(&self, change: impl FnOnce(&mut AgentCard)) -> anyhow::Result<()> {
        let order = self.publish_lock.lock().await;
        let card = {
            let mut card = self.card.lock().expect("card lock");
            let (id, namespace) = (card.id.clone(), card.namespace.clone());
            change(&mut card);
            card.id = id;
            card.namespace = namespace;
            card.since = chrono::Utc::now();
            card.clone()
        };
        self.publish_in_order(
            &order,
            self.topics.card(&card.id),
            true,
            serde_json::to_vec(&card)?,
            false,
        )
        .await?;
        Ok(())
    }

    async fn publish_qos1(
        &self,
        topic: String,
        retain: bool,
        payload: Vec<u8>,
        want_ack: bool,
    ) -> anyhow::Result<Option<oneshot::Receiver<()>>> {
        let order = self.publish_lock.lock().await;
        self.publish_in_order(&order, topic, retain, payload, want_ack)
            .await
    }

    /// Publishes while `_order` holds the publish lock: what is read under
    /// it (a copy of the card) goes out in the same order.
    async fn publish_in_order(
        &self,
        _order: &tokio::sync::MutexGuard<'_, ()>,
        topic: String,
        retain: bool,
        payload: Vec<u8>,
        want_ack: bool,
    ) -> anyhow::Result<Option<oneshot::Receiver<()>>> {
        let (tx, rx) = if want_ack {
            let (tx, rx) = oneshot::channel();
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        self.acks.lock().expect("acks lock").queued.push_back(tx);
        if let Err(e) = self
            .client
            .publish(topic, QoS::AtLeastOnce, retain, payload)
            .await
        {
            self.acks.lock().expect("acks lock").queued.pop_back();
            return Err(e).context("publish failed");
        }
        Ok(rx)
    }

    async fn run(
        self: Arc<Self>,
        mut eventloop: EventLoop,
        tx: mpsc::Sender<Received>,
        opts: BusOptions,
    ) {
        let mut guard = TakeoverGuard::new(&opts);
        let mut connected_at: Option<tokio::time::Instant> = None;
        let mut attempt = 0;
        loop {
            match eventloop.poll().await {
                Ok(Event::Incoming(Packet::ConnAck(_))) => {
                    tracing::info!(id = %self.identity, "connected to broker");
                    connected_at = Some(tokio::time::Instant::now());
                    attempt = 0;
                    *self.last_card.lock().expect("last card") = tokio::time::Instant::now();
                    if let Err(e) = self.on_connect().await {
                        tracing::error!("subscribe failed: {e:#}");
                    }
                    tokio::spawn(self.clone().fill_missing_cards());
                }
                Ok(Event::Incoming(Packet::Publish(p))) => {
                    if let Some(env) = self.on_publish(&p.topic, &p.payload).await {
                        // A full channel makes this wait: natural backpressure.
                        if tx.send((env, self.ack_for(&p))).await.is_err() {
                            tracing::warn!("delivery task gone; message left to the broker");
                        }
                    } else if let Err(e) = self.client.ack(&p).await {
                        tracing::warn!("could not acknowledge a publish: {e}");
                    }
                }
                Ok(Event::Outgoing(Outgoing::Publish(pkid))) => {
                    let mut acks = self.acks.lock().expect("acks lock");
                    // A pkid already in flight is a retransmission.
                    if !acks.inflight.contains_key(&pkid)
                        && let Some(slot) = acks.queued.pop_front()
                    {
                        acks.inflight.insert(pkid, slot);
                    }
                }
                Ok(Event::Incoming(Packet::PubAck(ack))) => {
                    let slot = self
                        .acks
                        .lock()
                        .expect("acks lock")
                        .inflight
                        .remove(&ack.pkid);
                    if let Some(Some(done)) = slot {
                        let _ = done.send(());
                    }
                }
                Ok(Event::Outgoing(Outgoing::Disconnect)) => break,
                Ok(_) => {}
                Err(e) => {
                    let lived = connected_at.take().map(|t| t.elapsed());
                    if guard.on_error(lived) {
                        let msg = format!(
                            "id `{}` looks taken over by another bridge (connection dropped {} times \
                             right after connecting); not reconnecting. Use a unique agent id.",
                            self.identity, opts.max_flaps
                        );
                        tracing::error!("{msg}");
                        *self.error.lock().await = Some(msg);
                        break;
                    }
                    let wait = backoff(&opts, attempt);
                    attempt = attempt.saturating_add(1);
                    tracing::warn!("broker connection error: {e}; retrying in {wait:?}");
                    tokio::time::sleep(wait).await;
                    // The broker takes a last will only at CONNECT: the next
                    // one carries the card as it is now.
                    match last_will(&self.topics, self.card()) {
                        Ok(will) => {
                            eventloop.mqtt_options.set_last_will(will);
                        }
                        Err(e) => tracing::warn!("could not update the last will: {e:#}"),
                    }
                }
            }
        }
        let _ = self.closed.send(true);
    }

    async fn on_connect(&self) -> anyhow::Result<()> {
        let t = &self.topics;
        let me = &self.identity.agent_id().clone();
        // Idempotent; covers brokers that dropped the session. The groups
        // before the cards: the broker drops the retained messages of a new
        // subscription that do not fit the queue.
        // Cards and groups are state: the retained copy is the latest, and
        // at QoS 0 the broker does not queue them for this persistent
        // session while it is away. Queued, they filled its queue and the
        // broker then dropped newer copies and messages for the inbox.
        for (topic, qos) in [
            (t.inbox(me), QoS::AtLeastOnce),
            (t.broadcast(), QoS::AtLeastOnce),
            (t.probe(me), QoS::AtLeastOnce),
            (t.groups(), QoS::AtMostOnce),
            (t.all_cards(), QoS::AtMostOnce),
        ] {
            self.client.subscribe(topic, qos).await?;
        }
        // The copy is taken in publish order: an update made meanwhile is
        // not overwritten by an older copy.
        let order = self.publish_lock.lock().await;
        let card = self.card();
        self.publish_in_order(&order, t.card(me), true, serde_json::to_vec(&card)?, false)
            .await?;
        Ok(())
    }

    /// Once the cards a (re)subscription brought stop arriving, rereads the
    /// retained cards of the roster over a probe connection: those the
    /// broker dropped are added, and those it delivered only as an older
    /// copy (a full queue of a persistent session) are replaced. A card that
    /// changed meanwhile keeps its newer copy.
    async fn fill_missing_cards(self: Arc<Self>) {
        let _one = self.filling.lock().await;
        loop {
            let quiet_at = *self.last_card.lock().expect("last card") + CARDS_BURST_QUIET;
            if tokio::time::Instant::now() >= quiet_at {
                break;
            }
            tokio::time::sleep_until(quiet_at).await;
        }
        *self.touched.lock().expect("touched") = Some(HashSet::new());
        let fetched = read_roster_cards(&self.conn, &self.topics, &self.identity).await;
        let touched = self
            .touched
            .lock()
            .expect("touched")
            .take()
            .unwrap_or_default();
        match fetched {
            Ok(fetched) => {
                let mut merged = Merged::default();
                self.cards.send_if_modified(|cards| {
                    merged = merge_retained(cards, fetched, &touched, self.identity.namespace());
                    merged.added + merged.refreshed > 0
                });
                report_missed(&self.identity, merged.added);
                if merged.refreshed > 0 {
                    tracing::info!(
                        id = %self.identity,
                        refreshed = merged.refreshed,
                        "replaced cards the broker delivered only as older copies"
                    );
                }
            }
            Err(e) => tracing::warn!("could not fetch the cards the broker dropped: {e:#}"),
        }
    }

    /// Settlement of the message in `publish`, for later.
    fn ack_for(&self, publish: &Publish) -> Ack {
        let client = self.client.clone();
        // Only the QoS and packet id matter for the acknowledgement.
        let mut key = Publish::new("", publish.qos, Vec::new());
        key.pkid = publish.pkid;
        Ack::new(move || {
            if client.try_ack(&key).is_err() {
                let (client, key) = (client.clone(), key.clone());
                tokio::spawn(async move {
                    if let Err(e) = client.ack(&key).await {
                        tracing::warn!("could not acknowledge a message: {e}");
                    }
                });
            }
        })
    }

    /// Handles a publish. Returns the envelope of a message for the agent,
    /// which is acknowledged once delivered; anything else is done with.
    async fn on_publish(&self, topic: &str, payload: &[u8]) -> Option<Envelope> {
        match self.topics.parse(topic) {
            Some(Topic::Probe(id)) if id == *self.identity.agent_id() => {
                let _ = self
                    .client
                    .publish(
                        self.topics.probe_ack(&id),
                        QoS::AtMostOnce,
                        false,
                        payload.to_vec(),
                    )
                    .await;
            }
            Some(Topic::Card(owner)) => {
                *self.last_card.lock().expect("last card") = tokio::time::Instant::now();
                if let Some(touched) = self.touched.lock().expect("touched").as_mut() {
                    touched.insert(owner.clone());
                }
                if payload.is_empty() {
                    self.cards
                        .send_if_modified(|cards| cards.remove(&owner).is_some());
                    return None;
                }
                match serde_json::from_slice::<AgentCard>(payload) {
                    Ok(card)
                        if card.id == owner && card.namespace == *self.identity.namespace() =>
                    {
                        self.cards.send_modify(|cards| {
                            cards.insert(owner, card);
                        });
                    }
                    Ok(_) => {
                        tracing::warn!(%topic, "ignoring card whose id does not match its topic")
                    }
                    Err(e) => tracing::warn!(%topic, "ignoring malformed card: {e}"),
                }
            }
            Some(Topic::Groups) => {
                // Only koined may publish here (broker ACL); empty clears.
                let groups = if payload.is_empty() {
                    Ok(koine_protocol::Groups::default())
                } else {
                    serde_json::from_slice(payload)
                };
                match groups {
                    Ok(g) => {
                        *self.groups.lock().await = g;
                        self.groups_seen.send_replace(true);
                    }
                    Err(e) => tracing::warn!(%topic, "ignoring malformed groups: {e}"),
                }
            }
            Some(Topic::Inbox(_) | Topic::Broadcast) => {
                match serde_json::from_slice::<Envelope>(payload) {
                    Ok(env) => return Some(env),
                    Err(e) => tracing::warn!(%topic, "ignoring malformed message: {e}"),
                }
            }
            _ => {}
        }
        None
    }
}

#[async_trait]
impl BusPort for MqttBus {
    fn identity(&self) -> &AgentIdentity {
        &self.identity
    }

    fn alias(&self) -> Alias {
        self.card.lock().expect("card lock").effective_alias()
    }

    /// The last will of the open connection keeps the old alias: if the
    /// bridge dies on it, the offline card shows that one until the agent
    /// is back. Reconnecting to replace it would interrupt the inbox.
    async fn set_alias(&self, alias: Alias) -> anyhow::Result<()> {
        self.update_card(|card| card.alias = Some(alias)).await
    }

    async fn read_agents(&self) -> anyhow::Result<Vec<AgentCard>> {
        read_cards(&self.conn, &self.topics, &self.identity).await
    }

    /// The cards of the namespace. This bridge's own comes from what it
    /// publishes, never from the copy the broker sent back, which a full
    /// queue may have left behind.
    async fn agents(&self) -> Vec<AgentCard> {
        let own = AgentCard {
            online: !*self.closed.borrow(),
            ..self.card()
        };
        let mut cards = self.cards.borrow().clone();
        cards.insert(own.id.clone(), own);
        cards.into_values().collect()
    }

    async fn sender_card(&self, id: &AgentId, key_wait: Duration) -> Option<AgentCard> {
        if !key_wait.is_zero() {
            let mut cards = self.cards.subscribe();
            let keyed =
                cards.wait_for(|cards| cards.get(id).is_some_and(|c| c.public_key.is_some()));
            let _ = tokio::time::timeout(key_wait, keyed).await;
        }
        self.cards.borrow().get(id).cloned()
    }

    async fn groups(&self) -> koine_protocol::Groups {
        self.groups.lock().await.clone()
    }

    async fn groups_loaded(&self, limit: Duration) {
        let mut seen = self.groups_seen.subscribe();
        // Without koined nothing is ever published: give up after `limit`.
        let _ = tokio::time::timeout(limit, seen.wait_for(|s| *s)).await;
    }

    async fn publish(&self, env: &Envelope) -> anyhow::Result<()> {
        env.check_limits()?;
        let topic = match &env.to {
            Some(to) => self.topics.inbox(to),
            None => self.topics.broadcast(),
        };
        let ack = self
            .publish_qos1(topic, false, serde_json::to_vec(env)?, true)
            .await?
            .expect("ack requested");
        match tokio::time::timeout(ACK_TIMEOUT, ack).await {
            Ok(Ok(())) => Ok(()),
            _ => bail!(
                "broker did not confirm the message within {}s (connection problem?). The bridge \
                 keeps retrying while it runs; check before resending to avoid a duplicate",
                ACK_TIMEOUT.as_secs()
            ),
        }
    }

    async fn update_quota(&self, quota: Option<AgentQuota>) -> anyhow::Result<()> {
        self.update_card(|card| card.quota = quota).await
    }

    async fn update_pause(&self, pause: Option<koine_protocol::QuotaPause>) -> anyhow::Result<()> {
        self.update_card(|card| card.quota_pause = pause).await
    }

    async fn error(&self) -> Option<String> {
        self.error.lock().await.clone()
    }

    async fn shutdown(&self) {
        let ack = {
            let order = self.publish_lock.lock().await;
            let offline = AgentCard {
                online: false,
                ..self.card()
            };
            match serde_json::to_vec(&offline) {
                Ok(payload) => self
                    .publish_in_order(&order, self.topics.card(&offline.id), true, payload, true)
                    .await
                    .ok()
                    .flatten(),
                Err(_) => None,
            }
        };
        if let Some(ack) = ack {
            let _ = tokio::time::timeout(Duration::from_secs(2), ack).await;
        }
        let mut closed = self.closed.subscribe();
        let _ = self.client.disconnect().await;
        let _ = tokio::time::timeout(Duration::from_secs(1), closed.wait_for(|&done| done)).await;
    }
}

#[cfg(test)]
mod tests;
