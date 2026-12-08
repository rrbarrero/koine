//! Follows the retained agent cards on the broker with the internal
//! account and feeds [`LiveCards`]. Reconnects forever with backoff.
//!
//! A (re)subscription gets the retained cards again, but the broker hands a
//! new subscription only what fits the subscriber's queue and drops the
//! rest. Once that first burst is quiet, the watcher subscribes the exact
//! card topics of every card it expected and did not get, a batch at a
//! time, on the same connection: what the broker sends there comes before
//! any later change, so nothing older overwrites something newer.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use koine_protocol::AgentIdentity;
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS, SubscribeFilter};
use tokio::time::Instant;

use crate::adapters::card_codec::decode_card;
use crate::adapters::outbound::mqtt::card_batches;
use crate::app::live::{CardChange, LiveCards};
use crate::app::roster::CardReads;

/// After a (re)subscription, retained cards stop arriving after this long
/// without one.
const RESYNC_QUIET: Duration = Duration::from_millis(1500);
/// The same for a batch of exact card topics.
const BATCH_QUIET: Duration = Duration::from_millis(500);
/// Backoff bounds between failed connections.
const BACKOFF_MIN: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);

/// The identities whose cards should be on the broker.
pub type Expected = Box<dyn Fn() -> anyhow::Result<Vec<AgentIdentity>> + Send + Sync>;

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

/// Where a resync stands.
enum Resync {
    /// Nothing to do.
    Idle,
    /// The wildcard's retained cards are arriving.
    Burst,
    /// Fetching missed cards: `current` is subscribed, `next` waits.
    /// `pending` are the topics of `current` that sent nothing yet: each
    /// holds at most one retained card, so none left ends the batch.
    Fill {
        current: Vec<String>,
        pending: HashSet<String>,
        next: VecDeque<Vec<String>>,
    },
    /// Done: cards not seen are gone.
    Done,
}

