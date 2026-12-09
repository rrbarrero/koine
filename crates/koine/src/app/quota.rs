//! Generic quota reporting for any [`QuotaProvider`]: normalizes snapshots,
//! suppresses noise below threshold, throttles MQTT card updates, and keeps
//! `measured_at` fresh on steady sessions.

use std::sync::Arc;
use std::time::Duration;

use koine_protocol::AgentQuota;
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::app::reserve::QuotaGate;
use crate::app::telemetry::Telemetry;
use crate::ports::{BusPort, QuotaProvider};
use koine_protocol::telemetry::Event;

/// Shortest interval between two MQTT card publications triggered by quota changes.
pub const MIN_PUBLISH_INTERVAL: Duration = Duration::from_secs(15);

/// How often an unchanged quota snapshot refreshes `measured_at` on the card.
pub const HEARTBEAT_INTERVAL_SECS: i64 = 300;

/// Smallest change in a window's `remaining` fraction that triggers a publish (0.5%).
pub const REMAINING_EPSILON: f64 = 0.005;

/// Smallest shift in a window's `resets_at` that counts as a semantic change.
pub const RESET_TOLERANCE_SECS: i64 = 60;

const CHANNEL_CAPACITY: usize = 16;

/// Pure state machine deciding when a quota update should be published.
#[derive(Debug)]
pub struct QuotaTracker {
    min_publish_interval: Duration,
    heartbeat_interval: chrono::Duration,
    last_published: Option<(AgentQuota, Instant)>,
    pending: Option<AgentQuota>,
}

impl Default for QuotaTracker {
    fn default() -> Self {
        Self::new(
            MIN_PUBLISH_INTERVAL,
            chrono::Duration::seconds(HEARTBEAT_INTERVAL_SECS),
        )
    }
}

impl QuotaTracker {
    /// Creates a tracker with custom throttle and heartbeat intervals.
    pub fn new(min_publish_interval: Duration, heartbeat_interval: chrono::Duration) -> Self {
        Self {
            min_publish_interval,
            heartbeat_interval,
            last_published: None,
            pending: None,
        }
    }

    /// Considers a new snapshot at monotonic instant `now`. Returns `Some` when
    /// the snapshot should be published right away; otherwise stores it as
    /// pending if it is significant but inside the throttle window.
    pub fn observe(&mut self, quota: AgentQuota, now: Instant) -> Option<AgentQuota> {
        let norm = quota.normalized()?;
        let Some((last, last_at)) = &self.last_published else {
            self.last_published = Some((norm.clone(), now));
            self.pending = None;
            return Some(norm);
        };
        if norm.measured_at < last.measured_at {
            return None;
        }
        let changed = !last.semantically_similar(&norm, REMAINING_EPSILON, RESET_TOLERANCE_SECS);
        let heartbeat =
            norm.measured_at.signed_duration_since(last.measured_at) >= self.heartbeat_interval;
        if !changed && !heartbeat {
            return None;
        }
        if now.saturating_duration_since(*last_at) >= self.min_publish_interval {
            self.last_published = Some((norm.clone(), now));
            self.pending = None;
            return Some(norm);
        }
        self.pending = Some(norm);
        None
    }

    /// Next instant at which a throttled pending snapshot should be flushed.
    pub fn next_flush_at(&self) -> Option<Instant> {
        self.pending.as_ref()?;
        let (_, last_at) = self.last_published.as_ref()?;
        Some(*last_at + self.min_publish_interval)
    }

    /// Flushes a pending snapshot if the throttle window has elapsed.
    pub fn flush(&mut self, now: Instant) -> Option<AgentQuota> {
        let at = self.next_flush_at()?;
        if now < at {
            return None;
        }
        let next = self.pending.take()?;
        self.last_published = Some((next.clone(), now));
        Some(next)
    }
}

