//! Operational events: bridges report about themselves, koined records
//! what the broker asks it to authorize, and administrators read them.
//! Recording never slows the broker or a bridge: when a queue is full the
//! event is dropped and counted.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use chrono::Duration;
use koine_protocol::AgentIdentity;
use koine_protocol::telemetry::{Batch, MAX_BATCH};
use tokio::sync::mpsc;

use crate::domain::rate::{Limiter, Rate};
use crate::domain::telemetry::{EventQuery, Publish, StoredEvent};
use crate::ports::{Clock, EventLog, StoreError};

/// Events one agent may report per minute, after a burst.
pub const EVENTS_PER_AGENT: Rate = Rate {
    per_minute: 120.0,
    burst: 300.0,
};

/// Broker events waiting to be written; past this they are dropped.
pub const BROKER_QUEUE: usize = 4096;

/// Broker events written per transaction.
const BROKER_WRITE_BATCH: usize = 256;

/// Most events one query returns.
pub const MAX_QUERY_LIMIT: u32 = 1000;

/// How events are kept.
#[derive(Debug, Clone, Copy)]
pub struct Retention {
    /// Events older than this go.
    pub max_age: Duration,
    /// At most this many events are kept.
    pub max_rows: u64,
}

impl Default for Retention {
    fn default() -> Self {
        Self {
            max_age: Duration::days(30),
            max_rows: 200_000,
        }
    }
}

/// Why a batch was refused.
#[derive(Debug, thiserror::Error)]
pub enum IngestError {
    /// This koined does not take events.
    #[error("telemetry is disabled")]
    Disabled,
    /// The agent reported too much; retry after the seconds given.
    #[error("telemetry rate limit")]
    RateLimited(u64),
    /// More than [`MAX_BATCH`] events.
    #[error("at most {MAX_BATCH} events per batch")]
    TooLarge,
    /// An event failed validation.
    #[error("event {index}: {reason}")]
    Invalid {
        /// Position in the batch.
        index: usize,
        /// What is wrong.
        reason: koine_protocol::telemetry::InvalidEvent,
    },
    /// Storage failed.
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Takes bridges' batches, records broker events and answers queries.
pub struct Telemetry {
    log: Arc<dyn EventLog>,
    clock: Arc<dyn Clock>,
    enabled: bool,
    retention: Retention,
    limiter: Mutex<Limiter>,
    accepted: AtomicU64,
    reported_lost: AtomicU64,
}

impl Telemetry {
    /// Telemetry over `log`. With `enabled` false, bridges' batches are
    /// refused (broker events have their own [`BrokerEvents`]).
    pub fn new(
        log: Arc<dyn EventLog>,
        clock: Arc<dyn Clock>,
        enabled: bool,
        retention: Retention,
    ) -> Self {
        Self {
            log,
            clock,
            enabled,
            retention,
            limiter: Mutex::new(Limiter::new(EVENTS_PER_AGENT)),
            accepted: AtomicU64::new(0),
            reported_lost: AtomicU64::new(0),
        }
    }

    /// Whether koined takes events.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Stores `agent`'s batch. The whole batch is refused if any event is
    /// invalid. Returns how many events were stored.
    pub fn ingest(&self, agent: &AgentIdentity, batch: &Batch) -> Result<usize, IngestError> {
        if !self.enabled {
            return Err(IngestError::Disabled);
        }
        if batch.events.len() > MAX_BATCH {
            return Err(IngestError::TooLarge);
        }
        let now = self.clock.now();
        for (index, event) in batch.events.iter().enumerate() {
            event
                .validate(now)
                .map_err(|reason| IngestError::Invalid { index, reason })?;
        }
        let cost = batch.events.len().max(1) as f64;
        self.limiter
            .lock()
            .expect("telemetry limiter")
            .take_n(&agent.to_string(), cost, now)
            .map_err(IngestError::RateLimited)?;
        let mut rows: Vec<StoredEvent> = batch
            .events
            .iter()
            .map(|e| StoredEvent::from_bridge(agent, e, now))
            .collect();
        if batch.dropped > 0 {
            rows.push(StoredEvent::lost(agent, batch.dropped, now));
            self.reported_lost
                .fetch_add(batch.dropped, Ordering::Relaxed);
        }
        self.log.append_events(&rows)?;
        self.accepted
            .fetch_add(batch.events.len() as u64, Ordering::Relaxed);
        Ok(batch.events.len())
    }

