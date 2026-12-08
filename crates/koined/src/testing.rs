//! Test doubles for the ports.

use std::sync::Mutex;

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};

use crate::ports::{BrokerControl, Clock, Random};

/// A clock tests move by hand.
pub struct FakeClock(Mutex<DateTime<Utc>>);

impl FakeClock {
    /// Clock at a fixed date.
    pub fn new() -> Self {
        Self(Mutex::new(DateTime::UNIX_EPOCH + Duration::days(20_000)))
    }

    /// Moves time forward.
    pub fn advance(&self, by: Duration) {
        *self.0.lock().unwrap() += by;
    }
}

impl Clock for FakeClock {
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap()
    }
}

/// Deterministic but distinct random bytes.
#[derive(Default)]
pub struct CountingRandom(Mutex<u64>);

impl Random for CountingRandom {
    fn fill(&self, buf: &mut [u8]) {
        let mut n = self.0.lock().unwrap();
        for b in buf.iter_mut() {
            *n = n
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            *b = (*n >> 33) as u8;
        }
    }
}

/// Records kicked client ids.
#[derive(Default)]
pub struct FakeBroker {
    /// Every kick, in order.
    pub kicked: Mutex<Vec<String>>,
}

#[async_trait]
impl BrokerControl for FakeBroker {
    async fn kick(&self, client_id: &str) -> anyhow::Result<()> {
        self.kicked.lock().unwrap().push(client_id.to_owned());
        Ok(())
    }
}

/// Object store in memory.
#[derive(Default)]
pub struct MemoryObjects {
    /// Stored objects.
    pub objects: Mutex<std::collections::HashMap<String, Vec<u8>>>,
    /// Keys deleted.
    pub deleted: Mutex<Vec<String>>,
}

#[async_trait]
impl crate::ports::ObjectStore for MemoryObjects {
    async fn put(
        &self,
        key: &str,
        size: u64,
        mut body: crate::ports::ByteStream,
    ) -> anyhow::Result<()> {
        use futures_util::StreamExt;
        let mut data = Vec::new();
        while let Some(chunk) = body.next().await {
            data.extend_from_slice(&chunk?);
        }
        anyhow::ensure!(data.len() as u64 == size, "length mismatch");
        self.objects.lock().unwrap().insert(key.to_owned(), data);
        Ok(())
    }
    async fn get(&self, key: &str) -> anyhow::Result<crate::ports::ByteStream> {
        let data = self
            .objects
            .lock()
            .unwrap()
            .get(key)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("missing"))?;
        Ok(Box::pin(futures_util::stream::once(async move {
            Ok(bytes::Bytes::from(data))
        })))
    }
    async fn delete(&self, key: &str) -> anyhow::Result<()> {
        self.objects.lock().unwrap().remove(key);
        self.deleted.lock().unwrap().push(key.to_owned());
        Ok(())
    }
}

/// Retained cards and liveness in memory.
#[derive(Default)]
pub struct FakeCards {
    /// Cards on the "broker".
    pub cards:
        Mutex<std::collections::HashMap<koine_protocol::AgentIdentity, koine_protocol::AgentCard>>,
    /// Agents that answer probes.
    pub alive: Mutex<std::collections::HashSet<koine_protocol::AgentIdentity>>,
    /// Cards the wildcard read misses, as a broker drops what does not
    /// fit the subscriber's queue.
    pub dropped: Mutex<std::collections::HashSet<koine_protocol::AgentIdentity>>,
    /// Every call fails while set.
    pub broken: Mutex<bool>,
    /// Cards deleted, in order.
    pub deleted: Mutex<Vec<koine_protocol::AgentIdentity>>,
}

impl FakeCards {
    fn check(&self) -> anyhow::Result<()> {
        if *self.broken.lock().unwrap() {
            anyhow::bail!("broker unreachable");
        }
        Ok(())
    }
}

