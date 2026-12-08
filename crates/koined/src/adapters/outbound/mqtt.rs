//! Broker control over MQTT with the internal account.

use std::time::Duration;

use async_trait::async_trait;
use rumqttc::{AsyncClient, Event, MqttOptions, Outgoing, Packet};

use crate::adapters::card_codec::decode_card;
use crate::app::live::CardChange;
use crate::ports::{BrokerControl, CardRead};

/// How long a kick may take.
const KICK_TIMEOUT: Duration = Duration::from_secs(5);

/// Kicks sessions by connecting with their client id: the broker drops the
/// existing session with that id, and the kicker leaves at once.
pub struct MqttBrokerControl {
    host: String,
    port: u16,
    username: String,
    password: String,
}

impl MqttBrokerControl {
    /// Control of the broker at `host:port` (internal network, plain MQTT).
    pub fn new(host: String, port: u16, username: String, password: String) -> Self {
        Self {
            host,
            port,
            username,
            password,
        }
    }
}

#[async_trait]
impl BrokerControl for MqttBrokerControl {
    async fn kick(&self, client_id: &str) -> anyhow::Result<()> {
        let mut opts = MqttOptions::new(client_id, self.host.clone(), self.port);
        opts.set_clean_session(true);
        opts.set_credentials(self.username.clone(), self.password.clone());
        let (client, mut eventloop) = AsyncClient::new(opts, 4);
        tokio::time::timeout(KICK_TIMEOUT, async {
            loop {
                match eventloop.poll().await? {
                    Event::Incoming(Packet::ConnAck(_)) => {
                        client.disconnect().await?;
                    }
                    Event::Outgoing(Outgoing::Disconnect) => return anyhow::Ok(()),
                    _ => {}
                }
            }
        })
        .await
        .map_err(|_| anyhow::anyhow!("broker did not answer the kick in time"))?
    }
}

/// Retained cards seen by the internal account (superuser), for the janitor.
pub struct MqttCards {
    host: String,
    port: u16,
    username: String,
    password: String,
}

/// Retained cards arrive after the SUBACK with no end marker.
const CARDS_QUIET: Duration = Duration::from_millis(500);
/// Longest wait for the retained cards to settle.
const CARDS_DEADLINE: Duration = Duration::from_secs(10);
/// How long a probe waits for its echo.
const PROBE_WAIT: Duration = Duration::from_secs(3);

/// The card topics of `identities`, [`CARDS_PER_READ`] per batch.
///
/// [`CARDS_PER_READ`]: koine_protocol::roster::CARDS_PER_READ
pub fn card_batches(identities: &[koine_protocol::AgentIdentity]) -> Vec<Vec<String>> {
    identities
        .chunks(koine_protocol::roster::CARDS_PER_READ)
        .map(|batch| {
            batch
                .iter()
                .map(|id| koine_protocol::Topics::new(id.namespace().clone()).card(id.agent_id()))
                .collect()
        })
        .collect()
}

impl MqttCards {
    /// Janitor access to the broker at `host:port`.
    pub fn new(host: String, port: u16, username: String, password: String) -> Self {
        Self {
            host,
            port,
            username,
            password,
        }
    }

    /// Opens a clean connection with a `koined:` client id and waits for
    /// CONNACK.
    async fn connect(&self) -> anyhow::Result<(AsyncClient, rumqttc::EventLoop)> {
        let id = format!(
            "koined:janitor-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..12]
        );
        let mut opts = MqttOptions::new(id, self.host.clone(), self.port);
        opts.set_clean_session(true);
        opts.set_credentials(self.username.clone(), self.password.clone());
        opts.set_max_packet_size(1024 * 1024, 1024 * 1024);
        let (client, mut eventloop) = AsyncClient::new(opts, 16);
        tokio::time::timeout(KICK_TIMEOUT, async {
            loop {
                if let Event::Incoming(Packet::ConnAck(_)) = eventloop.poll().await? {
                    return anyhow::Ok(());
                }
            }
        })
        .await
        .map_err(|_| anyhow::anyhow!("broker did not accept the janitor in time"))??;
        Ok((client, eventloop))
    }

    /// Publishes on `topic` and waits for the broker's acknowledgement.
    async fn publish(&self, topic: String, payload: Vec<u8>, retain: bool) -> anyhow::Result<()> {
        let (client, mut eventloop) = self.connect().await?;
        client
            .publish(topic, rumqttc::QoS::AtLeastOnce, retain, payload)
            .await?;
        tokio::time::timeout(KICK_TIMEOUT, async {
            loop {
                if let Event::Incoming(Packet::PubAck(_)) = eventloop.poll().await? {
                    return anyhow::Ok(());
                }
            }
        })
        .await
        .map_err(|_| anyhow::anyhow!("broker did not confirm the publish"))??;
        let _ = client.disconnect().await;
        Ok(())
    }

