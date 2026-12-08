//! Quota reserves: the share of each window agents leave for the user, one
//! per client. Bridges read them; administrators change them; and koined
//! wakes a paused agent when its quota resets, so its first fresh reading
//! can confirm it.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use koine_protocol::reserve::CLIENTS;
use koine_protocol::{AgentCard, AgentIdentity, QuotaReserve, QuotaReserves};

use crate::app::audit::record;
use crate::app::live::LiveCards;
use crate::app::operator::Operator;
use crate::domain::audit::{AuditAction, AuditEvent};
use crate::ports::{Clock, ReserveStore, Store, StoreError};

/// Why a reserve was not changed.
#[derive(Debug, thiserror::Error)]
pub enum ReserveError {
    /// Not a client koine reads quota from.
    #[error("unknown client {0}: the reserve applies to {CLIENTS:?}")]
    UnknownClient(String),
    /// Out of range.
    #[error(
        "each reserve is a fraction from 0 to {}",
        koine_protocol::reserve::MAX_RESERVE
    )]
    Invalid,
    /// Storage failed.
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Reads and changes the reserves.
pub struct Reserves {
    store: Arc<dyn ReserveStore>,
    audit: Arc<dyn Store>,
    clock: Arc<dyn Clock>,
}

impl Reserves {
    /// Reserves in `store`, changes audited in `audit`.
    pub fn new(store: Arc<dyn ReserveStore>, audit: Arc<dyn Store>, clock: Arc<dyn Clock>) -> Self {
        Self {
            store,
            audit,
            clock,
        }
    }

    /// The reserve of every client, the default where none was set.
    pub fn all(&self) -> Result<QuotaReserves, StoreError> {
        let stored = self.store.quota_reserves()?;
        Ok(QuotaReserves {
            reserves: CLIENTS
                .iter()
                .map(|c| ((*c).to_owned(), stored.get(*c).copied().unwrap_or_default()))
                .collect(),
        })
    }

    /// Sets `client`'s reserve on behalf of administrator `by`.
    pub fn set(&self, by: &str, client: &str, reserve: QuotaReserve) -> Result<(), ReserveError> {
        if !CLIENTS.contains(&client) {
            return Err(ReserveError::UnknownClient(client.to_owned()));
        }
        if !reserve.is_valid() {
            return Err(ReserveError::Invalid);
        }
        let now = self.clock.now();
        self.store.set_quota_reserve(client, reserve, now, by)?;
        record(
            &*self.audit,
            &AuditEvent::new(now, AuditAction::QuotaReserveChanged, client, by),
        );
        Ok(())
    }
}

/// Starts a turn on an agent with a message from the operator.
#[async_trait]
pub trait Waker: Send + Sync {
    /// Sends `text` to `agent`.
    async fn wake(&self, agent: &AgentIdentity, text: String) -> Result<(), String>;
}

#[async_trait]
impl Waker for Operator {
    async fn wake(&self, agent: &AgentIdentity, text: String) -> Result<(), String> {
        self.send(WAKER, &agent.to_string(), text, Vec::new())
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// Who wakes agents, in the audit log and the conversation.
pub const WAKER: &str = "koined";

/// While a paused agent's reset time is past and it stays paused (its
/// client has not reported a fresh reading yet), it is woken again this
/// often.
pub const WAKE_AGAIN: Duration = Duration::minutes(30);

/// Which paused agents to wake: online, with a reset time that has passed,
/// and not already woken for it in the last [`WAKE_AGAIN`]. `woken` keeps,
/// per agent, the reset time and when it was last woken; agents no longer
/// paused leave it.
pub fn due_wakes(
    cards: &[AgentCard],
    now: DateTime<Utc>,
    woken: &mut HashMap<AgentIdentity, (DateTime<Utc>, DateTime<Utc>)>,
) -> Vec<(AgentIdentity, DateTime<Utc>)> {
    let paused: HashMap<AgentIdentity, DateTime<Utc>> = cards
        .iter()
        .filter(|c| c.online)
        .filter_map(|c| {
            let until = c.quota_pause.as_ref()?.until?;
            Some((AgentIdentity::new(c.namespace.clone(), c.id.clone()), until))
        })
        .collect();
    woken.retain(|agent, _| paused.contains_key(agent));
    let mut due = Vec::new();
    for (agent, until) in paused {
        if until > now {
            continue;
        }
        let again = woken
            .get(&agent)
            .is_none_or(|(at_until, last)| *at_until != until || now - *last >= WAKE_AGAIN);
        if again {
            woken.insert(agent.clone(), (until, now));
            due.push((agent, until));
        }
    }
    due.sort_by_key(|(agent, _)| agent.to_string());
    due
}

/// The message that wakes a paused agent.
pub fn wake_text(until: DateTime<Utc>) -> String {
    format!(
        "Your client's quota was due to reset at {} UTC. Check it with `session_status`: the \
         messages waiting in your inbox are delivered once a fresh reading shows the quota above \
         the reserve.",
        until.format("%H:%M")
    )
}

/// Wakes paused agents whose quota reset, every `every`.
pub async fn wake_at_resets(
    live: Arc<LiveCards>,
    waker: Arc<dyn Waker>,
    clock: Arc<dyn Clock>,
    every: std::time::Duration,
) {
    let mut woken = HashMap::new();
    let mut tick = tokio::time::interval(every);
    loop {
        tick.tick().await;
        for (agent, until) in due_wakes(&live.snapshot(), clock.now(), &mut woken) {
            match waker.wake(&agent, wake_text(until)).await {
                Ok(()) => tracing::info!(%agent, %until, "woke an agent paused for quota"),
                Err(e) => tracing::warn!(%agent, "could not wake an agent paused for quota: {e}"),
            }
        }
    }
}

#[cfg(test)]
mod tests;
