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
    async fn cards(&self) -> anyhow::Result<Vec<koine_protocol::AgentCard>> {
        self.check()?;
        let dropped = self.dropped.lock().unwrap();
        Ok(self
            .cards
            .lock()
            .unwrap()
            .values()
            .filter(|c| !dropped.contains(&c.identity()))
            .cloned()
            .collect())
    }
    async fn cards_of(
        &self,
        ids: &[koine_protocol::AgentIdentity],
    ) -> anyhow::Result<Vec<koine_protocol::AgentCard>> {
        self.check()?;
        let cards = self.cards.lock().unwrap();
        Ok(ids.iter().filter_map(|id| cards.get(id).cloned()).collect())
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
