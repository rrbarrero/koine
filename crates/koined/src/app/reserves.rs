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
            ignore_until: None,
        })
    }

    /// What a bridge reads: every reserve and its own agent's override.
    pub fn for_agent(&self, agent: &AgentIdentity) -> Result<QuotaReserves, StoreError> {
        let mut reserves = self.all()?;
        reserves.ignore_until = self
            .overrides()?
            .into_iter()
            .find_map(|(who, until)| (&who == agent).then_some(until));
        Ok(reserves)
    }

    /// Agents that ignore the reserve now, and until when.
    pub fn overrides(&self) -> Result<Vec<(AgentIdentity, DateTime<Utc>)>, StoreError> {
        self.store.quota_overrides(self.clock.now())
    }

    /// Lets `agent` ignore the reserve until its pause ends (`pause_until`,
    /// when still ahead) or for [`OVERRIDE_CAP`]. Returns until when.
    pub fn ignore(
        &self,
        by: &str,
        agent: &AgentIdentity,
        pause_until: Option<DateTime<Utc>>,
    ) -> Result<DateTime<Utc>, StoreError> {
        let now = self.clock.now();
        let until = pause_until
            .filter(|until| *until > now)
            .unwrap_or(now + OVERRIDE_CAP);
        self.store.set_quota_override(agent, until, now, by)?;
        record(
            &*self.audit,
            &AuditEvent::new(now, AuditAction::QuotaOverrideSet, agent.to_string(), by),
        );
        Ok(until)
    }

    /// Ends `agent`'s override. Whether one was running.
    pub fn stop_ignoring(&self, by: &str, agent: &AgentIdentity) -> Result<bool, StoreError> {
        let now = self.clock.now();
        let running = self.store.clear_quota_override(agent, now)?;
        if running {
            record(
                &*self.audit,
                &AuditEvent::new(
                    now,
                    AuditAction::QuotaOverrideCleared,
                    agent.to_string(),
                    by,
                ),
            );
        }
        Ok(running)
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

/// Longest an override lasts when the agent's pause gives no end.
pub const OVERRIDE_CAP: Duration = Duration::hours(24);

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

/// The message that wakes a paused agent, naming the subtask that waits
/// for it, if any.
pub fn wake_text(until: DateTime<Utc>, subtask: Option<&str>) -> String {
    let work = subtask.map_or_else(String::new, |id| {
        format!(
            " Subtask {id} is still yours and paused: once your quota is back it goes on, \
             unless the coordinator gave it to someone else meanwhile (get_subtask says)."
        )
    });
    format!(
        "Your client's quota was due to reset at {} UTC. Check it with `session_status`: the \
         messages waiting in your inbox are delivered once a fresh reading shows the quota above \
         the reserve.{work}",
        until.format("%H:%M")
    )
}

/// Wakes paused agents whose quota reset, every `every`.
pub async fn wake_at_resets(
    live: Arc<LiveCards>,
    waker: Arc<dyn Waker>,
    clock: Arc<dyn Clock>,
    every: std::time::Duration,
    work: Option<Arc<dyn crate::app::tasks::quota::PausedWork>>,
) {
    let mut woken = HashMap::new();
    let mut tick = tokio::time::interval(every);
    loop {
        tick.tick().await;
        for (agent, until) in due_wakes(&live.snapshot(), clock.now(), &mut woken) {
            let subtask = work.as_ref().and_then(|w| w.paused_subtask(&agent));
            match waker
                .wake(&agent, wake_text(until, subtask.as_deref()))
                .await
            {
                Ok(()) => tracing::info!(%agent, %until, "woke an agent paused for quota"),
                Err(e) => tracing::warn!(%agent, "could not wake an agent paused for quota: {e}"),
            }
        }
    }
}

#[cfg(test)]
mod tests;