    /// Publishes a retained card (empty payload clears it).
    async fn publish_retained(
        &self,
        identity: &koine_protocol::AgentIdentity,
        payload: Vec<u8>,
    ) -> anyhow::Result<()> {
        let topics = koine_protocol::Topics::new(identity.namespace().clone());
        self.publish(topics.card(identity.agent_id()), payload, true)
            .await
    }

    /// Reads the retained cards of `filters`, then, on the same
    /// connection, those of `expected` that did not come, by their exact
    /// topics a batch at a time. A batch is subscribed once the previous
    /// one is quiet, so the broker never holds more than one batch's
    /// retained cards. Subscriptions stay until the end: a card published
    /// meanwhile arrives live before any later retained copy, so only a
    /// card the broker dropped counts as missed.
    async fn read_cards(
        &self,
        filters: Vec<String>,
        expected: &[koine_protocol::AgentIdentity],
    ) -> anyhow::Result<CardRead> {
        let (client, mut eventloop) = self.connect().await?;
        let mut cards = std::collections::BTreeMap::new();
        let mut seen = std::collections::HashSet::new();
        let mut missed = 0;
        let mut batches = vec![filters];
        let mut first = true;
        while let Some(filters) = batches.pop() {
            // Exact topics hold at most one retained card each: once every
            // one came, the batch is done without waiting for quiet.
            let mut pending: Option<std::collections::HashSet<String>> = filters
                .iter()
                .all(|f| !f.contains(['+', '#']))
                .then(|| filters.iter().cloned().collect());
            client
                .subscribe_many(
                    filters
                        .into_iter()
                        .map(|f| rumqttc::SubscribeFilter::new(f, rumqttc::QoS::AtLeastOnce)),
                )
                .await?;
            let deadline = tokio::time::Instant::now() + CARDS_DEADLINE;
            let mut subscribed = false;
            loop {
                if subscribed && pending.as_ref().is_some_and(|p| p.is_empty()) {
                    break;
                }
                anyhow::ensure!(
                    tokio::time::Instant::now() < deadline,
                    "cards never became quiet"
                );
                let wait = if subscribed {
                    CARDS_QUIET
                } else {
                    KICK_TIMEOUT
                };
                match tokio::time::timeout(wait, eventloop.poll()).await {
                    Err(_) if subscribed => break,
                    Err(_) => anyhow::bail!("broker did not answer the subscription"),
                    Ok(event) => match event? {
                        Event::Incoming(Packet::SubAck(_)) => subscribed = true,
                        Event::Incoming(Packet::Publish(p)) => {
                            if let Some(pending) = &mut pending {
                                pending.remove(p.topic.as_str());
                            }
                            match decode_card(&p.topic, &p.payload) {
                                Some(CardChange::Updated(card)) => {
                                    let identity = card.identity();
                                    if seen.insert(identity.clone()) && !first && p.retain {
                                        missed += 1;
                                    }
                                    cards.insert(identity, *card);
                                }
                                Some(CardChange::Removed(identity)) => {
                                    cards.remove(&identity);
                                    seen.insert(identity);
                                }
                                None => {}
                            }
                        }
                        _ => {}
                    },
                }
            }
            if first {
                first = false;
                let missing: Vec<koine_protocol::AgentIdentity> = expected
                    .iter()
                    .filter(|id| !seen.contains(*id))
                    .cloned()
                    .collect();
                batches = card_batches(&missing);
                batches.reverse();
            }
        }
        let _ = client.disconnect().await;
        Ok(CardRead {
            cards: cards.into_values().collect(),
            missed,
        })
    }
}

#[async_trait]
impl crate::ports::CardBus for MqttCards {
    async fn cards(&self, expected: &[koine_protocol::AgentIdentity]) -> anyhow::Result<CardRead> {
        self.read_cards(
            vec![format!("{}/+/agents/+/card", koine_protocol::topics::ROOT)],
            expected,
        )
        .await
    }

    async fn card(
        &self,
        identity: &koine_protocol::AgentIdentity,
    ) -> anyhow::Result<Option<koine_protocol::AgentCard>> {
        let topics = koine_protocol::Topics::new(identity.namespace().clone());
        Ok(self
            .read_cards(vec![topics.card(identity.agent_id())], &[])
            .await?
            .cards
            .into_iter()
            .next())
    }

