//! Listens on the operator's inbox in every namespace with the internal
//! account and hands each message to [`Operator`], and relays the screens
//! launchers publish. The session is
//! persistent, so the broker keeps replies that arrive while koined
//! restarts. Reconnects forever with backoff.

use std::sync::Arc;
use std::time::Duration;

use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};

use crate::app::operator::Operator;

/// Fixed client id: the broker keeps the session's queue under it.
const CLIENT_ID: &str = "koined:operator";
/// Backoff bounds between failed connections.
const BACKOFF_MIN: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);

/// Broker access of the listener.
pub struct OperatorLink {
    /// Broker host on the internal network.
    pub host: String,
    /// Plain MQTT port.
    pub port: u16,
    /// Internal account.
    pub username: String,
    /// Its password.
    pub password: String,
}

impl OperatorLink {
    /// Runs forever. After each connection it also makes sure the
    /// operator's cards are on the bus.
    pub async fn run(self, operator: Arc<Operator>) {
        let mut opts = MqttOptions::new(CLIENT_ID, self.host.clone(), self.port);
        opts.set_clean_session(false);
        opts.set_keep_alive(Duration::from_secs(30));
        opts.set_credentials(self.username.clone(), self.password.clone());
        opts.set_max_packet_size(1024 * 1024, 1024 * 1024);
        let (client, mut eventloop) = AsyncClient::new(opts, 16);
        let filter = format!(
            "{}/+/agents/{}/inbox",
            koine_protocol::topics::ROOT,
            koine_protocol::OPERATOR_ID
        );
        // Launchers' screens: only while watched, never queued.
        let screens = format!("{}/+/agents/+/screen", koine_protocol::topics::ROOT);
        let mut backoff = BACKOFF_MIN;
        loop {
            match eventloop.poll().await {
                Ok(Event::Incoming(Packet::ConnAck(_))) => {
                    backoff = BACKOFF_MIN;
                    if let Err(e) = client.subscribe(filter.clone(), QoS::AtLeastOnce).await {
                        tracing::warn!("operator link could not subscribe: {e}");
                    }
                    if let Err(e) = client.subscribe(screens.clone(), QoS::AtMostOnce).await {
                        tracing::warn!("operator link could not subscribe to screens: {e}");
                    }
                    let operator = operator.clone();
                    tokio::spawn(async move {
                        // Let the card watch catch up before comparing.
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        if let Err(e) = operator.ensure_cards().await {
                            tracing::warn!("could not publish the operator's cards: {e:#}");
                        }
                    });
                }
                Ok(Event::Incoming(Packet::Publish(p))) => {
                    if p.topic.ends_with("/screen") {
                        operator.receive_screen(&p.topic, &p.payload);
                    } else {
                        operator.receive(&p.topic, &p.payload);
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!("operator link disconnected: {e}; retrying in {backoff:?}");
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(BACKOFF_MAX);
                }
            }
        }
    }
}
