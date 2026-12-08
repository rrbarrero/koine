//! Broker control over MQTT with the internal account.

use std::time::Duration;

use async_trait::async_trait;
use rumqttc::{AsyncClient, Event, MqttOptions, Outgoing, Packet};

use crate::adapters::card_codec::decode_card;
use crate::app::live::CardChange;
use crate::ports::BrokerControl;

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
/// Card topics read per subscription. Mosquitto queues the retained
/// messages of a new subscription in the client's queue
/// (`max_inflight_messages` + `max_queued_messages`, 20 + 200 in the
/// deployed configuration) and drops the rest, so each read stays below.
const CARDS_BATCH: usize = 100;
/// How long a probe waits for its echo.
const PROBE_WAIT: Duration = Duration::from_secs(3);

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

    async fn read_cards(
        &self,
        filters: Vec<String>,
    ) -> anyhow::Result<Vec<koine_protocol::AgentCard>> {
        let (client, mut eventloop) = self.connect().await?;
        client
            .subscribe_many(
                filters
                    .into_iter()
                    .map(|f| rumqttc::SubscribeFilter::new(f, rumqttc::QoS::AtLeastOnce)),
            )
            .await?;
        let mut cards = std::collections::BTreeMap::new();
        let deadline = tokio::time::Instant::now() + CARDS_DEADLINE;
        let mut subscribed = false;
        loop {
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
                        match decode_card(&p.topic, &p.payload) {
                            Some(CardChange::Updated(card)) => {
                                cards.insert(card.identity(), *card);
                            }
                            Some(CardChange::Removed(identity)) => {
                                cards.remove(&identity);
                            }
                            None => {}
                        }
                    }
                    _ => {}
                },
            }
        }
        let _ = client.disconnect().await;
        Ok(cards.into_values().collect())
    }
}

#[async_trait]
impl crate::ports::CardBus for MqttCards {
    async fn cards(&self) -> anyhow::Result<Vec<koine_protocol::AgentCard>> {
        self.read_cards(vec![format!(
            "{}/+/agents/+/card",
            koine_protocol::topics::ROOT
        )])
        .await
    }

    async fn cards_of(
        &self,
        identities: &[koine_protocol::AgentIdentity],
    ) -> anyhow::Result<Vec<koine_protocol::AgentCard>> {
        let mut cards = Vec::new();
        for batch in identities.chunks(CARDS_BATCH) {
            let topics = batch
                .iter()
                .map(|id| koine_protocol::Topics::new(id.namespace().clone()).card(id.agent_id()))
                .collect();
            cards.extend(self.read_cards(topics).await?);
        }
        Ok(cards)
    }

    async fn card(
        &self,
        identity: &koine_protocol::AgentIdentity,
    ) -> anyhow::Result<Option<koine_protocol::AgentCard>> {
        let topics = koine_protocol::Topics::new(identity.namespace().clone());
        Ok(self
            .read_cards(vec![topics.card(identity.agent_id())])
            .await?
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