/// Runs `provider` in the background and publishes throttled quota updates
/// on `bus`, reporting each published window to `telemetry`. Every reading
/// goes to `gate` at once, unthrottled.
pub async fn run(
    provider: Box<dyn QuotaProvider>,
    bus: Arc<dyn BusPort>,
    telemetry: Telemetry,
    gate: Option<QuotaGate>,
) {
    run_with_tracker(provider, bus, telemetry, gate, QuotaTracker::default()).await;
}

/// Runs `provider` with a custom [`QuotaTracker`] (useful in tests).
pub async fn run_with_tracker(
    provider: Box<dyn QuotaProvider>,
    bus: Arc<dyn BusPort>,
    telemetry: Telemetry,
    gate: Option<QuotaGate>,
    mut tracker: QuotaTracker,
) {
    let observe = |quota: &AgentQuota| {
        if let (Some(gate), Some(norm)) = (&gate, quota.clone().normalized()) {
            gate.observe(&norm, chrono::Utc::now());
        }
    };
    let (tx, mut rx) = mpsc::channel(CHANNEL_CAPACITY);
    let feeder = tokio::spawn(provider.run(tx));
    loop {
        if let Some(deadline) = tracker.next_flush_at() {
            tokio::select! {
                maybe = rx.recv() => match maybe {
                    Some(quota) => {
                        observe(&quota);
                        if let Some(q) = tracker.observe(quota, Instant::now()) {
                            publish(&bus, &telemetry, q).await;
                        }
                    }
                    None => break,
                },
                () = tokio::time::sleep_until(deadline) => {
                    if let Some(q) = tracker.flush(Instant::now()) {
                        publish(&bus, &telemetry, q).await;
                    }
                }
            }
        } else {
            let Some(quota) = rx.recv().await else {
                break;
            };
            observe(&quota);
            if let Some(q) = tracker.observe(quota, Instant::now()) {
                publish(&bus, &telemetry, q).await;
            }
        }
    }
    feeder.abort();
}