#[async_trait]
impl crate::ports::CardBus for FakeCards {
    async fn cards(
        &self,
        expected: &[koine_protocol::AgentIdentity],
    ) -> anyhow::Result<crate::ports::CardRead> {
        self.check()?;
        let dropped = self.dropped.lock().unwrap();
        let cards = self.cards.lock().unwrap();
        let missed = expected
            .iter()
            .filter(|id| dropped.contains(*id) && cards.contains_key(*id))
            .count();
        Ok(crate::ports::CardRead {
            cards: cards
                .values()
                .filter(|c| !dropped.contains(&c.identity()) || expected.contains(&c.identity()))
                .cloned()
                .collect(),
            missed,
        })
    }
    async fn card(
        &self,
        id: &koine_protocol::AgentIdentity,
    ) -> anyhow::Result<Option<koine_protocol::AgentCard>> {
        self.check()?;
        Ok(self.cards.lock().unwrap().get(id).cloned())
    }
    async fn alive(&self, id: &koine_protocol::AgentIdentity) -> anyhow::Result<bool> {
        self.check()?;
        Ok(self.alive.lock().unwrap().contains(id))
    }
    async fn delete_card(&self, id: &koine_protocol::AgentIdentity) -> anyhow::Result<()> {
        self.check()?;
        self.cards.lock().unwrap().remove(id);
        self.deleted.lock().unwrap().push(id.clone());
        Ok(())
    }
}

/// Operator side of the broker in memory. Published cards show up in
/// `live`, as the card watch would make them.
pub struct FakeOperatorBus {
    /// Where published cards land.
    pub live: std::sync::Arc<crate::app::live::LiveCards>,
    /// Cards published, in order.
    pub cards: Mutex<Vec<koine_protocol::AgentCard>>,
    /// Messages delivered, in order.
    pub delivered: Mutex<Vec<(koine_protocol::Namespace, koine_protocol::Envelope)>>,
}

impl FakeOperatorBus {
    /// Bus echoing cards into `live`.
    pub fn new(live: std::sync::Arc<crate::app::live::LiveCards>) -> Self {
        Self {
            live,
            cards: Mutex::default(),
            delivered: Mutex::default(),
        }
    }
}

#[async_trait]
impl crate::ports::OperatorBus for FakeOperatorBus {
    async fn publish_card(&self, card: &koine_protocol::AgentCard) -> anyhow::Result<()> {
        self.cards.lock().unwrap().push(card.clone());
        self.live
            .apply(crate::app::live::CardChange::Updated(Box::new(
                card.clone(),
            )));
        Ok(())
    }
    async fn clear_card(&self, identity: &koine_protocol::AgentIdentity) -> anyhow::Result<()> {
        self.live
            .apply(crate::app::live::CardChange::Removed(identity.clone()));
        Ok(())
    }
    async fn deliver(
        &self,
        namespace: &koine_protocol::Namespace,
        envelope: &koine_protocol::Envelope,
    ) -> anyhow::Result<()> {
        self.delivered
            .lock()
            .unwrap()
            .push((namespace.clone(), envelope.clone()));
        Ok(())
    }
}

/// Retained groups in memory, by namespace (`None`: cleared).
#[derive(Default)]
pub struct FakeGroupBus {
    /// Last publish per namespace.
    pub retained: Mutex<
        std::collections::BTreeMap<koine_protocol::Namespace, Option<koine_protocol::Groups>>,
    >,
    /// Last roster publish per namespace.
    pub rosters: Mutex<
        std::collections::BTreeMap<koine_protocol::Namespace, Option<koine_protocol::Roster>>,
    >,
    /// Publishes so far.
    pub publishes: std::sync::atomic::AtomicUsize,
    /// Makes every publish fail.
    pub broken: std::sync::atomic::AtomicBool,
}

