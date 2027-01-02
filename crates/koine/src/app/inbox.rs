//! Received messages plus the delivery target: pushes inbound messages into
//! the agent session, keeps what could not be pushed, and serves the pull
//! tools (`inbox`, `wait_reply`, `wait_message`).

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use tokio::sync::{Mutex, mpsc, watch};

use crate::app::guard::{DEFAULT_TURNS_PER_HOUR, TurnBudget};
use crate::app::late;
use crate::app::norms::MyNorms;
use crate::app::reserve::{QuotaGate, describe};
use crate::app::telemetry::Telemetry;
use crate::app::wake::{Admission, Wake};
use crate::ports::{Delivered, Inbound, PushError, TargetAdapter, Unread, UnreadSignal};
use koine_protocol::reserve::QuotaPause;
use koine_protocol::telemetry::{DeliveryOutcome, Event, FailureClass, TurnOutcome};

/// How many received messages are kept for `reply` lookups.
pub const RECEIVED_CAP: usize = 500;

/// Claude keeps a copy of every pushed message for `inbox`. With the channel
/// working nobody drains it, so only the most recent ones are kept.
pub const CLAUDE_COPY_CAP: usize = 50;

/// Leave room in the broker's inflight window for messages to pull targets.
const PULL_UNSETTLED_CAP: usize = 15;

/// How often pending messages are retried.
pub const RETRY_EVERY: Duration = Duration::from_secs(30);

/// `flush` stops after this many pushes so other operations are not blocked
/// behind the whole queue; the rest stays pending for the next round.
pub const FLUSH_BATCH: usize = 8;

/// Hard cap on the I/O of one `flush`.
#[cfg(not(test))]
pub const FLUSH_BUDGET: Duration = Duration::from_secs(15);
/// Short budget so tests run fast.
#[cfg(test)]
pub const FLUSH_BUDGET: Duration = Duration::from_millis(300);

/// Hard cap on a single push.
#[cfg(not(test))]
pub const PUSH_TIMEOUT: Duration = Duration::from_secs(45);
/// Short timeout so tests run fast.
#[cfg(test)]
pub const PUSH_TIMEOUT: Duration = Duration::from_millis(300);

/// Outcome of `wait_message`.
#[derive(Debug)]
pub enum WaitMessageOutcome {
    /// Messages drained from the inbox.
    Messages(Vec<Inbound>),
    /// The timeout passed with nothing new.
    TimedOut,
    /// The MCP call was cancelled; nothing was drained.
    Cancelled,
    /// Another `wait_message` is already listening.
    AlreadyListening,
}

/// `wait_message` was given a timeout too large to represent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("timeout_secs is out of range")]
pub struct TimeoutOutOfRange;

/// Messages handed to the agent: settled with the broker.
fn settled(messages: Vec<Inbound>) -> Vec<Inbound> {
    for m in &messages {
        m.ack.settle();
    }
    messages
}

/// Releases the single-listener slot when `wait_message` ends or is dropped.
struct WaiterGuard(Arc<AtomicBool>);

impl Drop for WaiterGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[derive(Default)]
struct InboxState {
    received: HashMap<String, Inbound>,
    order: VecDeque<String>,
    /// Messages not yet pushed into the session.
    pending: VecDeque<Inbound>,
    /// Pending messages over the turn limit, and when the next turn is due.
    held: HashMap<String, DateTime<Utc>>,
    session: Option<String>,
    /// Session of the last successful push.
    last_delivery: Option<String>,
    /// Last push error, surfaced by `session_status`.
    last_error: Option<String>,
    /// Set after a permanent push failure: periodic retries stop until a new
    /// bind or a successful push.
    hard_fail: bool,
}

impl InboxState {
    fn remember(&mut self, msg: Inbound) {
        if self.order.len() == RECEIVED_CAP
            && let Some(old) = self.order.pop_front()
        {
            self.received.remove(&old);
        }
        let id = msg.envelope.id.to_string();
        self.order.push_back(id.clone());
        self.received.insert(id, msg);
    }

    /// What the agent has not read, without the informative copies: they
    /// never start a turn.
    fn unread(&self) -> Unread {
        let mut unread = Unread::default();
        let mut ready = Vec::new();
        for msg in self.pending.iter().filter(|m| !m.envelope.fyi) {
            unread.count += 1;
            let from = msg.envelope.from.as_str();
            if !unread.from.iter().any(|f| f == from) {
                unread.from.push(from.to_owned());
            }
            ready.push(self.held.get(msg.envelope.id.as_str()).copied());
        }
        // `None`, a message that is not held, comes before any time.
        unread.ready_at = ready.into_iter().min().flatten();
        unread
    }

    fn set_session(&mut self, session: &str) -> bool {
        let changed = self.session.as_deref() != Some(session);
        if changed {
            self.session = Some(session.to_owned());
            self.last_error = None;
            self.hard_fail = false;
        }
        changed
    }
}

/// A message the agent could have read and has not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftUnread {
    /// Its id.
    pub id: String,
    /// The user wrote it.
    pub from_user: bool,
}

/// Snapshot of the delivery target, for `session_status`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct InboxStatus {
    /// Bound session.
    pub session: Option<String>,
    /// Session of the last successful push.
    pub last_delivery: Option<String>,
    /// Messages not yet delivered.
    pub pending: usize,
    /// Last push error.
    pub last_error: Option<String>,
    /// Whether retries are paused after a permanent failure.
    pub hard_failed: bool,
}

/// Received messages plus the delivery target. Cheap to clone.
#[derive(Clone)]
pub struct Inbox {
    state: Arc<Mutex<InboxState>>,
    received_version: watch::Sender<u64>,
    target: Arc<dyn TargetAdapter>,
    wake: Option<Wake>,
    /// Serializes every push with session changes, so a push in flight cannot
    /// record its result against a binding that changed meanwhile.
    deliver: Arc<Mutex<()>>,
    /// At most one `wait_message` listens at a time.
    waiting_message: Arc<AtomicBool>,
    /// Model turns pushes may start; messages over it wait in the inbox.
    turns: Arc<std::sync::Mutex<TurnBudget>>,
    /// Operational events for koined.
    telemetry: Telemetry,
    /// When a refused turn was last reported: retries of the same waiting
    /// messages report at most one refusal per [`REFUSAL_REPORT_EVERY`].
    last_refusal: Arc<std::sync::Mutex<Option<std::time::Instant>>>,
    /// The quota reserve brake, for clients whose quota the bridge reads.
    quota: Option<QuotaGate>,
    /// Where `koine wait` sees what is unread.
    unread: Option<Arc<dyn UnreadSignal>>,
    /// The norms of the agent's groups, to say when it has some to read.
    norms: Arc<std::sync::OnceLock<Arc<MyNorms>>>,
    /// When the agent last called a tool of koine.
    last_call: Arc<std::sync::Mutex<Option<Instant>>>,
}

/// Why a message waits instead of starting a turn.
#[derive(Debug, Clone)]
enum TurnWait {
    /// Over the turn budget; seconds until the next turn.
    Budget(u64),
    /// A quota window is below its reserve.
    Quota(QuotaPause),
}

impl TurnWait {
    /// When a turn may start again.
    fn until(&self) -> DateTime<Utc> {
        /// For a pause with no known end.
        const UNKNOWN: Duration = Duration::from_secs(15 * 60);
        let now = Utc::now();
        match self {
            Self::Budget(retry) => now + Duration::from_secs(*retry),
            Self::Quota(pause) => pause.until.unwrap_or(now + UNKNOWN),
        }
    }
}