async fn publish(bus: &Arc<dyn BusPort>, telemetry: &Telemetry, quota: AgentQuota) {
    let at = chrono::Utc::now();
    for window in &quota.windows {
        telemetry.record(Event::Quota {
            at,
            window: koine_protocol::telemetry::field(&window.id),
            remaining: window.remaining,
            resets_at: window.resets_at,
            measured_at: quota.measured_at,
            account: quota.account.clone(),
        });
    }
    if let Err(e) = bus.update_quota(Some(quota.for_card())).await {
        tracing::warn!("could not publish quota on agent card: {e:#}");
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use chrono::{DateTime, Utc};
    use koine_protocol::{AgentKind, QuotaWindow};

    use super::*;
    use crate::testing::{FakeBus, card};

    fn ts(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    fn snapshot(remaining: f64, measured: &str) -> AgentQuota {
        AgentQuota {
            source: AgentKind::Antigravity,
            plan: Some("Google AI Pro".into()),
            measured_at: ts(measured),
            windows: vec![
                QuotaWindow::normalized(
                    "gemini-5h",
                    Some("Gemini 5h"),
                    remaining,
                    None,
                    Some(18_000),
                    false,
                )
                .unwrap(),
            ],
            account: None,
        }
    }

    #[test]
    fn first_reading_publishes_immediately_small_delta_suppressed_and_heartbeat_refreshes() {
        let mut tracker = QuotaTracker::default();
        let t0 = Instant::now();

        // First reading goes out immediately.
        let first = tracker
            .observe(snapshot(0.80, "2026-12-06T10:00:00Z"), t0)
            .unwrap();
        assert_eq!(first.windows[0].remaining, 0.80);

        // Delta below epsilon (<0.5%) within heartbeat is ignored.
        assert!(
            tracker
                .observe(
                    snapshot(0.798, "2026-12-06T10:01:00Z"),
                    t0 + Duration::from_secs(60)
                )
                .is_none()
        );
        assert!(tracker.next_flush_at().is_none());

        // Significant change inside throttle window is held pending, then flushed.
        assert!(
            tracker
                .observe(
                    snapshot(0.70, "2026-12-06T10:00:05Z"),
                    t0 + Duration::from_secs(5)
                )
                .is_none()
        );
        let flush_at = tracker.next_flush_at().unwrap();
        assert_eq!(flush_at, t0 + MIN_PUBLISH_INTERVAL);
        assert!(tracker.flush(t0 + Duration::from_secs(10)).is_none());
        let flushed = tracker.flush(flush_at).unwrap();
        assert_eq!(flushed.windows[0].remaining, 0.70);

        // Unchanged reading after heartbeat interval refreshes measured_at.
        let hb = tracker
            .observe(
                snapshot(0.70, "2026-12-06T10:06:00Z"),
                flush_at + Duration::from_secs(300),
            )
            .unwrap();
        assert_eq!(hb.measured_at, ts("2026-12-06T10:06:00Z"));
    }

    struct ChannelProvider(Option<mpsc::Receiver<AgentQuota>>);

    #[async_trait]
    impl QuotaProvider for ChannelProvider {
        async fn run(mut self: Box<Self>, tx: mpsc::Sender<AgentQuota>) {
            let mut rx = self.0.take().unwrap();
            while let Some(q) = rx.recv().await {
                if tx.send(q).await.is_err() {
                    break;
                }
            }
        }
    }

    #[tokio::test]
    async fn reporter_publishes_initial_and_flushes_throttled_change() {
        let bus = Arc::new(FakeBus::new("me", vec![card("me")]));
        let (tx, rx) = mpsc::channel(8);
        let tracker = QuotaTracker::new(Duration::from_millis(50), chrono::Duration::seconds(300));
        let sink = Arc::new(Batches::default());
        let (telemetry, sender) = Telemetry::spawn(sink.clone());
        let task = tokio::spawn(run_with_tracker(
            Box::new(ChannelProvider(Some(rx))),
            bus.clone(),
            telemetry,
            None,
            tracker,
        ));

        // Readings dated now: koined only takes events from the last day.
        let read_at = chrono::Utc::now();
        let first = read_at.to_rfc3339();
        let second = (read_at + chrono::Duration::seconds(1)).to_rfc3339();
        tx.send(snapshot(0.90, &first)).await.unwrap();
        let account = "ab".repeat(32);
        let mut on_account = snapshot(0.60, &second);
        on_account.account = Some(account.clone());
        tx.send(on_account).await.unwrap();
        tokio::time::sleep(Duration::from_millis(120)).await;
        drop(tx);
        task.await.unwrap();

        let updates = bus.quota_updates();
        assert_eq!(updates.len(), 2);
        assert_eq!(updates[0].as_ref().unwrap().windows[0].remaining, 0.90);
        assert_eq!(updates[1].as_ref().unwrap().windows[0].remaining, 0.60);
        // The account goes to koined, never on the card.
        assert_eq!(updates[1].as_ref().unwrap().account, None);

        // Each published window is one event, with the client's reading time.
        sender.finish(Duration::from_secs(5)).await;
        let events: Vec<Event> = sink
            .0
            .lock()
            .unwrap()
            .iter()
            .flat_map(|b| b.events.clone())
            .collect();
        let windows = updates[0].as_ref().unwrap().windows.len();
        assert_eq!(events.len(), 2 * windows);
        let Event::Quota {
            window,
            remaining,
            measured_at,
            account: Some(sent),
            ..
        } = &events[windows]
        else {
            panic!("quota event: {events:?}");
        };
        assert_eq!((window.as_str(), *remaining), ("gemini-5h", 0.60));
        assert_eq!(sent, &account);
        assert_eq!(*measured_at, ts(&second));
    }

    #[derive(Default)]
    struct Batches(std::sync::Mutex<Vec<koine_protocol::telemetry::Batch>>);

    #[async_trait]
    impl crate::ports::TelemetrySink for Batches {
        async fn send(
            &self,
            batch: &koine_protocol::telemetry::Batch,
        ) -> Result<(), crate::ports::SinkError> {
            self.0.lock().unwrap().push(batch.clone());
            Ok(())
        }
    }
}
