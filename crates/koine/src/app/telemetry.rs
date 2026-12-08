//! The bridge's operational events, sent to koined in batches. Recording
//! never waits: events go to a bounded queue, a background task sends
//! them, and whatever cannot be queued or sent is dropped and counted.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use koine_protocol::telemetry::{Batch, Event};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::ports::{SinkError, TelemetrySink};

/// Events waiting to be sent; past this they are dropped.
pub const QUEUE: usize = 512;
/// Events per batch.
pub const BATCH: usize = 50;
/// Longest an event waits before its batch is sent.
pub const FLUSH_EVERY: Duration = Duration::from_secs(30);
/// Longest wait for koined to take a batch.
pub const SEND_TIMEOUT: Duration = Duration::from_secs(10);

struct Inner {
    tx: mpsc::Sender<Event>,
    dropped: AtomicU64,
    /// koined does not take events (disabled, or an old koined).
    off: AtomicBool,
}

/// Where the bridge records events. Cheap to clone; a disabled one
/// records nothing.
#[derive(Clone, Default)]
pub struct Telemetry(Option<Arc<Inner>>);

impl Telemetry {
    /// Records nothing.
    pub fn disabled() -> Self {
        Self(None)
    }

    /// Records into a queue that a background task sends to `sink`.
    pub fn spawn(sink: Arc<dyn TelemetrySink>) -> (Self, TelemetryTask) {
        Self::spawn_with(sink, QUEUE, BATCH, FLUSH_EVERY)
    }

    /// [`Self::spawn`] with explicit sizes (tests).
    pub fn spawn_with(
        sink: Arc<dyn TelemetrySink>,
        queue: usize,
        batch: usize,
        every: Duration,
    ) -> (Self, TelemetryTask) {
        let (tx, rx) = mpsc::channel(queue);
        let inner = Arc::new(Inner {
            tx,
            dropped: AtomicU64::new(0),
            off: AtomicBool::new(false),
        });
        let (stop, stopped) = oneshot::channel();
        let handle = tokio::spawn(send_loop(inner.clone(), sink, rx, stopped, batch, every));
        (Self(Some(inner)), TelemetryTask { stop, handle })
    }

    /// Queues `event`, or counts it as dropped when the queue is full.
    pub fn record(&self, event: Event) {
        let Some(inner) = &self.0 else { return };
        if inner.off.load(Ordering::Relaxed) {
            return;
        }
        // koined refuses a batch with an invalid event: keep them out.
        if let Err(e) = event.validate(chrono::Utc::now()) {
            tracing::debug!(kind = event.kind(), "telemetry event not sent: {e}");
            return;
        }
        if inner.tx.try_send(event).is_err() {
            inner.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Events dropped and not yet reported to koined.
    pub fn dropped(&self) -> u64 {
        self.0
            .as_ref()
            .map_or(0, |inner| inner.dropped.load(Ordering::Relaxed))
    }
}

/// The background sender.
pub struct TelemetryTask {
    stop: oneshot::Sender<()>,
    handle: JoinHandle<()>,
}

impl TelemetryTask {
    /// Sends what is queued, waiting at most `wait`, and stops.
    pub async fn finish(self, wait: Duration) {
        let _ = self.stop.send(());
        if tokio::time::timeout(wait, self.handle).await.is_err() {
            tracing::debug!("telemetry: gave up sending the last events");
        }
    }
}

async fn send_loop(
    inner: Arc<Inner>,
    sink: Arc<dyn TelemetrySink>,
    mut rx: mpsc::Receiver<Event>,
    mut stopped: oneshot::Receiver<()>,
    batch: usize,
    every: Duration,
) {
    let mut buffer: Vec<Event> = Vec::with_capacity(batch);
    let mut tick = tokio::time::interval(every);
    tick.tick().await;
    loop {
        let room = batch.saturating_sub(buffer.len()).max(1);
        let flush = tokio::select! {
            n = rx.recv_many(&mut buffer, room) => {
                if n == 0 {
                    break;
                }
                buffer.len() >= batch
            }
            _ = tick.tick() => true,
            _ = &mut stopped => {
                while let Ok(event) = rx.try_recv() {
                    buffer.push(event);
                }
                while !buffer.is_empty() || inner.dropped.load(Ordering::Relaxed) > 0 {
                    let rest = buffer.split_off(buffer.len().min(batch));
                    if !send(&inner, &*sink, std::mem::replace(&mut buffer, rest)).await {
                        break;
                    }
                }
                return;
            }
        };
        if flush
            && (!buffer.is_empty() || inner.dropped.load(Ordering::Relaxed) > 0)
            && !send(&inner, &*sink, std::mem::take(&mut buffer)).await
            && inner.off.load(Ordering::Relaxed)
        {
            return;
        }
    }
}

/// Sends one batch. On failure its events count as dropped, to be reported
/// with the next batch. Returns whether koined took it.
async fn send(inner: &Inner, sink: &dyn TelemetrySink, events: Vec<Event>) -> bool {
    let batch = Batch {
        dropped: inner.dropped.swap(0, Ordering::Relaxed),
        events,
    };
    let lost = batch.events.len() as u64 + batch.dropped;
    match tokio::time::timeout(SEND_TIMEOUT, sink.send(&batch)).await {
        Ok(Ok(())) => true,
        Ok(Err(SinkError::Disabled)) => {
            tracing::info!("koined does not take telemetry: not sending events");
            inner.off.store(true, Ordering::Relaxed);
            false
        }
        Ok(Err(SinkError::Failed(e))) => {
            tracing::debug!("telemetry batch not sent: {e}");
            inner.dropped.fetch_add(lost, Ordering::Relaxed);
            false
        }
        Err(_) => {
            tracing::debug!("telemetry batch timed out");
            inner.dropped.fetch_add(lost, Ordering::Relaxed);
            false
        }
    }
}

#[cfg(test)]
mod tests;