impl std::fmt::Display for TurnWait {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Budget(retry) => f.write_str(&turn_limit(*retry)),
            Self::Quota(pause) => write!(
                f,
                "{}: messages wait in the inbox until a fresh reading shows the quota above it",
                describe(pause, chrono::Utc::now())
            ),
        }
    }
}

/// Shortest gap between two reported turn refusals.
const REFUSAL_REPORT_EVERY: Duration = Duration::from_secs(60);

impl Inbox {
    /// Inbox delivering into `target`, optionally bound to `session`.
    pub fn new(
        target: Arc<dyn TargetAdapter>,
        wake: Option<Wake>,
        session: Option<String>,
    ) -> Self {
        let (received_version, _) = watch::channel(0);
        Self {
            state: Arc::new(Mutex::new(InboxState {
                session,
                ..InboxState::default()
            })),
            received_version,
            target,
            wake,
            deliver: Arc::new(Mutex::new(())),
            waiting_message: Arc::new(AtomicBool::new(false)),
            turns: Arc::new(std::sync::Mutex::new(TurnBudget::new(
                DEFAULT_TURNS_PER_HOUR,
            ))),
            telemetry: Telemetry::disabled(),
            last_refusal: Arc::default(),
            quota: None,
            unread: None,
            norms: Arc::default(),
            last_call: Arc::default(),
        }
    }

    /// Starts no turns for agents' messages while `gate` is paused.
    #[must_use]
    pub fn with_quota_gate(mut self, gate: QuotaGate) -> Self {
        self.quota = Some(gate);
        self
    }

    /// Announces what the agent has not read to `koine wait`.
    #[must_use]
    pub fn with_unread_signal(mut self, signal: Arc<dyn UnreadSignal>) -> Self {
        self.unread = Some(signal);
        self
    }

    /// Announces the pending messages of `st`. Called before its lock is
    /// released, so announcements keep the order of the changes.
    fn announce(&self, st: &InboxState) {
        if let Some(signal) = &self.unread {
            signal.announce(st.unread());
        }
    }

    /// Hands every pending message to the agent.
    fn drain(&self, st: &mut InboxState) -> Vec<Inbound> {
        let messages = settled(st.pending.drain(..).collect());
        st.held.clear();
        self.announce(st);
        messages
    }

    /// Has pushed messages say when the agent has `norms` to read.
    pub fn set_norms(&self, norms: Arc<MyNorms>) {
        let _ = self.norms.set(norms);
    }

    async fn push(&self, msg: &Inbound, session: Option<&str>) -> Result<Delivered, PushError> {
        let note = match self.norms.get() {
            Some(norms) if !msg.envelope.fyi => norms.pointer().await,
            _ => None,
        };
        if note.is_none() {
            return self.target.push(msg, session).await;
        }
        let msg = Inbound {
            note,
            ..msg.clone()
        };
        self.target.push(&msg, session).await
    }

    /// Reports deliveries and turns to `telemetry`.
    #[must_use]
    pub fn with_telemetry(mut self, telemetry: Telemetry) -> Self {
        self.telemetry = telemetry;
        self
    }

    /// Reports how a push ended.
    fn report_push<T>(&self, started: Instant, result: &Result<T, PushError>, bound: bool) {
        let (outcome, reason) = match result {
            Ok(_) => (DeliveryOutcome::Ok, None),
            Err(e) => (
                DeliveryOutcome::Failed,
                Some(match e {
                    PushError::Transient(_) => FailureClass::Transient,
                    PushError::Permanent(_) => FailureClass::Permanent,
                    PushError::Rejected(_) => FailureClass::Rejected,
                    PushError::TimedOut(_) => FailureClass::Timeout,
                }),
            ),
        };
        self.telemetry.record(Event::Delivery {
            at: chrono::Utc::now(),
            outcome,
            reason,
            latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            bound,
        });
    }

    /// Pushes at most `per_hour` messages per hour (after a short burst):
    /// each push may start a model turn. The rest wait in the inbox, where
    /// the agent can read them, and are pushed when the budget refills.
    /// Messages from the operator are always pushed.
    #[must_use]
    pub fn with_turn_limit(mut self, per_hour: u32) -> Self {
        self.turns = Arc::new(std::sync::Mutex::new(TurnBudget::new(per_hour)));
        self
    }

    /// Takes one turn for `msg`, or says why it waits.
    fn take_turn(&self, msg: &Inbound) -> Result<(), TurnWait> {
        if msg.from_user {
            return Ok(());
        }
        if let Some(pause) = self.quota.as_ref().and_then(QuotaGate::pause) {
            return Err(TurnWait::Quota(pause));
        }
        let taken = self
            .turns
            .lock()
            .expect("turn budget")
            .take(chrono::Utc::now());
        match taken {
            Ok(()) => self.telemetry.record(Event::Turn {
                at: chrono::Utc::now(),
                outcome: TurnOutcome::Taken,
                retry_after_secs: None,
            }),
            Err(retry) => {
                let mut last = self.last_refusal.lock().expect("refusal report");
                if last.is_none_or(|t| t.elapsed() >= REFUSAL_REPORT_EVERY) {
                    *last = Some(std::time::Instant::now());
                    self.telemetry.record(Event::Turn {
                        at: chrono::Utc::now(),
                        outcome: TurnOutcome::Refused,
                        retry_after_secs: Some(retry),
                    });
                }
            }
        }
        taken.map_err(TurnWait::Budget)
    }

    /// Returns the turn taken for `msg` when the push did not start a turn.
    fn refund_turn(&self, msg: &Inbound, error: &PushError) {
        if msg.from_user || error.may_have_started() {
            return;
        }
        self.turns
            .lock()
            .expect("turn budget")
            .refund(chrono::Utc::now());
        self.telemetry.record(Event::Turn {
            at: chrono::Utc::now(),
            outcome: TurnOutcome::Refunded,
            retry_after_secs: None,
        });
    }

    /// Records the wait without hiding a more useful push error already set.
    fn record_turn_wait(st: &mut InboxState, wait: &TurnWait) {
        let hides_error = st.last_error.as_deref().is_some_and(|error| {
            !error.starts_with("turn limit reached") && !error.starts_with("paused for quota")
        });
        if !hides_error {
            st.last_error = Some(wait.to_string());
        }
    }

    /// Tells the target the bound session changed (OpenCode v2 remembers it
    /// across restarts).
    fn bound(&self, session: &str) {
        self.target.session_bound(session);
    }

    fn pushes(&self) -> bool {
        self.target.supports_direct_push()
    }

    fn keeps_copy(&self) -> bool {
        self.target.keeps_inbox_copy()
    }

    /// Consumes inbound messages until `rx` closes, retrying pending ones
    /// periodically.
    pub async fn run(self, mut rx: mpsc::Receiver<Inbound>) {
        let mut retry = tokio::time::interval(RETRY_EVERY);
        retry.tick().await;
        let mut pause = self.quota.as_ref().map(QuotaGate::subscribe);
        loop {
            let resumed = async {
                match pause.as_mut() {
                    Some(rx) => {
                        if rx.changed().await.is_err() {
                            std::future::pending::<()>().await;
                        }
                        rx.borrow_and_update().is_none()
                    }
                    None => std::future::pending().await,
                }
            };
            let msg = tokio::select! {
                msg = rx.recv() => match msg {
                    Some(msg) => msg,
                    None => return,
                },
                _ = retry.tick() => {
                    if self.pushes() && !self.keeps_copy() {
                        self.retry_pending().await;
                    }
                    continue;
                }
                // The waiting messages go as soon as the pause ends.
                true = resumed => {
                    if self.pushes() && !self.keeps_copy() {
                        self.retry_pending().await;
                    }
                    continue;
                }
            };
            for msg in late::gather(msg, &mut rx).await {
                self.receive(msg).await;
            }
        }
    }

