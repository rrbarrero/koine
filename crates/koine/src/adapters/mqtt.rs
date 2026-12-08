//! MQTT adapter: implements [`BusPort`] over `rumqttc` (MQTT 3.1.1).
//!
//! Transports: `mqtts://` (TLS, default port 8883), `wss://` (MQTT over TLS
//! WebSocket, default port 443, default path `/mqtt`), and the plain
//! `mqtt://` / `ws://` only towards loopback unless `--allow-insecure`.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use async_trait::async_trait;
use koine_protocol::{
    AgentCard, AgentId, AgentIdentity, AgentQuota, Alias, Envelope, ProbeClientId, Topic, Topics,
};
use rumqttc::{
    AsyncClient, Event, EventLoop, LastWill, MqttOptions, Outgoing, Packet, Publish, QoS,
    TlsConfiguration, Transport,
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

/// Reads the cards retained in the namespace over a short-lived probe
/// connection (clean session, no last will).
pub async fn read_cards(
    conn: &Connection,
    topics: &Topics,
    identity: &AgentIdentity,
) -> anyhow::Result<Vec<AgentCard>> {
    let (client, mut eventloop) =
        AsyncClient::new(conn.options(probe_client_id(identity), true), 16);
    client
        .subscribe(topics.all_cards(), QoS::AtLeastOnce)
        .await
        .context("subscribe failed")?;
    let mut cards = BTreeMap::new();
    let mut wait = READ_CARDS_TIMEOUT;
    let mut subscribed = false;
    loop {
        match tokio::time::timeout(wait, eventloop.poll()).await {
            Err(_) if subscribed => break,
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
                if let Some(Topic::Card(owner)) = topics.parse(&p.topic)
                    && let Ok(card) = serde_json::from_slice::<AgentCard>(&p.payload)
                    && card.id == owner
                {
                    cards.insert(owner, card);
                }
            }
            Ok(Ok(_)) => {}
        }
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

/// Bus connection over MQTT.
pub struct MqttBus {
    client: AsyncClient,
    identity: AgentIdentity,
    topics: Topics,
    /// The card this bridge publishes; a launcher updates it as its
    /// sessions change.
    card: std::sync::Mutex<AgentCard>,
    alias: Alias,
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
        let offline = AgentCard {
            online: false,
            ..card.clone()
        };
        mqtt.set_last_will(LastWill::new(
            topics.card(&card.id),
            serde_json::to_vec(&offline)?,
            QoS::AtLeastOnce,
            true,
        ));
        let (client, eventloop) = AsyncClient::new(mqtt, 64);
        let alias = card.effective_alias();
        let bus = Arc::new(Self {
            client,
            identity,
            topics,
            card: std::sync::Mutex::new(card),
            alias,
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

    /// Replaces this bridge's card with `change` applied and republishes it,
    /// retained. Its id and namespace never change.
    pub async fn update_card(&self, change: impl FnOnce(&mut AgentCard)) -> anyhow::Result<()> {
        let card = {
            let mut card = self.card.lock().expect("card lock");
            let (id, namespace) = (card.id.clone(), card.namespace.clone());
            change(&mut card);
            card.id = id;
            card.namespace = namespace;
            card.since = chrono::Utc::now();
            card.clone()
        };
        self.publish_qos1(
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
        let _order = self.publish_lock.lock().await;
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
                    if let Err(e) = self.on_connect().await {
                        tracing::error!("subscribe failed: {e:#}");
                    }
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
                }
            }
        }
        let _ = self.closed.send(true);
    }

    async fn on_connect(&self) -> anyhow::Result<()> {
        let t = &self.topics;
        let card = self.card();
        let me = &card.id;
        // Idempotent; covers brokers that dropped the session.
        for topic in [
            t.inbox(me),
            t.broadcast(),
            t.all_cards(),
            t.probe(me),
            t.groups(),
        ] {
            self.client.subscribe(topic, QoS::AtLeastOnce).await?;
        }
        self.publish_qos1(t.card(me), true, serde_json::to_vec(&card)?, false)
            .await?;
        Ok(())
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

    fn alias(&self) -> &Alias {
        &self.alias
    }

    async fn agents(&self) -> Vec<AgentCard> {
        self.cards.borrow().values().cloned().collect()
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
        let offline = AgentCard {
            online: false,
            ..self.card()
        };
        if let Ok(payload) = serde_json::to_vec(&offline)
            && let Ok(Some(ack)) = self
                .publish_qos1(self.topics.card(&offline.id), true, payload, true)
                .await
        {
            let _ = tokio::time::timeout(Duration::from_secs(2), ack).await;
        }
        let mut closed = self.closed.subscribe();
        let _ = self.client.disconnect().await;
        let _ = tokio::time::timeout(Duration::from_secs(1), closed.wait_for(|&done| done)).await;
    }
}

#[cfg(test)]
mod tests;