    /// Events matching `query`, newest first, at most [`MAX_QUERY_LIMIT`].
    pub fn query(&self, mut query: EventQuery) -> Result<Vec<StoredEvent>, StoreError> {
        query.limit = query.limit.clamp(1, MAX_QUERY_LIMIT);
        self.log.query_events(&query)
    }

    /// Applies the retention. Returns how many events went.
    pub fn prune(&self) -> Result<u64, StoreError> {
        let before = self.clock.now() - self.retention.max_age;
        let gone = self.log.prune_events(before, self.retention.max_rows)?;
        let mut limiter = self.limiter.lock().expect("telemetry limiter");
        limiter.forget_idle(self.clock.now() - Duration::hours(1));
        Ok(gone)
    }

    /// Value of `koined_telemetry_events_total`: bridge events stored.
    pub fn accepted(&self) -> u64 {
        self.accepted.load(Ordering::Relaxed)
    }

    /// Value of `koined_telemetry_bridge_lost_total`: events bridges said
    /// they dropped.
    pub fn reported_lost(&self) -> u64 {
        self.reported_lost.load(Ordering::Relaxed)
    }
}

/// The broker side's queue: [`BrokerEvents::record`] never waits.
#[derive(Clone)]
pub struct BrokerEvents {
    tx: Option<mpsc::Sender<Publish>>,
    dropped: Arc<AtomicU64>,
}

impl BrokerEvents {
    /// A queue that drops everything without counting (telemetry off).
    pub fn disabled() -> Self {
        Self {
            tx: None,
            dropped: Arc::default(),
        }
    }

    /// A queue of `capacity` events written to `log` in the background.
    pub fn spawn(log: Arc<dyn EventLog>, capacity: usize) -> Self {
        let (tx, rx) = mpsc::channel(capacity);
        let dropped = Arc::new(AtomicU64::new(0));
        tokio::spawn(write_broker_events(log, rx, dropped.clone()));
        Self {
            tx: Some(tx),
            dropped,
        }
    }

    /// A queue the caller drains itself (tests).
    pub fn channel(capacity: usize) -> (Self, mpsc::Receiver<Publish>) {
        let (tx, rx) = mpsc::channel(capacity);
        (
            Self {
                tx: Some(tx),
                dropped: Arc::default(),
            },
            rx,
        )
    }

    /// Queues `publish`, or drops it when the queue is full.
    pub fn record(&self, publish: Publish) {
        if let Some(tx) = &self.tx
            && tx.try_send(publish).is_err()
        {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Value of `koined_telemetry_broker_dropped_total`.
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

async fn write_broker_events(
    log: Arc<dyn EventLog>,
    mut rx: mpsc::Receiver<Publish>,
    dropped: Arc<AtomicU64>,
) {
    let mut buffer = Vec::with_capacity(BROKER_WRITE_BATCH);
    while rx.recv_many(&mut buffer, BROKER_WRITE_BATCH).await > 0 {
        let rows: Vec<StoredEvent> = buffer.drain(..).map(|p| StoredEvent::publish(&p)).collect();
        let count = rows.len() as u64;
        let log = log.clone();
        let written = tokio::task::spawn_blocking(move || log.append_events(&rows)).await;
        if !matches!(written, Ok(Ok(()))) {
            dropped.fetch_add(count, Ordering::Relaxed);
            tracing::warn!(count, "could not store broker events");
        }
    }
}

/// Applies the retention now and then every `every`.
pub async fn run_retention(telemetry: Arc<Telemetry>, every: std::time::Duration) {
    let mut tick = tokio::time::interval(every);
    loop {
        tick.tick().await;
        let t = telemetry.clone();
        match tokio::task::spawn_blocking(move || t.prune()).await {
            Ok(Ok(0)) => {}
            Ok(Ok(gone)) => tracing::info!(gone, "telemetry retention removed events"),
            Ok(Err(e)) => tracing::warn!("telemetry retention skipped: {e}"),
            Err(e) => tracing::warn!("telemetry retention failed: {e}"),
        }
    }
}

#[cfg(test)]
mod tests;