    /// Stores and, when the target supports it, pushes one inbound message.
    ///
    /// An informative copy (`fyi`) is only stored: it is read with `inbox`,
    /// and never pushed, wakes the agent or spends a turn.
    pub async fn receive(&self, msg: Inbound) {
        let admission = match &self.wake {
            _ if msg.envelope.fyi => Ok(Admission::Ordinary),
            Some(wake) => wake.offer(&msg).await,
            None if msg.envelope.wake => Ok(Admission::Refused),
            None => Ok(Admission::Ordinary),
        };
        match admission {
            Ok(Admission::Stored) => {
                msg.ack.settle();
                return;
            }
            Ok(Admission::Refused) => {
                tracing::warn!(id = %msg.envelope.id, from = %msg.envelope.from, "wake ignored, using ordinary delivery");
            }
            Err(e) => {
                tracing::error!(id = %msg.envelope.id, "could not take custody of wake message: {e:#}");
                return;
            }
            Ok(Admission::Ordinary) => {}
        }
        {
            let mut st = self.state.lock().await;
            // The broker redelivers what was not acknowledged when the
            // connection dropped: deliver it once. Still waiting, the first
            // copy's settlement covers it (same packet id); already
            // delivered, it is acknowledged again.
            if let Some(known) = st.received.get(msg.envelope.id.as_str()) {
                if known.ack.is_settled() {
                    msg.ack.settle();
                }
                return;
            }
            st.remember(msg.clone());
            // Taken back before the agent read it: it reads neither.
            let unread = |m: &Inbound| !(self.keeps_copy() && m.ack.is_settled());
            if let Some(at) = st
                .pending
                .iter()
                .position(|m| unread(m) && late::takes_back(&msg, m))
                && let Some(gone) = st.pending.remove(at)
            {
                tracing::info!(id = %gone.envelope.id, "withdrawn before it was read");
                st.held.remove(gone.envelope.id.as_str());
                gone.ack.settle();
                msg.ack.settle();
                self.announce(&st);
                return;
            }
            if !self.pushes() || msg.envelope.fyi {
                keep_pending(&mut st, msg.clone());
                self.announce(&st);
            }
        }
        self.received_version.send_modify(|v| *v += 1);
        if !self.pushes() || msg.envelope.fyi {
            return;
        }
        if self.keeps_copy() {
            self.push_keeping_copy(msg).await;
            return;
        }
        let _deliver = self.deliver.lock().await;
        if let Err(wait) = self.take_turn(&msg) {
            let mut st = self.state.lock().await;
            Self::record_turn_wait(&mut st, &wait);
            tracing::warn!(id = %msg.envelope.id, "{wait}; message kept pending");
            keep_pending(&mut st, msg);
            self.announce(&st);
            return;
        }
        let session = self.state.lock().await.session.clone();
        let started = Instant::now();
        let result = tokio::time::timeout(PUSH_TIMEOUT, self.push(&msg, session.as_deref()))
            .await
            .unwrap_or_else(|_| Err(timed_out(PUSH_TIMEOUT)));
        self.report_push(started, &result, session.is_some());
        match result {
            Ok(delivered) => {
                msg.ack.settle();
                self.record_success(delivered, true).await;
            }
            Err(e) => {
                tracing::warn!(id = %msg.envelope.id, "not pushed, kept pending: {e}");
                self.refund_turn(&msg, &e);
                self.record_failure(&e).await;
                let mut st = self.state.lock().await;
                st.pending.push_back(msg);
                self.announce(&st);
            }
        }
    }

    async fn push_keeping_copy(&self, msg: Inbound) {
        if let Err(wait) = self.take_turn(&msg) {
            // Kept for `inbox`; settled so the broker keeps delivering.
            tracing::warn!(id = %msg.envelope.id, "{wait}; kept for inbox without a push");
            msg.ack.settle();
            let mut st = self.state.lock().await;
            Self::record_turn_wait(&mut st, &wait);
            st.held.insert(msg.envelope.id.to_string(), wait.until());
        } else {
            let started = Instant::now();
            let result = self.push(&msg, None).await;
            self.report_push(started, &result, true);
            match result {
                Ok(_) => msg.ack.settle(),
                Err(e) => {
                    tracing::warn!(id = %msg.envelope.id, "channel push failed, kept for inbox: {e}");
                    self.refund_turn(&msg, &e);
                }
            }
        }
        let mut st = self.state.lock().await;
        st.pending.push_back(msg);
        while st.pending.len() > CLAUDE_COPY_CAP {
            // Over the cap on purpose: the broker need not keep it either.
            if let Some(old) = st.pending.pop_front() {
                old.ack.settle();
                st.held.remove(old.envelope.id.as_str());
            }
        }
        self.announce(&st);
    }

    /// The agent called a tool: it is not stuck in a prompt.
    pub fn agent_called(&self) {
        *self.last_call.lock().expect("last call") = Some(Instant::now());
    }

    /// Whether it called one in the last `span`.
    pub fn called_within(&self, span: Duration) -> bool {
        self.last_call
            .lock()
            .expect("last call")
            .is_some_and(|at| at.elapsed() < span)
    }

    /// The messages the agent could have read by `now` and has not, for
    /// noticing that it may be stuck. Not the informative ones, nor those
    /// that wait for the turn limit or a quota pause. A client that takes
    /// messages through its channel does not say whether it read them, so
    /// only failed deliveries count there.
    pub async fn left_unread(&self, now: DateTime<Utc>) -> Vec<LeftUnread> {
        if self.quota.as_ref().and_then(QuotaGate::pause).is_some() {
            return Vec::new();
        }
        let st = self.state.lock().await;
        let limited = st
            .last_error
            .as_deref()
            .is_some_and(|e| e.starts_with("turn limit reached"));
        if self.pushes() && limited {
            return Vec::new();
        }
        st.pending
            .iter()
            .filter(|m| !m.envelope.fyi)
            .filter(|m| !self.keeps_copy() || !m.ack.is_settled())
            .filter(|m| {
                let until = st.held.get(m.envelope.id.as_str());
                until.is_none_or(|until| *until <= now)
            })
            .map(|m| LeftUnread {
                id: m.envelope.id.to_string(),
                from_user: m.from_user,
            })
            .collect()
    }

    /// Periodic retry: keeps draining while batches make progress.
    pub async fn retry_pending(&self) -> usize {
        let mut total = 0;
        loop {
            let delivered = {
                let _deliver = self.deliver.lock().await;
                let st = self.state.lock().await;
                if st.hard_fail || st.pending.is_empty() {
                    return total;
                }
                drop(st);
                self.flush_locked().await
            };
            total += delivered;
            if delivered == 0 {
                return total;
            }
            tokio::task::yield_now().await;
        }
    }

