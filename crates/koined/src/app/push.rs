//! Notifications to the administrators' devices. [`PushFeed`] follows the
//! same changes the panel's live feed does and queues a notice for each;
//! [`deliver`] sends them. Neither is on the path of an approval or a
//! message: a slow or failing service only delays or loses notifications.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures_util::future::join_all;
use koine_protocol::MessageId;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::mpsc;

use super::confirmations::Confirmations;
use super::operator::{Operator, OperatorError};
use super::proposals::Proposals;
use super::waiting::Waiting;
use crate::domain::operator::{Direction, OperatorMessage};
use crate::domain::push::PushNotice;
use crate::ports::{Clock, DeviceStore, PushError, PushSender};

/// Notices waiting to be sent; more are dropped.
pub const QUEUE: usize = 256;
/// Tries per device and notice.
const TRIES: u32 = 3;
/// First wait between tries; it doubles.
const BACKOFF: Duration = Duration::from_secs(1);
/// Longest wait a service may ask for: the queue stands still meanwhile.
const MAX_WAIT: Duration = Duration::from_secs(10);
/// How often open approvals are read again: some close with no tick (a
/// disabled agent).
const RECHECK: Duration = Duration::from_secs(30);

/// Turns the operator's events into notices.
pub struct PushFeed {
    operator: Arc<Operator>,
    clock: Arc<dyn Clock>,
    messages: broadcast::Receiver<OperatorMessage>,
    ticks: broadcast::Receiver<()>,
    proposals: Option<(Arc<Proposals>, broadcast::Receiver<()>)>,
    /// Proposals open at the last read.
    proposed: HashSet<String>,
    confirmations: Option<Arc<Confirmations>>,
    waiting: Option<(Arc<Waiting>, broadcast::Receiver<()>)>,
    /// Waits at the last read.
    stuck: HashSet<MessageId>,
    /// Approvals open at the last read, and until when.
    open: HashMap<MessageId, DateTime<Utc>>,
    /// Those that do not ring yet, and from when they do.
    later: HashMap<MessageId, DateTime<Utc>>,
    queue: mpsc::Sender<PushNotice>,
}

impl PushFeed {
    /// A feed that follows `operator` from now on, and its queue. Approvals
    /// already open were announced before a restart.
    pub fn new(
        operator: Arc<Operator>,
        clock: Arc<dyn Clock>,
    ) -> Result<(Self, mpsc::Receiver<PushNotice>), OperatorError> {
        let (queue, notices) = mpsc::channel(QUEUE);
        let messages = operator.subscribe();
        let ticks = operator.follow_approvals();
        let mut feed = Self {
            operator,
            clock,
            messages,
            ticks,
            proposals: None,
            proposed: HashSet::new(),
            confirmations: None,
            waiting: None,
            stuck: HashSet::new(),
            open: HashMap::new(),
            later: HashMap::new(),
            queue,
        };
        let now = feed.clock.now();
        for (id, (until, ring)) in feed.pending()? {
            match ring.filter(|at| *at > now) {
                Some(at) => feed.later.insert(id, at),
                None => feed.open.insert(id, until),
            };
        }
        Ok((feed, notices))
    }

    /// Announces each new proposal too, from now on.
    #[must_use]
    pub fn with_proposals(mut self, proposals: Arc<Proposals>) -> Self {
        let ticks = proposals.follow();
        self.proposals = Some((proposals, ticks));
        self.proposed = self.open_proposals().unwrap_or_default();
        self
    }

    /// Announces too, from now on, the approvals nobody answered.
    #[must_use]
    pub fn with_unanswered(mut self, confirmations: Arc<Confirmations>) -> Self {
        self.confirmations = Some(confirmations);
        self
    }

    /// Announces each agent that may be stuck too, from now on.
    #[must_use]
    pub fn with_waiting(mut self, waiting: Arc<Waiting>) -> Self {
        let ticks = waiting.follow();
        for id in waiting.taken_back() {
            self.push(PushNotice::waiting_resolved(id.as_str(), self.clock.now()));
        }
        self.waiting = Some((waiting, ticks));
        self
    }

    /// One notification for each new wait, and another when it ends.
    fn waits(&mut self) {
        let Some((waiting, _)) = &self.waiting else {
            return;
        };
        let (stuck, new) = waiting.announce();
        let now = self.clock.now();
        for id in new {
            self.push(PushNotice::waiting(id.as_str(), now));
        }
        for id in self.stuck.difference(&stuck) {
            self.push(PushNotice::waiting_resolved(id.as_str(), now));
        }
        self.stuck = stuck;
    }

    fn open_proposals(&self) -> Option<HashSet<String>> {
        let (proposals, _) = self.proposals.as_ref()?;
        match proposals.open() {
            Ok(open) => Some(open.into_iter().map(|p| p.id).collect()),
            Err(e) => {
                tracing::warn!("could not read the proposals for notifications: {e}");
                None
            }
        }
    }

    /// One notification for each proposal not seen before.
    fn proposals(&mut self) {
        let Some(open) = self.open_proposals() else {
            return;
        };
        for id in open.difference(&self.proposed) {
            self.push(PushNotice::proposal(id, self.clock.now()));
        }
        self.proposed = open;
    }

