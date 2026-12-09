//! Operational events: bridges report about themselves, koined records
//! what the broker asks it to authorize, and administrators read them.
//! Recording never slows the broker or a bridge: when a queue is full the
//! event is dropped and counted.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use std::collections::HashMap;

use chrono::{DateTime, Duration, Utc};
use koine_protocol::telemetry::{Batch, MAX_BATCH};
use koine_protocol::{AgentIdentity, Group, GroupName, Namespace};
use tokio::sync::mpsc;

use crate::domain::rate::{Limiter, Rate};
use crate::domain::telemetry::{
    Counters, EventQuery, MAX_EXPORT, Publish, Rollup, StoredEvent, roll_up,
};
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
    account_key: [u8; 32],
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
            account_key: [0; 32],
        }
    }

    /// Keys client accounts with `key`: koined stores an HMAC of the
    /// account a bridge reports, so the stored value cannot be checked
    /// against a guessed account without the key.
    #[must_use]
    pub fn with_account_key(mut self, key: [u8; 32]) -> Self {
        self.account_key = key;
        self
    }

    /// What koined stores for the account `reported` by a bridge.
    fn stored_account(&self, reported: &str) -> String {
        use hmac::{KeyInit, Mac};
        let mut mac =
            hmac::Hmac::<sha2::Sha256>::new_from_slice(&self.account_key).expect("any key length");
        mac.update(reported.as_bytes());
        hex::encode(&mac.finalize().into_bytes()[..16])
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
        for row in &mut rows {
            if let Some(account) = row.data.get_mut("account")
                && let Some(reported) = account.as_str()
            {
                *account = serde_json::Value::String(self.stored_account(reported));
            }
        }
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

    /// Events matching `query` (its limit ignored), oldest first: the
    /// newest [`MAX_EXPORT`] when more match. Also whether more matched.
    pub fn export(&self, mut query: EventQuery) -> Result<(Vec<StoredEvent>, bool), StoreError> {
        let mut events = Vec::new();
        query.limit = MAX_QUERY_LIMIT;
        loop {
            let page = self.log.query_events(&query)?;
            let Some(last) = page.last() else { break };
            query.before_id = Some(last.id);
            let full = page.len() == MAX_QUERY_LIMIT as usize;
            events.extend(page);
            if events.len() > MAX_EXPORT || !full {
                break;
            }
        }
        let truncated = events.len() > MAX_EXPORT;
        events.truncate(MAX_EXPORT);
        events.reverse();
        Ok((events, truncated))
    }

    /// What agents did in the last `window`, added up by host and by group.
    /// `agents` are the known agents and their host; `groups`, every
    /// working group.
    pub fn summary(
        &self,
        window: Window,
        agents: &[(AgentIdentity, String)],
        groups: &[(Namespace, Group)],
    ) -> Result<Summary, StoreError> {
        let until = self.clock.now();
        let since = until - window.duration();
        let per_agent = self.log.event_counters(since)?;
        let mut total = Counters::default();
        for counters in per_agent.values() {
            total.add(counters);
        }
        let hosts: Vec<(AgentIdentity, Vec<String>)> = agents
            .iter()
            .map(|(agent, host)| (agent.clone(), vec![host.clone()]))
            .collect();
        let mut in_groups: HashMap<AgentIdentity, Vec<(Namespace, GroupName)>> = HashMap::new();
        for (ns, group) in groups {
            for member in &group.members {
                in_groups
                    .entry(AgentIdentity::new(ns.clone(), member.clone()))
                    .or_default()
                    .push((ns.clone(), group.name.clone()));
            }
        }
        let mut in_groups: Vec<_> = in_groups.into_iter().collect();
        in_groups.sort_by_key(|(agent, _)| agent.to_string());
        Ok(Summary {
            window,
            since,
            until,
            total,
            hosts: roll_up(&per_agent, &hosts),
            groups: roll_up(&per_agent, &in_groups),
        })
    }

    /// Quota spend, pauses, deliveries and messages of the last `window`.
    /// `groups`, every working group: each message pair gets the groups its
    /// two agents share.
    pub fn usage(
        &self,
        window: Window,
        groups: &[(Namespace, Group)],
    ) -> Result<UsageReport, StoreError> {
        let until = self.clock.now();
        let since = until - window.duration();
        let usage = crate::domain::usage::usage(&self.log.usage_rows(since)?, since, until);
        let pair_groups = usage
            .pairs
            .iter()
            .map(|pair| {
                let Some(to) = &pair.to else {
                    return Vec::new();
                };
                groups
                    .iter()
                    .filter(|(ns, group)| {
                        ns == pair.from.namespace()
                            && group.members.contains(pair.from.agent_id())
                            && group.members.contains(to.agent_id())
                    })
                    .map(|(_, group)| group.name.clone())
                    .collect()
            })
            .collect();
        Ok(UsageReport {
            window,
            since,
            until,
            usage,
            pair_groups,
        })
    }

    /// The client account each agent reported last within `window` (the
    /// stored HMAC).
    pub fn latest_accounts(
        &self,
        window: Window,
    ) -> Result<std::collections::HashMap<AgentIdentity, String>, StoreError> {
        let since = self.clock.now() - window.duration();
        let mut latest: std::collections::HashMap<AgentIdentity, (DateTime<Utc>, String)> =
            std::collections::HashMap::new();
        for r in self.log.usage_rows(since)?.readings {
            let Some(account) = r.account else { continue };
            let entry = latest.entry(r.agent).or_insert((r.at, account.clone()));
            if r.at >= entry.0 {
                *entry = (r.at, account);
            }
        }
        Ok(latest.into_iter().map(|(a, (_, acc))| (a, acc)).collect())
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

/// Time windows the summary offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Window {
    /// The last hour.
    Hour,
    /// The last 24 hours.
    Day,
    /// The last 7 days.
    Week,
    /// The last 30 days.
    Month,
}

impl Window {
    /// From `1h`, `24h`, `7d` or `30d`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "1h" => Some(Self::Hour),
            "24h" => Some(Self::Day),
            "7d" => Some(Self::Week),
            "30d" => Some(Self::Month),
            _ => None,
        }
    }

    /// Its name, as parsed.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hour => "1h",
            Self::Day => "24h",
            Self::Week => "7d",
            Self::Month => "30d",
        }
    }

    /// How long it is.
    pub fn duration(self) -> Duration {
        match self {
            Self::Hour => Duration::hours(1),
            Self::Day => Duration::hours(24),
            Self::Week => Duration::days(7),
            Self::Month => Duration::days(30),
        }
    }
}

/// Counters of a time window, in all and by host and group.
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    /// The window.
    pub window: Window,
    /// Its start.
    pub since: DateTime<Utc>,
    /// Its end (now).
    pub until: DateTime<Utc>,
    /// Every agent with events, including ones no longer enrolled.
    pub total: Counters,
    /// By host of the known agents.
    pub hosts: Vec<Rollup<String>>,
    /// By working group.
    pub groups: Vec<Rollup<(Namespace, GroupName)>>,
}

/// Usage of a time window.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageReport {
    /// The window.
    pub window: Window,
    /// Its start.
    pub since: DateTime<Utc>,
    /// Its end (now).
    pub until: DateTime<Utc>,
    /// What was worked out.
    pub usage: crate::domain::usage::Usage,
    /// For each of `usage.pairs`, the working groups both agents are in.
    pub pair_groups: Vec<Vec<GroupName>>,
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