    async fn alive(&self, identity: &koine_protocol::AgentIdentity) -> anyhow::Result<bool> {
        let topics = koine_protocol::Topics::new(identity.namespace().clone());
        let (client, mut eventloop) = self.connect().await?;
        let ack = topics.probe_ack(identity.agent_id());
        client
            .subscribe(ack.clone(), rumqttc::QoS::AtLeastOnce)
            .await?;
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let mut sent = false;
        let deadline = tokio::time::Instant::now() + PROBE_WAIT;
        let mut answered = false;
        while let Ok(event) = tokio::time::timeout_at(deadline, eventloop.poll()).await {
            match event? {
                Event::Incoming(Packet::SubAck(_)) if !sent => {
                    client
                        .publish(
                            topics.probe(identity.agent_id()),
                            rumqttc::QoS::AtLeastOnce,
                            false,
                            nonce.clone(),
                        )
                        .await?;
                    sent = true;
                }
                Event::Incoming(Packet::Publish(p))
                    if p.topic == ack && !p.retain && p.payload.as_ref() == nonce.as_bytes() =>
                {
                    answered = true;
                    break;
                }
                _ => {}
            }
        }
        let _ = client.disconnect().await;
        anyhow::ensure!(sent, "probe was never sent");
        Ok(answered)
    }

    async fn delete_card(&self, identity: &koine_protocol::AgentIdentity) -> anyhow::Result<()> {
        self.publish_retained(identity, Vec::new()).await
    }
}

#[async_trait]
impl crate::ports::OperatorBus for MqttCards {
    async fn publish_card(&self, card: &koine_protocol::AgentCard) -> anyhow::Result<()> {
        self.publish_retained(&card.identity(), serde_json::to_vec(card)?)
            .await
    }

    async fn clear_card(&self, identity: &koine_protocol::AgentIdentity) -> anyhow::Result<()> {
        self.publish_retained(identity, Vec::new()).await
    }

    async fn deliver(
        &self,
        namespace: &koine_protocol::Namespace,
        envelope: &koine_protocol::Envelope,
    ) -> anyhow::Result<()> {
        let to = envelope
            .to
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("the operator only sends direct messages"))?;
        let topics = koine_protocol::Topics::new(namespace.clone());
        self.publish(topics.inbox(to), serde_json::to_vec(envelope)?, false)
            .await
    }
}

#[async_trait]
impl crate::ports::RosterBus for MqttCards {
    async fn publish_roster(
        &self,
        ns: &koine_protocol::Namespace,
        roster: &koine_protocol::Roster,
    ) -> anyhow::Result<()> {
        let topic = koine_protocol::Topics::new(ns.clone()).roster();
        self.publish(topic, serde_json::to_vec(roster)?, true).await
    }

    async fn clear_roster(&self, ns: &koine_protocol::Namespace) -> anyhow::Result<()> {
        let topic = koine_protocol::Topics::new(ns.clone()).roster();
        self.publish(topic, Vec::new(), true).await
    }
}

#[async_trait]
impl crate::ports::GroupBus for MqttCards {
    async fn publish_groups(
        &self,
        ns: &koine_protocol::Namespace,
        groups: &koine_protocol::Groups,
    ) -> anyhow::Result<()> {
        let topic = koine_protocol::Topics::new(ns.clone()).groups();
        self.publish(topic, serde_json::to_vec(groups)?, true).await
    }

    async fn clear_groups(&self, ns: &koine_protocol::Namespace) -> anyhow::Result<()> {
        let topic = koine_protocol::Topics::new(ns.clone()).groups();
        self.publish(topic, Vec::new(), true).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::CardBus;
    use crate::testing::{MANY_CARDS, broker, retain_many_cards};

    #[tokio::test]
    async fn exact_batches_read_every_card_a_wildcard_read_misses() {
        let port = broker().await;
        let identities = retain_many_cards(port).await;
        let cards = MqttCards::new("127.0.0.1".into(), port, "koined".into(), "x".into());
        let wildcard = cards.cards(&[]).await.unwrap();
        assert!(
            wildcard.cards.len() < MANY_CARDS,
            "the test broker must drop part of the burst ({} of {MANY_CARDS})",
            wildcard.cards.len()
        );
        assert_eq!(wildcard.missed, 0, "nothing expected, nothing missed");
        let read = cards.cards(&identities).await.unwrap();
        assert_eq!(read.cards.len(), MANY_CARDS);
        assert_eq!(read.missed, MANY_CARDS - wildcard.cards.len());
    }

    #[tokio::test]
    async fn an_exact_read_ends_once_every_card_came() {
        let port = broker().await;
        let identities = retain_many_cards(port).await;
        let cards = MqttCards::new("127.0.0.1".into(), port, "koined".into(), "x".into());
        let started = tokio::time::Instant::now();
        assert!(cards.card(&identities[0]).await.unwrap().is_some());
        assert!(
            started.elapsed() < CARDS_QUIET,
            "no wait for quiet: {:?}",
            started.elapsed()
        );
        // A card that is not there still takes the quiet wait.
        let absent = koine_protocol::AgentIdentity::parse("ns000:nobody").unwrap();
        let started = tokio::time::Instant::now();
        assert!(cards.card(&absent).await.unwrap().is_none());
        assert!(started.elapsed() >= CARDS_QUIET);
    }
}