    /// Follows until the operator or the queue's reader is gone.
    pub async fn run(mut self) {
        while !self.queue.is_closed() {
            let check = tokio::time::sleep(self.next_check());
            tokio::select! {
                message = self.messages.recv() => match message {
                    Ok(m) => self.message(&m),
                    Err(RecvError::Lagged(n)) => {
                        tracing::warn!(lost = n, "messages without a notification: too many at once");
                    }
                    Err(RecvError::Closed) => return,
                },
                tick = self.ticks.recv() => match tick {
                    Ok(()) | Err(RecvError::Lagged(_)) => self.approvals(),
                    Err(RecvError::Closed) => return,
                },
                tick = next_tick(&mut self.proposals) => match tick {
                    Ok(()) | Err(RecvError::Lagged(_)) => self.proposals(),
                    Err(RecvError::Closed) => return,
                },
                tick = next_tick(&mut self.waiting) => match tick {
                    Ok(()) | Err(RecvError::Lagged(_)) => self.waits(),
                    Err(RecvError::Closed) => return,
                },
                () = check, if !(self.open.is_empty() && self.later.is_empty()) => {
                    self.approvals();
                }
            }
        }
    }

    /// Each open one, until when, and from when it rings.
    #[allow(clippy::type_complexity)]
    fn pending(
        &self,
    ) -> Result<HashMap<MessageId, (DateTime<Utc>, Option<DateTime<Utc>>)>, OperatorError> {
        Ok(self
            .operator
            .pending_approvals()?
            .into_iter()
            .map(|r| (r.id, (r.expires_at, r.ring_at)))
            .collect())
    }

    /// Until the next approval expires, at most [`RECHECK`].
    fn next_check(&self) -> Duration {
        let now = self.clock.now();
        self.open
            .values()
            .chain(self.later.values())
            .min()
            .and_then(|at| (*at - now).to_std().ok())
            // Past the instant, or it would still count as open.
            .map_or(Duration::from_millis(100), |d| {
                d + Duration::from_millis(100)
            })
            .min(RECHECK)
    }

    /// Announces what opened and closed since the last read.
    fn approvals(&mut self) {
        let pending = match self.pending() {
            Ok(pending) => pending,
            Err(e) => {
                tracing::warn!("could not read pending approvals for notifications: {e}");
                return;
            }
        };
        let now = self.clock.now();
        // Whoever is at the terminal answers there and hears nothing.
        let mut later = HashMap::new();
        let mut rings = HashMap::new();
        for (id, (expires_at, ring_at)) in pending {
            match ring_at.filter(|at| *at > now) {
                Some(at) => later.insert(id, at),
                None => rings.insert(id, expires_at),
            };
        }
        self.later = later;
        let pending = rings;
        for (id, expires_at) in &pending {
            if !self.open.contains_key(id) {
                self.push(PushNotice::approval(id.as_str(), *expires_at));
            }
        }
        for id in self.open.keys().filter(|id| !pending.contains_key(*id)) {
            self.push(PushNotice::resolved(id.as_str(), now));
            if self
                .confirmations
                .as_ref()
                .is_some_and(|c| c.is_unanswered(id) && c.tell_unanswered())
            {
                self.push(PushNotice::unanswered(id.as_str(), now));
            }
        }
        self.open = pending;
    }

    /// Announces a message an agent wrote to the operator; not its own, nor
    /// what asks nothing: the informative copies and the notes.
    fn message(&self, m: &OperatorMessage) {
        // A launcher answers what the panel asked; nobody chats with it.
        if m.direction == Direction::Received
            && !m.envelope.fyi
            && !m.is_note()
            && !self.operator.is_launcher(&m.peer)
        {
            self.push(PushNotice::message(
                m.envelope.id.as_str(),
                self.clock.now(),
            ));
        }
    }

    fn push(&self, notice: PushNotice) {
        if let Err(e) = self.queue.try_send(notice) {
            tracing::warn!("notification dropped: {e}");
        }
    }
}

async fn next_tick<T>(
    source: &mut Option<(Arc<T>, broadcast::Receiver<()>)>,
) -> Result<(), RecvError> {
    match source {
        Some((_, ticks)) => ticks.recv().await,
        None => std::future::pending().await,
    }
}

/// Sends each queued notice to every device that takes them, in order.
pub async fn deliver(
    mut notices: mpsc::Receiver<PushNotice>,
    devices: Arc<dyn DeviceStore>,
    sender: Arc<dyn PushSender>,
    clock: Arc<dyn Clock>,
) {
    while let Some(notice) = notices.recv().await {
        let tokens = match devices.push_tokens() {
            Ok(tokens) => tokens,
            Err(e) => {
                tracing::warn!("could not read the devices to notify: {e}");
                continue;
            }
        };
        join_all(
            tokens
                .iter()
                .map(|token| send(&*devices, &*sender, &*clock, token, &notice)),
        )
        .await;
    }
}

async fn send(
    devices: &dyn DeviceStore,
    sender: &dyn PushSender,
    clock: &dyn Clock,
    token: &str,
    notice: &PushNotice,
) {
    let kind = notice.kind.as_str();
    let mut wait = BACKOFF;
    for attempt in 1..=TRIES {
        let Some(ttl) = notice.ttl_secs(clock.now()) else {
            return;
        };
        match sender.send(token, notice, ttl).await {
            Ok(()) => return,
            Err(PushError::Unregistered) => {
                tracing::info!("a device no longer takes notifications");
                if let Err(e) = devices.forget_push_token(token) {
                    tracing::warn!("could not forget a push token: {e}");
                }
                return;
            }
            Err(PushError::Retry { reason, after }) => {
                let pause = after.unwrap_or(wait).max(wait);
                if attempt == TRIES || pause > MAX_WAIT {
                    tracing::warn!(kind, "notification not sent: {reason}");
                    return;
                }
                tokio::time::sleep(pause).await;
                wait *= 2;
            }
            Err(e @ PushError::Refused(_)) => {
                tracing::warn!(kind, "notification not sent: {e}");
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests;