    /// Records the session the agent reports for itself and delivers what
    /// was waiting for it. Re-observing the same session does not retry a
    /// hard-failed queue.
    pub async fn observe_session(&self, session: &str) {
        let _deliver = self.deliver.lock().await;
        let flush = {
            let mut st = self.state.lock().await;
            let changed = st.set_session(session);
            if changed {
                tracing::info!(%session, "bound to session");
                self.bound(session);
            }
            self.pushes() && !st.pending.is_empty() && (changed || !st.hard_fail)
        };
        if flush {
            self.flush_locked().await;
        }
    }

    /// Records the session without pushing (read-only tools).
    pub async fn note_session(&self, session: &str) {
        let _deliver = self.deliver.lock().await;
        if self.state.lock().await.set_session(session) {
            self.bound(session);
        }
    }

    /// A received message by id.
    pub async fn get(&self, message_id: &str) -> Option<Inbound> {
        self.state.lock().await.received.get(message_id).cloned()
    }

    /// Waits for one reply to `message_id` without draining unrelated
    /// messages. The reply stays available for `reply` and attachments.
    pub async fn wait_reply(
        &self,
        message_id: &str,
        timeout: Duration,
    ) -> anyhow::Result<Option<Inbound>> {
        let mut changes = self.received_version.subscribe();
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            changes.borrow_and_update();
            let found = {
                let st = self.state.lock().await;
                st.order
                    .iter()
                    .filter_map(|id| st.received.get(id))
                    .find(|msg| {
                        let env = &msg.envelope;
                        env.in_reply_to.as_ref().map(|p| p.as_str()) == Some(message_id)
                    })
                    .cloned()
            };
            if let Some(msg) = found {
                let mut st = self.state.lock().await;
                st.pending.retain(|p| p.envelope.id != msg.envelope.id);
                st.held.remove(msg.envelope.id.as_str());
                self.announce(&st);
                drop(st);
                msg.ack.settle();
                return Ok(Some(msg));
            }
            if tokio::time::timeout_at(deadline, changes.changed())
                .await
                .is_err()
            {
                return Ok(None);
            }
        }
    }

    /// Records the caller's session (if any) and returns and clears pending
    /// messages as one operation.
    pub async fn take_pending(&self, caller: Option<&str>) -> Vec<Inbound> {
        let _deliver = self.deliver.lock().await;
        let mut st = self.state.lock().await;
        if let Some(session) = caller.map(str::trim).filter(|s| !s.is_empty())
            && st.set_session(session)
        {
            self.bound(session);
        }
        self.drain(&mut st)
    }

    /// Waits for at least one inbound message and drains `pending`.
    ///
    /// Only one caller listens at a time; a concurrent call returns
    /// [`WaitMessageOutcome::AlreadyListening`]. Cancellation is observed
    /// while noting the session, while waiting for the state lock, under the
    /// lock right before draining, and while waiting for new messages, so a
    /// cancelled call never consumes messages.
    pub async fn wait_message<C, F>(
        &self,
        caller: Option<&str>,
        timeout: Option<Duration>,
        is_cancelled: C,
        cancelled: F,
    ) -> Result<WaitMessageOutcome, TimeoutOutOfRange>
    where
        C: Fn() -> bool,
        F: Future<Output = ()>,
    {
        let deadline = timeout
            .map(|d| {
                tokio::time::Instant::now()
                    .checked_add(d)
                    .ok_or(TimeoutOutOfRange)
            })
            .transpose()?;
        if is_cancelled() {
            return Ok(WaitMessageOutcome::Cancelled);
        }
        if self
            .waiting_message
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Ok(WaitMessageOutcome::AlreadyListening);
        }
        let _guard = WaiterGuard(self.waiting_message.clone());
        tokio::pin!(cancelled);
        if let Some(session) = caller.map(str::trim).filter(|s| !s.is_empty()) {
            tokio::select! {
                biased;
                () = &mut cancelled => return Ok(WaitMessageOutcome::Cancelled),
                () = self.note_session(session) => {}
            }
        }
        let mut changes = self.received_version.subscribe();
        loop {
            if is_cancelled() {
                return Ok(WaitMessageOutcome::Cancelled);
            }
            changes.borrow_and_update();
            {
                let mut st = tokio::select! {
                    biased;
                    () = &mut cancelled => return Ok(WaitMessageOutcome::Cancelled),
                    guard = self.state.lock() => guard,
                };
                if is_cancelled() {
                    return Ok(WaitMessageOutcome::Cancelled);
                }
                if !st.pending.is_empty() {
                    return Ok(WaitMessageOutcome::Messages(self.drain(&mut st)));
                }
            }
            let changed = match deadline {
                Some(deadline) => tokio::select! {
                    biased;
                    () = &mut cancelled => return Ok(WaitMessageOutcome::Cancelled),
                    res = tokio::time::timeout_at(deadline, changes.changed()) => match res {
                        Ok(res) => res,
                        Err(_) => return Ok(WaitMessageOutcome::TimedOut),
                    },
                },
                None => tokio::select! {
                    biased;
                    () = &mut cancelled => return Ok(WaitMessageOutcome::Cancelled),
                    res = changes.changed() => res,
                },
            };
            if changed.is_err() {
                return Ok(WaitMessageOutcome::TimedOut);
            }
        }
    }

    /// Binds `session` (or an inferred one) and pushes pending messages.
    /// Returns how many were delivered.
    pub async fn bind(&self, session: Option<String>) -> anyhow::Result<usize> {
        let session = match session {
            Some(s) if !s.trim().is_empty() => s.trim().to_owned(),
            _ => self.target.infer_session().await?,
        };
        let _deliver = self.deliver.lock().await;
        {
            let mut st = self.state.lock().await;
            if st.session.as_deref() != Some(session.as_str()) {
                self.bound(&session);
            }
            st.session = Some(session);
            st.last_error = None;
            st.hard_fail = false;
        }
        Ok(self.flush_locked().await)
    }

    /// Current delivery target.
    pub async fn status(&self) -> InboxStatus {
        let st = self.state.lock().await;
        InboxStatus {
            session: st.session.clone(),
            last_delivery: st.last_delivery.clone(),
            pending: st.pending.len(),
            last_error: st.last_error.clone(),
            hard_failed: st.hard_fail,
        }
    }

    /// Pushes pending messages (e.g. those that arrived before the MCP
    /// handshake). Returns how many were delivered.
    pub async fn flush(&self) -> usize {
        let _deliver = self.deliver.lock().await;
        self.flush_locked().await
    }

    /// Records where a push went. `clear` also resets the last error.
    async fn record_success(&self, delivered: Delivered, clear: bool) {
        let mut st = self.state.lock().await;
        if delivered.discovered
            && let Some(session) = &delivered.session
        {
            tracing::info!(%session, "discovered session");
            if st.session.as_deref() != Some(session.as_str()) {
                self.bound(session);
            }
            st.session = Some(session.clone());
        }
        if delivered.session.is_some() {
            st.last_delivery = delivered.session;
        }
        if clear {
            st.last_error = None;
            st.hard_fail = false;
        }
    }

    async fn record_failure(&self, e: &PushError) {
        let mut st = self.state.lock().await;
        st.last_error = Some(e.to_string());
        if matches!(e, PushError::Permanent(_)) {
            st.hard_fail = true;
        }
    }

    /// `flush` with `self.deliver` already held.
    async fn flush_locked(&self) -> usize {
        if !self.pushes() {
            return 0;
        }
        if self.keeps_copy() {
            let pending: Vec<Inbound> = self
                .state
                .lock()
                .await
                .pending
                .iter()
                .filter(|m| !m.envelope.fyi)
                .cloned()
                .collect();
            for msg in &pending {
                let started = Instant::now();
                let result = self.push(msg, None).await;
                self.report_push(started, &result, true);
                match result {
                    Ok(_) => msg.ack.settle(),
                    Err(e) => tracing::warn!(id = %msg.envelope.id, "channel push failed: {e}"),
                }
            }
            return pending.len();
        }
        let (pending, session): (Vec<Inbound>, _) = {
            let mut st = self.state.lock().await;
            // Informative copies stay for `inbox`: they are never pushed.
            let (kept, push): (VecDeque<Inbound>, VecDeque<Inbound>) =
                st.pending.drain(..).partition(|m| m.envelope.fyi);
            st.pending = kept;
            (push.into_iter().collect(), st.session.clone())
        };
        let start = tokio::time::Instant::now();
        let (mut delivered, mut attempted) = (0, 0);
        let (mut failure, mut rejected) = (false, false);
        let mut requeue = Vec::new();
        while attempted < pending.len() && attempted < FLUSH_BATCH {
            let left = FLUSH_BUDGET.saturating_sub(start.elapsed());
            if left.is_zero() {
                break;
            }
            let msg = &pending[attempted];
            if let Err(wait) = self.take_turn(msg) {
                // Over the budget or paused: wait, but let the operator's through.
                let mut st = self.state.lock().await;
                Self::record_turn_wait(&mut st, &wait);
                requeue.push(msg.clone());
                attempted += 1;
                continue;
            }
            let budget = left.min(PUSH_TIMEOUT);
            let pushed_at = Instant::now();
            let result = tokio::time::timeout(budget, self.push(msg, session.as_deref()))
                .await
                .unwrap_or_else(|_| Err(timed_out(budget)));
            self.report_push(pushed_at, &result, session.is_some());
            match result {
                Ok(ok) => {
                    msg.ack.settle();
                    self.record_success(ok, false).await;
                    delivered += 1;
                    attempted += 1;
                }
                Err(e @ PushError::Rejected(_)) => {
                    tracing::warn!(id = %msg.envelope.id, "message rejected, kept pending: {e}");
                    self.refund_turn(msg, &e);
                    self.record_failure(&e).await;
                    rejected = true;
                    requeue.push(msg.clone());
                    attempted += 1;
                }
                Err(e) => {
                    tracing::warn!(id = %msg.envelope.id, "flush failed: {e}");
                    self.refund_turn(msg, &e);
                    self.record_failure(&e).await;
                    failure = true;
                    break;
                }
            }
        }
        // Only a clean batch with real deliveries clears the error: an empty
        // queue is not a success, and a partial one still failed.
        if !failure && !rejected && delivered > 0 {
            let mut st = self.state.lock().await;
            st.last_error = None;
            st.hard_fail = false;
        }
        requeue.extend(pending[attempted..].iter().cloned());
        let mut st = self.state.lock().await;
        st.pending.extend(requeue);
        self.announce(&st);
        delivered
    }
}