impl CardWatch {
    /// Runs forever, keeping `live` in step with the broker. `expected`
    /// lists the cards it should find; misses are counted in `reads`.
    pub async fn run(self, live: Arc<LiveCards>, expected: Expected, reads: Arc<CardReads>) {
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
        let mut resync = Resync::Idle;
        // Cards seen since the last subscription, and how many of them only
        // the exact topics brought.
        let mut seen: HashSet<AgentIdentity> = HashSet::new();
        let mut missed = 0;
        let mut quiet_at: Option<Instant> = None;
        loop {
            let polled = match quiet_at {
                Some(at) => tokio::time::timeout_at(at, eventloop.poll()).await.ok(),
                None => Some(eventloop.poll().await),
            };
            let Some(event) = polled else {
                quiet_at = None;
                resync = match std::mem::replace(&mut resync, Resync::Idle) {
                    Resync::Burst => match expected() {
                        Ok(mut wanted) => {
                            wanted.extend(live.snapshot().iter().map(|c| c.identity()));
                            wanted.sort();
                            wanted.dedup();
                            wanted.retain(|id| !seen.contains(id));
                            missed = 0;
                            next_batch(&client, card_batches(&wanted).into()).await
                        }
                        // Keep what is shown rather than drop cards the
                        // burst may have missed.
                        Err(e) => {
                            tracing::warn!("card watch could not list the agents: {e:#}");
                            Resync::Idle
                        }
                    },
                    Resync::Fill { current, next, .. } => {
                        // One request per topic, more than the client's
                        // queue holds: send them while the loop runs.
                        let unsubscriber = client.clone();
                        tokio::spawn(async move {
                            for topic in current {
                                if let Err(e) = unsubscriber.unsubscribe(topic).await {
                                    tracing::warn!("card watch could not unsubscribe: {e}");
                                }
                            }
                        });
                        next_batch(&client, next).await
                    }
                    other => other,
                };
                if let Resync::Done = resync {
                    resync = Resync::Idle;
                    reads.record("card watch", missed);
                    live.retain_only(&std::mem::take(&mut seen));
                }
                continue;
            };
            match event {
                Ok(Event::Incoming(Packet::ConnAck(_))) => {
                    backoff = BACKOFF_MIN;
                    resync = Resync::Burst;
                    seen.clear();
                    quiet_at = None;
                    if let Err(e) = client.subscribe(filter.clone(), QoS::AtLeastOnce).await {
                        tracing::warn!("card watch could not subscribe: {e}");
                    }
                }
                Ok(Event::Incoming(Packet::SubAck(_))) => {
                    quiet_at = match resync {
                        Resync::Burst => Some(Instant::now() + RESYNC_QUIET),
                        Resync::Fill { ref pending, .. } if pending.is_empty() => {
                            Some(Instant::now())
                        }
                        Resync::Fill { .. } => Some(Instant::now() + BATCH_QUIET),
                        Resync::Idle | Resync::Done => None,
                    };
                }
                Ok(Event::Incoming(Packet::Publish(p))) => {
                    if let Some(change) = decode_card(&p.topic, &p.payload) {
                        if let CardChange::Updated(card) = &change {
                            match resync {
                                Resync::Burst => {
                                    seen.insert(card.identity());
                                    quiet_at = Some(Instant::now() + RESYNC_QUIET);
                                }
                                Resync::Fill {
                                    ref mut pending, ..
                                } => {
                                    if seen.insert(card.identity()) && p.retain {
                                        missed += 1;
                                    }
                                    // The topic's retained card came; the
                                    // live wildcard sends others too.
                                    if pending.remove(p.topic.as_str()) && pending.is_empty() {
                                        quiet_at = Some(Instant::now());
                                    } else if quiet_at.is_some() {
                                        quiet_at = Some(Instant::now() + BATCH_QUIET);
                                    }
                                }
                                Resync::Idle | Resync::Done => {}
                            }
                        }
                        live.apply(change);
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!("card watch disconnected: {e}; retrying in {backoff:?}");
                    resync = Resync::Idle;
                    seen.clear();
                    quiet_at = None;
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(BACKOFF_MAX);
                }
            }
        }
    }
}

/// Subscribes the next batch of exact card topics; `Done` when none is
/// left, `Idle` (keep every card) if the subscription fails.
async fn next_batch(client: &AsyncClient, mut batches: VecDeque<Vec<String>>) -> Resync {
    let Some(current) = batches.pop_front() else {
        return Resync::Done;
    };
    let filters = current
        .iter()
        .map(|t| SubscribeFilter::new(t.clone(), QoS::AtLeastOnce));
    if let Err(e) = client.subscribe_many(filters).await {
        tracing::warn!("card watch could not subscribe: {e}");
        return Resync::Idle;
    }
    Resync::Fill {
        pending: current.iter().cloned().collect(),
        current,
        next: batches,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{MANY_CARDS, broker, retain_many_cards};

    #[tokio::test]
    async fn the_watch_fetches_the_cards_its_subscription_missed() {
        let port = broker().await;
        let identities = retain_many_cards(port).await;
        let live = Arc::new(LiveCards::default());
        let reads = Arc::new(CardReads::default());
        let watch = CardWatch {
            host: "127.0.0.1".into(),
            port,
            username: "koined".into(),
            password: "x".into(),
        };
        let started = Instant::now();
        tokio::spawn(watch.run(
            live.clone(),
            Box::new(move || Ok(identities.clone())),
            reads.clone(),
        ));
        let mut shown = 0;
        for _ in 0..500 {
            shown = live.snapshot().len();
            if shown == MANY_CARDS && reads.short() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(shown, MANY_CARDS);
        // The one batch ends when its last card comes, not after a quiet
        // wait of its own.
        assert!(
            started.elapsed() < RESYNC_QUIET + BATCH_QUIET - Duration::from_millis(150),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(reads.short(), 1, "the short read is counted");
        assert!(reads.missed() > 0);
    }
}
