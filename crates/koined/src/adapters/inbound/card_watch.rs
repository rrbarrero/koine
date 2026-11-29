//! Follows the retained agent cards on the broker with the internal
//! account and feeds [`LiveCards`]. Reconnects forever with backoff.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use koine_protocol::AgentIdentity;
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};
use tokio::time::Instant;

use crate::adapters::card_codec::decode_card;
use crate::app::live::{CardChange, LiveCards};

/// After a (re)subscription, retained cards stop arriving after this long
/// without one; then cards not resent are known to be gone.
const RESYNC_QUIET: Duration = Duration::from_millis(1500);
/// Backoff bounds between failed connections.
const BACKOFF_MIN: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);

/// Broker access of the watcher.
pub struct CardWatch {
    /// Broker host on the internal network.
    pub host: String,
    /// Plain MQTT port.
    pub port: u16,
    /// Internal account.
    pub username: String,
    /// Its password.
    pub password: String,
}

impl CardWatch {
    /// Runs forever, keeping `live` in step with the broker.
    pub async fn run(self, live: Arc<LiveCards>) {
        let id = format!(
            "koined:watch-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..12]
        );
        let mut opts = MqttOptions::new(id, self.host.clone(), self.port);
        opts.set_clean_session(true);
        opts.set_keep_alive(Duration::from_secs(30));
        opts.set_credentials(self.username.clone(), self.password.clone());
        opts.set_max_packet_size(1024 * 1024, 1024 * 1024);
        let (client, mut eventloop) = AsyncClient::new(opts, 16);
        let filter = format!("{}/+/agents/+/card", koine_protocol::topics::ROOT);
        let mut backoff = BACKOFF_MIN;
        // Cards seen since the last subscription, until it goes quiet.
        let mut resync: Option<HashSet<AgentIdentity>> = None;
        let mut quiet_at: Option<Instant> = None;
        loop {
            let polled = match quiet_at {
                Some(at) => tokio::time::timeout_at(at, eventloop.poll()).await.ok(),
                None => Some(eventloop.poll().await),
            };
            let Some(event) = polled else {
                if let Some(present) = resync.take() {
                    live.retain_only(&present);
                }
                quiet_at = None;
                continue;
            };
            match event {
                Ok(Event::Incoming(Packet::ConnAck(_))) => {
                    backoff = BACKOFF_MIN;
                    resync = Some(HashSet::new());
                    quiet_at = None;
                    if let Err(e) = client.subscribe(filter.clone(), QoS::AtLeastOnce).await {
                        tracing::warn!("card watch could not subscribe: {e}");
                    }
                }
                Ok(Event::Incoming(Packet::SubAck(_))) => {
                    quiet_at = Some(Instant::now() + RESYNC_QUIET);
                }
                Ok(Event::Incoming(Packet::Publish(p))) => {
                    if let Some(change) = decode_card(&p.topic, &p.payload) {
                        if let (Some(seen), CardChange::Updated(card)) = (&mut resync, &change) {
                            seen.insert(card.identity());
                            quiet_at = Some(Instant::now() + RESYNC_QUIET);
                        }
                        live.apply(change);
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!("card watch disconnected: {e}; retrying in {backoff:?}");
                    resync = None;
                    quiet_at = None;
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(BACKOFF_MAX);
                }
            }
        }
    }
}