/// Queues a message that is not pushed now. Past [`PULL_UNSETTLED_CAP`]
/// unsettled messages the oldest is settled, so the broker's inflight window
/// never fills; it stays readable in this bridge.
fn keep_pending(st: &mut InboxState, msg: Inbound) {
    let unsettled = !msg.ack.is_settled();
    st.pending.push_back(msg);
    if unsettled
        && let Some(oldest) = st
            .pending
            .iter()
            .rev()
            .filter(|m| !m.ack.is_settled())
            .nth(PULL_UNSETTLED_CAP)
    {
        oldest.ack.settle();
    }
}

fn turn_limit(retry: u64) -> String {
    format!("turn limit reached: messages wait in the inbox; the next push is in about {retry}s")
}

fn timed_out(after: Duration) -> PushError {
    PushError::TimedOut(format!("push timed out after {after:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{FakeTarget, Script, inbound, tracked};

    fn inbox(target: FakeTarget, session: Option<&str>) -> (Inbox, Arc<FakeTarget>) {
        let target = Arc::new(target);
        (
            Inbox::new(target.clone(), None, session.map(str::to_owned)).with_turn_limit(u32::MAX),
            target,
        )
    }

    #[test]
    fn remember_evicts_oldest_beyond_cap() {
        let mut st = InboxState::default();
        for i in 0..=RECEIVED_CAP {
            st.remember(inbound(&i.to_string(), "a", None));
        }
        assert!(!st.received.contains_key("0"));
        assert!(st.received.contains_key(&RECEIVED_CAP.to_string()));
        assert_eq!(st.received.len(), RECEIVED_CAP);
    }

    #[tokio::test]
    async fn copy_keeping_target_keeps_only_the_most_recent() {
        let (inbox, target) = inbox(FakeTarget::claude_like(), None);
        for i in 0..CLAUDE_COPY_CAP + 5 {
            inbox.receive(inbound(&i.to_string(), "a", None)).await;
        }
        assert_eq!(target.pushed().len(), CLAUDE_COPY_CAP + 5);
        let kept = inbox.take_pending(None).await;
        assert_eq!(kept.len(), CLAUDE_COPY_CAP);
        assert_eq!(kept[0].envelope.id.as_str(), "5");
    }

    #[tokio::test]
    async fn what_is_left_unread_is_what_the_agent_could_have_read() {
        let now = Utc::now();
        let (pull, _) = inbox(FakeTarget::pull(), None);
        pull.receive(inbound("m1", "peer", None)).await;
        let mut copy = inbound("m2", "peer", None);
        copy.envelope.fyi = true;
        pull.receive(copy).await;
        let left = pull.left_unread(now).await;
        assert_eq!(
            (left.len(), left[0].id.as_str(), left[0].from_user),
            (1, "m1", false)
        );
        pull.take_pending(None).await;
        assert!(pull.left_unread(now).await.is_empty());

        // Claude Code keeps a copy of what its channel already gave it.
        let (claude, _) = inbox(FakeTarget::claude_like(), None);
        claude.receive(inbound("m1", "peer", None)).await;
        assert!(claude.left_unread(now).await.is_empty());

        // Over the turn limit, a message waits for koine, not for the agent.
        let busy = Inbox::new(Arc::new(FakeTarget::push(vec![])), None, Some("s".into()))
            .with_turn_limit(0);
        busy.receive(inbound("m1", "peer", None)).await;
        assert!(busy.left_unread(now).await.is_empty());
    }

    fn acks(count: &std::sync::atomic::AtomicUsize) -> usize {
        count.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[tokio::test]
    async fn the_target_hears_of_each_new_binding_once() {
        let (bound, target) = inbox(FakeTarget::push(vec![]), None);
        bound.observe_session("s1").await;
        bound.observe_session("s1").await;
        bound.note_session("s2").await;
        bound.take_pending(Some("s2")).await;
        bound.bind(Some("s3".into())).await.unwrap();
        bound.bind(Some("s3".into())).await.unwrap();
        assert_eq!(*target.bound.lock().unwrap(), ["s1", "s2", "s3"]);
        // Discovered by a push with no session bound.
        let (fresh, fresh_target) =
            inbox(FakeTarget::push(vec![Script::Discover("s4".into())]), None);
        fresh.receive(inbound("m1", "peer", None)).await;
        assert_eq!(*fresh_target.bound.lock().unwrap(), ["s4"]);
    }

    /// koined never answers.
    struct HungKoined;

    #[async_trait::async_trait]
    impl crate::ports::TelemetrySink for HungKoined {
        async fn send(
            &self,
            _: &koine_protocol::telemetry::Batch,
        ) -> Result<(), crate::ports::SinkError> {
            std::future::pending().await
        }
    }

    #[tokio::test]
    async fn deliveries_go_on_normally_while_koined_does_not_take_events() {
        let (telemetry, _sender) =
            Telemetry::spawn_with(Arc::new(HungKoined), 2, 1, Duration::from_secs(3600));
        let target = Arc::new(FakeTarget::push(Vec::new()));
        let inbox = Inbox::new(target.clone(), None, Some("s1".into()))
            .with_turn_limit(u32::MAX)
            .with_telemetry(telemetry.clone());
        let started = Instant::now();
        let mut counts = Vec::new();
        for i in 0..20 {
            let (msg, count) = tracked(&format!("m{i}"), "a");
            inbox.receive(msg).await;
            counts.push(count);
        }
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(counts.iter().all(|c| acks(c) == 1), "every message pushed");
        assert_eq!(inbox.status().await.pending, 0);
        assert!(telemetry.dropped() > 0, "the full queue dropped events");
    }

    #[tokio::test]
    async fn a_message_is_acknowledged_once_it_is_pushed() {
        let transient = || Script::Fail(PushError::Transient("down".into()));
        let (inbox, _) = inbox(FakeTarget::push(vec![transient()]), Some("s1"));
        let (msg, count) = tracked("m1", "a");
        inbox.receive(msg).await;
        // Not delivered: the broker keeps it for the next bridge.
        assert_eq!(acks(&count), 0);
        assert_eq!(inbox.retry_pending().await, 1);
        assert_eq!(acks(&count), 1);
        let (msg, count) = tracked("m2", "a");
        inbox.receive(msg).await;
        assert_eq!(acks(&count), 1);
    }

    #[tokio::test]
    async fn an_informative_copy_waits_for_inbox_without_a_push_or_a_turn() {
        let target = Arc::new(FakeTarget::push(vec![]));
        let inbox = Inbox::new(target.clone(), None, Some("s1".into())).with_turn_limit(1);
        let mut copy = inbound("c1", "peer", None);
        copy.envelope.fyi = true;
        copy.envelope.wake = true;
        inbox.receive(copy).await;
        assert!(target.pushed().is_empty(), "not pushed");
        assert_eq!(inbox.retry_pending().await, 0, "nor pushed on retry");
        assert!(target.pushed().is_empty());
        inbox.receive(inbound("m1", "peer", None)).await;
        assert_eq!(target.pushed().len(), 1, "the copy took no turn");
        let kept = inbox.take_pending(None).await;
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].envelope.id.as_str(), "c1");
    }

    #[tokio::test]
    async fn the_turn_limit_keeps_extra_pushes_pending_but_not_the_operators() {
        let target = Arc::new(FakeTarget::push(vec![]));
        let inbox = Inbox::new(target.clone(), None, Some("s1".into())).with_turn_limit(10);
        for i in 0..12 {
            inbox.receive(inbound(&format!("m{i}"), "peer", None)).await;
        }
        assert_eq!(target.pushed().len(), 10, "a burst of ten turns");
        let status = inbox.status().await;
        assert_eq!(status.pending, 2);
        assert!(status.last_error.unwrap().contains("turn limit"));
        assert!(!status.hard_failed, "not a delivery failure");
        let mut from_user = inbound("op", "operator", None);
        from_user.from_user = true;
        inbox.receive(from_user).await;
        assert_eq!(
            target.pushed().len(),
            11,
            "the operator always gets through"
        );
        assert_eq!(inbox.retry_pending().await, 0, "still over the limit");
        assert_eq!(
            inbox.take_pending(None).await.len(),
            2,
            "readable meanwhile"
        );
    }

    fn quota(
        remaining: f64,
        measured_at: chrono::DateTime<chrono::Utc>,
    ) -> koine_protocol::AgentQuota {
        koine_protocol::AgentQuota {
            source: koine_protocol::AgentKind::Codex,
            plan: None,
            measured_at,
            windows: vec![
                koine_protocol::QuotaWindow::normalized(
                    "5h",
                    None,
                    remaining,
                    Some(measured_at + chrono::Duration::hours(1)),
                    Some(5 * 3600),
                    false,
                )
                .unwrap(),
            ],
            account: None,
        }
    }

    #[tokio::test]
    async fn a_quota_pause_holds_agents_messages_but_not_the_operators_and_the_resume_delivers_them()
     {
        use crate::app::reserve::{GateSettings, QuotaGate};
        let gate = QuotaGate::new(
            koine_protocol::QuotaReserve::default(),
            GateSettings {
                margin: 0.02,
                max_age: chrono::Duration::minutes(5),
            },
        );
        let target = Arc::new(FakeTarget::push(vec![]));
        let inbox =
            Inbox::new(target.clone(), None, Some("s1".into())).with_quota_gate(gate.clone());
        let (tx, rx) = mpsc::channel(8);
        tokio::spawn(inbox.clone().run(rx));
        let now = chrono::Utc::now();
        gate.observe(&quota(0.10, now), now);

        let mut from_user = inbound("op", "operator", None);
        from_user.from_user = true;
        tx.send(from_user).await.unwrap();
        tx.send(inbound("m1", "peer", None)).await.unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while target.pushed().is_empty() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            target.pushed().len(),
            1,
            "only the operator's starts a turn"
        );
        let status = inbox.status().await;
        assert_eq!(status.pending, 1);
        assert!(
            status
                .last_error
                .unwrap()
                .starts_with("paused for quota until "),
            "the agent sees why"
        );
        assert!(!status.hard_failed);

        // A fresh reading above the reserve ends the pause, and the waiting
        // message goes at once, without waiting for the periodic retry.
        let later = now + chrono::Duration::seconds(5);
        gate.observe(&quota(0.60, later), later);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while target.pushed().len() < 2 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(target.pushed().len(), 2);
        assert_eq!(inbox.status().await.pending, 0);
    }

    #[tokio::test]
    async fn a_pulled_message_is_acknowledged_when_the_agent_reads_it() {
        let (inbox, _) = inbox(FakeTarget::pull(), None);
        let (msg, count) = tracked("m1", "a");
        inbox.receive(msg).await;
        assert_eq!(acks(&count), 0);
        assert_eq!(inbox.take_pending(None).await.len(), 1);
        assert_eq!(acks(&count), 1);
    }

    #[tokio::test]
    async fn pull_target_keeps_only_the_latest_fifteen_unread_messages_unsettled() {
        let (inbox, _) = inbox(FakeTarget::pull(), None);
        let mut counts = Vec::new();
        for i in 0..25 {
            let (msg, count) = tracked(&format!("m{i}"), "a");
            inbox.receive(msg).await;
            counts.push(count);
        }
        assert!(counts[..10].iter().all(|count| acks(count) == 1));
        assert!(counts[10..].iter().all(|count| acks(count) == 0));

        let pending = inbox.take_pending(None).await;
        let ids: Vec<_> = pending.iter().map(|m| m.envelope.id.as_str()).collect();
        assert_eq!(ids, (0..25).map(|i| format!("m{i}")).collect::<Vec<_>>());
        assert!(counts.iter().all(|count| acks(count) == 1));
    }

    #[tokio::test]
    async fn a_redelivered_message_is_delivered_once() {
        let (inbox, target) = inbox(FakeTarget::pull(), None);
        let (first, first_acks) = tracked("m1", "a");
        let (again, again_acks) = tracked("m1", "a");
        inbox.receive(first).await;
        // Still unread: the copy is not queued twice, and the first copy's
        // acknowledgement (same packet) covers it.
        inbox.receive(again).await;
        assert_eq!(inbox.status().await.pending, 1);
        assert_eq!(acks(&again_acks), 0);
        inbox.take_pending(None).await;
        assert_eq!(acks(&first_acks), 1);
        // Redelivered after it was read: acknowledged, not shown again.
        let (late, late_acks) = tracked("m1", "a");
        inbox.receive(late).await;
        assert_eq!(acks(&late_acks), 1);
        assert_eq!(inbox.status().await.pending, 0);
        assert!(target.pushed().is_empty());
    }

    #[tokio::test]
    async fn a_channel_copy_is_acknowledged_when_pushed_or_dropped() {
        let (inbox, _) = inbox(FakeTarget::claude_like(), None);
        let (msg, count) = tracked("m1", "a");
        inbox.receive(msg).await;
        assert_eq!(acks(&count), 1, "pushed into the session");
        let mut counts = Vec::new();
        for i in 0..CLAUDE_COPY_CAP {
            let (msg, count) = tracked(&format!("x{i}"), "a");
            inbox.receive(msg).await;
            counts.push(count);
        }
        // Reading the copies later does not acknowledge twice.
        inbox.take_pending(None).await;
        assert_eq!(acks(&count), 1);
    }

    #[tokio::test]
    async fn pull_target_keeps_everything_pending() {
        let (inbox, target) = inbox(FakeTarget::pull(), None);
        inbox.receive(inbound("m1", "a", None)).await;
        assert!(target.pushed().is_empty());
        assert_eq!(inbox.status().await.pending, 1);
        assert_eq!(inbox.flush().await, 0);
    }

    #[tokio::test]
    async fn push_failure_keeps_the_message_and_records_the_error() {
        let (inbox, _) = inbox(
            FakeTarget::push(vec![Script::Fail(PushError::Transient("down".into()))]),
            Some("s1"),
        );
        inbox.receive(inbound("m1", "a", None)).await;
        let s = inbox.status().await;
        assert_eq!(s.pending, 1);
        assert_eq!(s.last_error.as_deref(), Some("down"));
        assert!(!s.hard_failed);
        // Next attempt succeeds.
        assert_eq!(inbox.retry_pending().await, 1);
        let s = inbox.status().await;
        assert_eq!((s.pending, s.last_error), (0, None));
        assert_eq!(s.last_delivery.as_deref(), Some("s1"));
    }

    #[tokio::test]
    async fn a_failed_push_does_not_spend_the_turn_budget() {
        let (inbox, target) = inbox(
            FakeTarget::push(vec![Script::Fail(PushError::Transient("down".into()))]),
            Some("s1"),
        );
        let inbox = inbox.with_turn_limit(1);
        inbox.receive(inbound("m1", "peer", None)).await;
        assert_eq!(target.pushed().len(), 1);
        assert_eq!(inbox.status().await.pending, 1);
        // The failure returned its turn, so the retry is not blocked by the
        // budget (a leaked token would leave the message pending forever).
        assert_eq!(inbox.retry_pending().await, 1);
        let status = inbox.status().await;
        assert_eq!((status.pending, status.last_error), (0, None));
    }

    #[tokio::test]
    async fn a_timed_out_push_keeps_its_turn() {
        let (inbox, target) = inbox(FakeTarget::push(vec![Script::Hang]), Some("s1"));
        let inbox = inbox.with_turn_limit(1);
        inbox.receive(inbound("m1", "peer", None)).await;
        assert_eq!(target.pushed().len(), 1);
        let status = inbox.status().await;
        assert_eq!(status.pending, 1);
        assert!(status.last_error.as_deref().unwrap().contains("timed out"));
        // The POST may have started a turn: the token stays spent, so the
        // retry waits for the budget instead of storming the client.
        assert_eq!(inbox.retry_pending().await, 0);
        let status = inbox.status().await;
        assert_eq!(status.pending, 1);
        assert!(status.last_error.as_deref().unwrap().contains("timed out"));
    }

    #[test]
    fn a_turn_wait_does_not_hide_a_push_error() {
        let mut state = InboxState {
            last_error: Some("down".into()),
            ..InboxState::default()
        };
        Inbox::record_turn_wait(&mut state, &TurnWait::Budget(30));
        assert_eq!(state.last_error.as_deref(), Some("down"));
        let mut state = InboxState::default();
        Inbox::record_turn_wait(&mut state, &TurnWait::Budget(30));
        assert!(
            state.last_error.as_deref().unwrap().contains("turn limit"),
            "no other error to preserve"
        );
    }

    #[tokio::test]
    async fn permanent_failure_pauses_retries_until_rebind() {
        let (inbox, target) = inbox(
            FakeTarget::push(vec![Script::Fail(PushError::Permanent("gone".into()))]),
            Some("s1"),
        );
        inbox.receive(inbound("m1", "a", None)).await;
        assert!(inbox.status().await.hard_failed);
        assert_eq!(inbox.retry_pending().await, 0);
        assert_eq!(target.pushed().len(), 1, "no retry while hard-failed");
        inbox.observe_session("s1").await;
        assert_eq!(target.pushed().len(), 1, "same session does not retry");
        inbox.observe_session("s2").await;
        assert_eq!(inbox.status().await.pending, 0);
        assert_eq!(target.pushed().len(), 2);
    }

    #[tokio::test]
    async fn flush_keeps_going_after_a_rejected_message() {
        let (inbox, _) = inbox(
            FakeTarget::push(vec![Script::Fail(PushError::Rejected("413".into()))]),
            Some("s1"),
        );
        {
            let mut st = inbox.state.lock().await;
            st.pending.push_back(inbound("A", "a", None));
            st.pending.push_back(inbound("B", "a", None));
        }
        assert_eq!(inbox.flush().await, 1);
        let s = inbox.status().await;
        assert_eq!(s.pending, 1);
        assert!(!s.hard_failed);
        assert!(s.last_error.is_some());
    }

    #[tokio::test]
    async fn flush_timeout_keeps_every_pending_message() {
        let (inbox, _) = inbox(
            FakeTarget::push(vec![Script::Hang, Script::Hang]),
            Some("s1"),
        );
        {
            let mut st = inbox.state.lock().await;
            st.pending.push_back(inbound("A", "a", None));
            st.pending.push_back(inbound("B", "a", None));
        }
        assert_eq!(inbox.flush().await, 0);
        assert_eq!(inbox.status().await.pending, 2);
    }

    #[tokio::test]
    async fn discovered_session_is_bound() {
        let (inbox, _) = inbox(
            FakeTarget::push(vec![Script::Discover("found".into())]),
            None,
        );
        inbox.receive(inbound("m1", "a", None)).await;
        assert_eq!(inbox.status().await.session.as_deref(), Some("found"));
    }

    #[tokio::test]
    async fn bind_without_id_uses_inferred_session() {
        let (inbox, target) = inbox(FakeTarget::push(vec![]), None);
        *target.inferred.lock().unwrap() = Some("inferred".into());
        {
            inbox
                .state
                .lock()
                .await
                .pending
                .push_back(inbound("m1", "a", None));
        }
        assert_eq!(inbox.bind(None).await.unwrap(), 1);
        assert_eq!(inbox.status().await.session.as_deref(), Some("inferred"));
    }

    #[tokio::test]
    async fn wait_reply_keeps_unrelated_messages_pending() {
        let (inbox, _) = inbox(FakeTarget::pull(), None);
        let waiting = tokio::spawn({
            let inbox = inbox.clone();
            async move { inbox.wait_reply("p2", Duration::from_secs(1)).await }
        });
        tokio::task::yield_now().await;
        inbox.receive(inbound("unrelated", "a", None)).await;
        inbox.receive(inbound("reply", "a", Some("p2"))).await;
        let got = waiting.await.unwrap().unwrap().unwrap();
        assert_eq!(got.envelope.id.as_str(), "reply");
        let pending = inbox.take_pending(None).await;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].envelope.id.as_str(), "unrelated");
    }

    #[tokio::test]
    async fn wait_reply_times_out_without_draining() {
        let (inbox, _) = inbox(FakeTarget::pull(), None);
        inbox.receive(inbound("other", "a", None)).await;
        let got = inbox
            .wait_reply("missing", Duration::from_millis(5))
            .await
            .unwrap();
        assert!(got.is_none());
        assert_eq!(inbox.status().await.pending, 1);
    }

    #[tokio::test]
    async fn wait_message_returns_pending_and_blocks_duplicates() {
        let (inbox, _) = inbox(FakeTarget::pull(), None);
        let first = tokio::spawn({
            let inbox = inbox.clone();
            async move {
                inbox
                    .wait_message(Some("conv"), None, || false, std::future::pending())
                    .await
            }
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        let second = inbox
            .wait_message(
                None,
                Some(Duration::from_secs(1)),
                || false,
                std::future::pending(),
            )
            .await
            .unwrap();
        assert!(matches!(second, WaitMessageOutcome::AlreadyListening));
        inbox.receive(inbound("m1", "a", None)).await;
        let WaitMessageOutcome::Messages(msgs) = first.await.unwrap().unwrap() else {
            panic!("expected messages");
        };
        assert_eq!(msgs[0].envelope.id.as_str(), "m1");
        assert_eq!(inbox.status().await.session.as_deref(), Some("conv"));
        assert!(inbox.get("m1").await.is_some());
    }

    #[tokio::test]
    async fn wait_message_cancelled_while_waiting_for_the_state_lock_keeps_pending() {
        use std::task::{Context, Poll, Waker};
        let (inbox, _) = inbox(FakeTarget::pull(), None);
        inbox.receive(inbound("kept", "a", None)).await;
        let lock = inbox.state.lock().await;
        let flag = Arc::new(AtomicBool::new(false));
        let notify = Arc::new(tokio::sync::Notify::new());
        let mut fut = Box::pin(inbox.wait_message(
            None,
            None,
            {
                let flag = flag.clone();
                move || flag.load(Ordering::Acquire)
            },
            {
                let notify = notify.clone();
                async move { notify.notified().await }
            },
        ));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Pending));
        flag.store(true, Ordering::Release);
        notify.notify_waiters();
        drop(lock);
        assert!(matches!(fut.await.unwrap(), WaitMessageOutcome::Cancelled));
        assert_eq!(inbox.status().await.pending, 1);
    }

    #[tokio::test]
    async fn wait_message_cancelled_while_noting_the_session_keeps_pending() {
        use std::task::{Context, Poll, Waker};
        let (inbox, _) = inbox(FakeTarget::pull(), None);
        inbox.receive(inbound("kept", "a", None)).await;
        let deliver = inbox.deliver.lock().await;
        let flag = Arc::new(AtomicBool::new(false));
        let notify = Arc::new(tokio::sync::Notify::new());
        let mut fut = Box::pin(inbox.wait_message(
            Some("conv"),
            None,
            {
                let flag = flag.clone();
                move || flag.load(Ordering::Acquire)
            },
            {
                let notify = notify.clone();
                async move { notify.notified().await }
            },
        ));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Pending));
        flag.store(true, Ordering::Release);
        notify.notify_waiters();
        drop(deliver);
        assert!(matches!(fut.await.unwrap(), WaitMessageOutcome::Cancelled));
        assert_eq!(inbox.status().await.pending, 1);
        // The slot was released.
        let next = inbox
            .wait_message(
                None,
                Some(Duration::from_secs(1)),
                || false,
                std::future::pending(),
            )
            .await
            .unwrap();
        assert!(matches!(next, WaitMessageOutcome::Messages(_)));
    }

    #[tokio::test]
    async fn wait_message_rejects_overflowing_timeout() {
        let (inbox, _) = inbox(FakeTarget::pull(), None);
        let err = inbox
            .wait_message(None, Some(Duration::MAX), || false, std::future::pending())
            .await
            .unwrap_err();
        assert_eq!(err, TimeoutOutOfRange);
    }

    #[derive(Default)]
    struct Announced(std::sync::Mutex<Vec<Unread>>);

    impl UnreadSignal for Announced {
        fn announce(&self, unread: Unread) {
            self.0.lock().unwrap().push(unread);
        }
    }

    impl Announced {
        fn last(&self) -> Unread {
            self.0.lock().unwrap().last().cloned().unwrap_or_default()
        }
    }

    #[tokio::test]
    async fn what_is_unread_is_announced_until_it_is_read() {
        for target in [FakeTarget::claude_like(), FakeTarget::pull()] {
            let signal = Arc::new(Announced::default());
            let inbox = inbox(target, None).0.with_unread_signal(signal.clone());
            let mut fyi = inbound("f1", "eve", None);
            fyi.envelope.fyi = true;
            inbox.receive(fyi).await;
            assert_eq!(signal.last().count, 0, "a copy to read, nothing to do");
            for (id, from) in [("m1", "bob"), ("m2", "ann"), ("m3", "bob")] {
                inbox.receive(inbound(id, from, None)).await;
            }
            let unread = signal.last();
            assert_eq!((unread.count, unread.ready_at), (3, None));
            assert_eq!(unread.from, ["bob", "ann"]);
            // One read on its own, by wait_reply.
            inbox.receive(inbound("m4", "cid", Some("p1"))).await;
            let reply = inbox.wait_reply("p1", Duration::ZERO).await.unwrap();
            assert!(reply.is_some());
            assert_eq!(signal.last().count, 3);
            assert_eq!(inbox.take_pending(None).await.len(), 4);
            assert_eq!(signal.last(), Unread::default());
        }
    }

    #[tokio::test]
    async fn messages_over_the_turn_limit_wait_for_the_next_turn() {
        let signal = Arc::new(Announced::default());
        let inbox = inbox(FakeTarget::claude_like(), None)
            .0
            .with_turn_limit(1)
            .with_unread_signal(signal.clone());
        inbox.receive(inbound("m0", "bob", None)).await;
        inbox.take_pending(None).await;
        inbox.receive(inbound("m1", "bob", None)).await;
        let held = signal.last();
        let at = held.ready_at.expect("held");
        assert!(!held.ready(Utc::now()) && held.ready(at));
        // The operator's go through, and then all can be read.
        let mut urgent = inbound("m2", "operator", None);
        urgent.from_user = true;
        inbox.receive(urgent).await;
        assert_eq!((signal.last().count, signal.last().ready_at), (2, None));
    }
}