impl FakeGroupBus {
    fn check(&self) -> anyhow::Result<()> {
        if self.broken.load(std::sync::atomic::Ordering::SeqCst) {
            anyhow::bail!("broker down");
        }
        self.publishes
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    /// The roster retained for `ns`.
    pub fn roster(&self, ns: &str) -> Option<Option<koine_protocol::Roster>> {
        let ns = koine_protocol::Namespace::parse(ns).unwrap();
        self.rosters.lock().unwrap().get(&ns).cloned()
    }

    /// What is retained for `ns`.
    pub fn get(&self, ns: &str) -> Option<Option<koine_protocol::Groups>> {
        let ns = koine_protocol::Namespace::parse(ns).unwrap();
        self.retained.lock().unwrap().get(&ns).cloned()
    }
}

#[async_trait]
impl crate::ports::GroupBus for FakeGroupBus {
    async fn publish_groups(
        &self,
        ns: &koine_protocol::Namespace,
        groups: &koine_protocol::Groups,
    ) -> anyhow::Result<()> {
        self.check()?;
        self.retained
            .lock()
            .unwrap()
            .insert(ns.clone(), Some(groups.clone()));
        Ok(())
    }
    async fn clear_groups(&self, ns: &koine_protocol::Namespace) -> anyhow::Result<()> {
        self.check()?;
        self.retained.lock().unwrap().insert(ns.clone(), None);
        Ok(())
    }
}

#[async_trait]
impl crate::ports::RosterBus for FakeGroupBus {
    async fn publish_roster(
        &self,
        ns: &koine_protocol::Namespace,
        roster: &koine_protocol::Roster,
    ) -> anyhow::Result<()> {
        self.check()?;
        self.rosters
            .lock()
            .unwrap()
            .insert(ns.clone(), Some(roster.clone()));
        Ok(())
    }
    async fn clear_roster(&self, ns: &koine_protocol::Namespace) -> anyhow::Result<()> {
        self.check()?;
        self.rosters.lock().unwrap().insert(ns.clone(), None);
        Ok(())
    }
}

/// Starts an in-process `rumqttd` broker on a free loopback port. Like
/// Mosquitto, it hands a new subscription only the retained messages that
/// fit its window (`max_inflight_count`, 100 here) and drops the rest.
pub async fn broker() -> u16 {
    let port = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config: rumqttd::Config = serde_json::from_value(serde_json::json!({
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
                "max_payload_size": 1_048_576,
                "max_inflight_count": 100,
                "dynamic_filters": true
            }
        }}
    }))
    .unwrap();
    std::thread::spawn(move || {
        let _ = rumqttd::Broker::new(config).start();
    });
    for _ in 0..100 {
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            return port;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("broker did not start");
}

/// More cards than [`broker`] hands a new subscription.
pub const MANY_CARDS: usize = 150;

/// Retains, on the broker at `port`, an operator card in each of
/// [`MANY_CARDS`] namespaces, and returns their identities.
pub async fn retain_many_cards(port: u16) -> Vec<koine_protocol::AgentIdentity> {
    let key = koine_protocol::SigningKey::from_bytes(&[1; 32]).public_key();
    let cards: Vec<koine_protocol::AgentCard> = (0..MANY_CARDS)
        .map(|i| {
            let ns = koine_protocol::Namespace::parse(format!("ns{i:03}")).unwrap();
            crate::domain::operator::card(&ns, key, DateTime::UNIX_EPOCH, "0")
        })
        .collect();
    let opts = rumqttc::MqttOptions::new("koined:seed", "127.0.0.1", port);
    let (client, mut eventloop) = rumqttc::AsyncClient::new(opts, 16);
    let messages: Vec<(String, Vec<u8>)> = cards
        .iter()
        .map(|c| {
            let topics = koine_protocol::Topics::new(c.namespace.clone());
            (topics.card(&c.id), serde_json::to_vec(c).unwrap())
        })
        .collect();
    tokio::spawn(async move {
        for (topic, payload) in messages {
            client
                .publish(topic, rumqttc::QoS::AtLeastOnce, true, payload)
                .await
                .unwrap();
        }
    });
    let mut acked = 0;
    while acked < MANY_CARDS {
        if let rumqttc::Event::Incoming(rumqttc::Packet::PubAck(_)) =
            eventloop.poll().await.unwrap()
        {
            acked += 1;
        }
    }
    cards
        .iter()
        .map(koine_protocol::AgentCard::identity)
        .collect()
}
