//! Decides when a pull target needs a new turn and owns durable wake state.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use chrono::{DateTime, Utc};
use koine_protocol::{AgentId, AgentIdentity, Envelope, MessageId};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, MutexGuard, watch};

use crate::app::guard::{DEFAULT_TURNS_PER_HOUR, TurnBudget};
use crate::app::reserve::QuotaGate;

/// How often a wake postponed by a quota pause looks again.
const QUOTA_RECHECK: Duration = Duration::from_secs(30);
use crate::ports::{Ack, Inbound, Verification, WakeTrigger};

const GRACE: chrono::Duration = chrono::Duration::seconds(150);
const WAIT_MARGIN: chrono::Duration = chrono::Duration::seconds(5);
const RETENTION: chrono::Duration = chrono::Duration::days(7);
const STORE_RETRY: Duration = Duration::from_secs(5);
/// How long a bridge restarted at once waits for the old one, still closing,
/// to release the state.
const LOCK_WAIT: Duration = Duration::from_secs(5);
const LOCK_RETRY: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Stage {
    Pending,
    Dispatching,
    Triggered,
    Uncertain,
    Handled,
}

#[derive(Clone, Serialize, Deserialize)]
struct TrackedRequest {
    recipient: AgentId,
    text: String,
    wake_at: DateTime<Utc>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    envelope: Envelope,
    stage: Stage,
    received_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    reply: Option<WakeReply>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct WakeReply {
    pub(crate) envelope: Envelope,
    pub(crate) published: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct State {
    identity: AgentIdentity,
    requests: BTreeMap<MessageId, TrackedRequest>,
    messages: BTreeMap<MessageId, Record>,
}

impl State {
    fn prune(&mut self, now: DateTime<Utc>) {
        let cutoff = now - RETENTION;
        self.messages.retain(|_, record| {
            matches!(record.stage, Stage::Pending | Stage::Dispatching)
                || record.updated_at >= cutoff
                || record.reply.as_ref().is_some_and(|reply| !reply.published)
        });
        let parents: HashSet<_> = self
            .messages
            .values()
            .filter_map(|record| record.envelope.in_reply_to.as_ref())
            .collect();
        self.requests
            .retain(|id, request| request.wake_at >= cutoff || parents.contains(id));
    }

    fn due_at(&self, record: &Record) -> DateTime<Utc> {
        record
            .envelope
            .in_reply_to
            .as_ref()
            .and_then(|id| self.requests.get(id))
            .map_or(record.received_at, |request| request.wake_at)
    }
}

/// The result of offering a message to the wake coordinator.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Admission {
    Ordinary,
    Stored,
    Refused,
}

/// A wake message and the original request's text, when it is a tracked reply.
pub(crate) struct ClaimedMessage {
    pub(crate) message: Inbound,
    pub(crate) request_text: Option<String>,
}

pub(crate) enum Claim {
    Ready(Box<ClaimedMessage>),
    AlreadyHandled,
}

/// Durable state for one bridge identity, shared by the inbox and MCP tools.
#[derive(Clone)]
pub struct Wake {
    inner: Arc<Inner>,
}

struct Inner {
    path: PathBuf,
    _lock: File,
    dir: File,
    allow_from: HashSet<AgentId>,
    trigger: Arc<dyn WakeTrigger>,
    state: Mutex<State>,
    changed: watch::Sender<()>,
    reply: Mutex<()>,
    /// Turns the trigger may start; past it, wakes wait for the budget.
    turns: std::sync::Mutex<TurnBudget>,
    /// The quota reserve brake: while paused, only the operator wakes.
    quota: std::sync::OnceLock<QuotaGate>,
}

impl Wake {
    /// Opens private state exclusively. A dispatch interrupted by a restart
    /// stays claimable by its original turn, without starting another one.
    pub fn open(
        dir: &Path,
        identity: AgentIdentity,
        allow_from: HashSet<AgentId>,
        trigger: Arc<dyn WakeTrigger>,
    ) -> anyhow::Result<Self> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(dir)
            .context("could not create wake state directory")?;
        let lock = private_options()
            .read(true)
            .write(true)
            .create(true)
            .open(dir.join("wake.lock"))?;
        lock_within(&lock, LOCK_WAIT).context("wake state directory is already in use")?;
        let dir_handle = File::open(dir)?;
        let path = dir.join("wake.json");
        let mut state: State = match fs::read(&path) {
            Ok(raw) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if fs::metadata(&path)?.permissions().mode() & 0o077 != 0 {
                        bail!("wake.json must be private (mode 0600)");
                    }
                }
                serde_json::from_slice(&raw).context("invalid wake.json")?
            }
            Err(e) if e.kind() == ErrorKind::NotFound => State {
                identity: identity.clone(),
                requests: BTreeMap::new(),
                messages: BTreeMap::new(),
            },
            Err(e) => return Err(e).context("could not read wake.json"),
        };
        if state.identity != identity {
            bail!("wake state belongs to another bridge identity");
        }
        let now = Utc::now();
        let mut recovered = false;
        for record in state.messages.values_mut() {
            if record.stage == Stage::Dispatching {
                record.stage = Stage::Uncertain;
                record.updated_at = now;
                recovered = true;
            }
        }
        if recovered {
            state.prune(now);
            save(&path, &state)?;
            sync_dir(&dir_handle)?;
        }
        Ok(Self {
            inner: Arc::new(Inner {
                path,
                _lock: lock,
                dir: dir_handle,
                allow_from,
                trigger,
                state: Mutex::new(state),
                changed: watch::Sender::new(()),
                reply: Mutex::new(()),
                turns: std::sync::Mutex::new(TurnBudget::new(DEFAULT_TURNS_PER_HOUR)),
                quota: std::sync::OnceLock::new(),
            }),
        })
    }

    async fn update<R>(
        &self,
        change: impl FnOnce(&mut State) -> Option<R>,
    ) -> anyhow::Result<Option<R>> {
        let mut state = self.inner.state.lock().await;
        let mut next = state.clone();
        let Some(result) = change(&mut next) else {
            return Ok(None);
        };
        next.prune(Utc::now());
        save(&self.inner.path, &next)?;
        *state = next;
        sync_dir(&self.inner.dir)?;
        self.inner.changed.send_replace(());
        Ok(Some(result))
    }

    pub(crate) async fn register(
        &self,
        envelope: &Envelope,
        recipient: AgentId,
    ) -> anyhow::Result<()> {
        self.update(|state| {
            state.requests.insert(
                envelope.id.clone(),
                TrackedRequest {
                    recipient,
                    text: envelope.text.clone(),
                    wake_at: Utc::now() + GRACE,
                },
            );
            Some(())
        })
        .await?;
        Ok(())
    }

    pub(crate) async fn offer(&self, msg: &Inbound) -> anyhow::Result<Admission> {
        let env = &msg.envelope;
        let state = self.inner.state.lock().await;
        let to_me = env.to.as_ref() == Some(state.identity.agent_id());
        let direct = to_me && env.group.is_none();
        let verified = msg.verified == Verification::Verified;
        // A group message wakes only when it asks to: the panel does it for
        // the members a message names.
        let explicit = env.wake
            && to_me
            && !env.fyi
            && verified
            && env.in_reply_to.is_none()
            && (msg.from_user || self.inner.allow_from.contains(&env.from));
        let tracked = direct
            && verified
            && env
                .in_reply_to
                .as_ref()
                .and_then(|id| state.requests.get(id))
                .is_some_and(|request| request.recipient == env.from);
        if !(explicit || tracked) {
            return Ok(if env.wake {
                Admission::Refused
            } else {
                Admission::Ordinary
            });
        }
        if state.messages.contains_key(&env.id) {
            // A prior rename may have succeeded before the directory sync.
            sync_dir(&self.inner.dir)?;
            return Ok(Admission::Stored);
        }
        drop(state);
        self.update(|state| {
            if state.messages.contains_key(&env.id) {
                return None;
            }
            let now = Utc::now();
            state.messages.insert(
                env.id.clone(),
                Record {
                    envelope: env.clone(),
                    stage: Stage::Pending,
                    received_at: now,
                    updated_at: now,
                    reply: None,
                },
            );
            Some(())
        })
        .await?;
        Ok(Admission::Stored)
    }

    /// Starts at most `per_hour` turns per hour (after a short burst). Wakes
    /// over the budget stay pending until it refills; the operator's always
    /// go through.
    pub fn set_turn_limit(&self, per_hour: u32) {
        *self.inner.turns.lock().expect("turn budget") = TurnBudget::new(per_hour);
    }

    /// Wakes for agents' messages wait while `gate` is paused; the
    /// operator's go through. Set once, before [`Self::start`].
    pub fn set_quota_gate(&self, gate: QuotaGate) {
        let _ = self.inner.quota.set(gate);
    }

    /// Starts the single dispatcher after MCP is ready. The owner aborts this
    /// task on shutdown so durable state is only held while the bridge runs.
    pub fn start(&self) -> tokio::task::JoinHandle<()> {
        let wake = self.clone();
        tokio::spawn(async move { wake.run().await })
    }

    async fn run(&self) {
        let mut changed = self.inner.changed.subscribe();
        let mut pause = self.inner.quota.get().map(QuotaGate::subscribe);
        loop {
            changed.borrow_and_update();
            let next = {
                let state = self.inner.state.lock().await;
                state
                    .messages
                    .iter()
                    .filter(|(_, job)| job.stage == Stage::Pending)
                    .map(|(id, job)| (state.due_at(job), id, job.envelope.from.is_operator()))
                    .min()
                    .map(|(due, id, op)| (due, id.clone(), op))
            };
            let Some((due, id, from_operator)) = next else {
                if changed.changed().await.is_err() {
                    return;
                }
                continue;
            };
            if let Ok(delay) = (due - Utc::now()).to_std()
                && !delay.is_zero()
            {
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {},
                    _ = changed.changed() => {},
                }
                continue;
            }
            let paused = self.inner.quota.get().is_some_and(|g| g.pause().is_some());
            let budget = if from_operator {
                Ok(())
            } else if paused {
                Err(QUOTA_RECHECK.as_secs())
            } else {
                self.inner
                    .turns
                    .lock()
                    .expect("turn budget")
                    .take(Utc::now())
            };
            if let Err(retry) = budget {
                // The operator's wakes do not wait behind a peer's.
                let operator = {
                    let state = self.inner.state.lock().await;
                    let now = Utc::now();
                    state
                        .messages
                        .iter()
                        .filter(|(_, job)| {
                            job.stage == Stage::Pending
                                && job.envelope.from.is_operator()
                                && state.due_at(job) <= now
                        })
                        .map(|(id, job)| (state.due_at(job), id.clone()))
                        .min()
                        .map(|(_, id)| id)
                };
                if let Some(op) = operator {
                    if let Err(e) = self.dispatch(&op).await {
                        tracing::warn!(id = %op, "wake state update failed: {e:#}");
                        tokio::time::sleep(STORE_RETRY).await;
                    }
                    continue;
                }
                if paused {
                    tracing::info!(%id, "paused for quota, wake postponed");
                } else {
                    tracing::warn!(%id, retry, "turn limit reached, wake postponed");
                }
                // The end of a pause dispatches at once.
                let resumed = async {
                    match pause.as_mut() {
                        Some(rx) if paused => {
                            if rx.changed().await.is_err() {
                                std::future::pending::<()>().await;
                            }
                        }
                        _ => std::future::pending().await,
                    }
                };
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(retry)) => {},
                    _ = changed.changed() => {},
                    () = resumed => {},
                }
                continue;
            }
            if let Err(e) = self.dispatch(&id).await {
                tracing::warn!(%id, "wake state update failed: {e:#}");
                tokio::time::sleep(STORE_RETRY).await;
            }
        }
    }

    async fn dispatch(&self, id: &MessageId) -> anyhow::Result<()> {
        let started = self
            .update(|state| {
                let now = Utc::now();
                let record = state.messages.get(id)?;
                if record.stage != Stage::Pending || state.due_at(record) > now {
                    return None;
                }
                let record = state.messages.get_mut(id)?;
                record.stage = Stage::Dispatching;
                record.updated_at = now;
                Some(())
            })
            .await?;
        if started.is_none() {
            return Ok(());
        }

        let stage = match self.inner.trigger.dispatch(id).await {
            Ok(()) => Stage::Triggered,
            Err(e) => {
                tracing::warn!(%id, "wake command failed: {e:#}");
                Stage::Uncertain
            }
        };
        self.update(|state| {
            let record = state.messages.get_mut(id)?;
            if record.stage != Stage::Dispatching {
                return None;
            }
            record.stage = stage;
            record.updated_at = Utc::now();
            Some(())
        })
        .await?;
        Ok(())
    }

    pub(crate) async fn claim(&self, id: &MessageId) -> anyhow::Result<Option<Claim>> {
        let mut state = self.inner.state.lock().await;
        let Some(record) = state.messages.get(id) else {
            return Ok(None);
        };
        if record.stage == Stage::Handled {
            return Ok(Some(Claim::AlreadyHandled));
        }
        let mut next = state.clone();
        let record = next.messages.get_mut(id).expect("record was just checked");
        record.stage = Stage::Handled;
        record.updated_at = Utc::now();
        let envelope = record.envelope.clone();
        let request_text = envelope
            .in_reply_to
            .as_ref()
            .and_then(|id| next.requests.get(id))
            .map(|request| request.text.clone());
        let message = Inbound {
            from_user: envelope.from.is_operator(),
            envelope,
            verified: Verification::Verified,
            note: None,
            ack: Ack::default(),
        };
        next.prune(Utc::now());
        save(&self.inner.path, &next)?;
        *state = next;
        sync_dir(&self.inner.dir)?;
        self.inner.changed.send_replace(());
        Ok(Some(Claim::Ready(Box::new(ClaimedMessage {
            message,
            request_text,
        }))))
    }

    pub(crate) async fn tracks(&self, id: &MessageId) -> bool {
        self.inner.state.lock().await.requests.contains_key(id)
    }

    pub(crate) async fn wait_reply(
        &self,
        id: &MessageId,
        timeout: Duration,
    ) -> anyhow::Result<Option<Claim>> {
        let wake_at = Utc::now() + chrono::Duration::from_std(timeout)? + WAIT_MARGIN;
        self.update(|state| {
            let request = state.requests.get_mut(id)?;
            if request.wake_at >= wake_at {
                return None;
            }
            request.wake_at = wake_at;
            Some(())
        })
        .await?;

        let deadline = tokio::time::Instant::now() + timeout;
        let mut changed = self.inner.changed.subscribe();
        loop {
            changed.borrow_and_update();
            let reply = self
                .inner
                .state
                .lock()
                .await
                .messages
                .iter()
                .filter(|(_, record)| record.envelope.in_reply_to.as_ref() == Some(id))
                .min_by_key(|(_, record)| record.received_at)
                .map(|(id, _)| id.clone());
            if let Some(reply) = reply
                && let Some(claim) = self.claim(&reply).await?
            {
                return Ok(Some(claim));
            }
            if !matches!(
                tokio::time::timeout_at(deadline, changed.changed()).await,
                Ok(Ok(()))
            ) {
                return Ok(None);
            }
        }
    }

    pub(crate) async fn message(&self, id: &MessageId) -> Option<Envelope> {
        self.inner
            .state
            .lock()
            .await
            .messages
            .get(id)
            .map(|r| r.envelope.clone())
    }

    pub(crate) async fn reply_guard(&self) -> MutexGuard<'_, ()> {
        self.inner.reply.lock().await
    }

    pub(crate) async fn response(&self, id: &MessageId) -> anyhow::Result<Option<WakeReply>> {
        let state = self.inner.state.lock().await;
        let record = state.messages.get(id).context("unknown wake message")?;
        if record.stage != Stage::Handled {
            bail!("read the wake message before replying");
        }
        if record.reply.is_some() {
            // Ensure a prior partial update is durable before publishing it.
            sync_dir(&self.inner.dir)?;
        }
        Ok(record.reply.clone())
    }

    pub(crate) async fn save_response(
        &self,
        id: &MessageId,
        envelope: Envelope,
    ) -> anyhow::Result<()> {
        self.update(|state| {
            let record = state.messages.get_mut(id)?;
            record.reply = Some(WakeReply {
                envelope,
                published: false,
            });
            record.updated_at = Utc::now();
            Some(())
        })
        .await?
        .context("unknown wake message")
    }

    pub(crate) async fn mark_published(&self, id: &MessageId) -> anyhow::Result<()> {
        self.update(|state| {
            let record = state.messages.get_mut(id)?;
            record.reply.as_mut()?.published = true;
            record.updated_at = Utc::now();
            Some(())
        })
        .await?
        .context("unknown wake response")
    }
}

/// Takes `lock`, trying again for up to `limit` while someone else holds it.
fn lock_within(lock: &File, limit: Duration) -> Result<(), TryLockError> {
    let started = Instant::now();
    loop {
        match lock.try_lock() {
            Err(TryLockError::WouldBlock) if started.elapsed() < limit => {
                std::thread::sleep(LOCK_RETRY);
            }
            result => return result,
        }
    }
}

fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

fn sync_dir(dir: &File) -> anyhow::Result<()> {
    #[cfg(unix)]
    dir.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

fn save(path: &Path, state: &State) -> anyhow::Result<()> {
    let tmp = path.with_file_name(format!(".wake-{}.tmp", uuid::Uuid::new_v4()));
    let mut file = private_options().write(true).create_new(true).open(&tmp)?;
    let result = (|| -> anyhow::Result<()> {
        file.write_all(&serde_json::to_vec(state)?)?;
        file.sync_all()?;
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result.context("could not save wake.json")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::inbox::Inbox;
    use crate::testing::{FakeTarget, inbound};
    use async_trait::async_trait;

    #[derive(Default)]
    struct RecordingTrigger(std::sync::Mutex<Vec<MessageId>>);

    #[async_trait]
    impl WakeTrigger for RecordingTrigger {
        async fn dispatch(&self, id: &MessageId) -> anyhow::Result<()> {
            self.0.lock().unwrap().push(id.clone());
            Ok(())
        }
    }

    fn open(dir: &Path, trigger: Arc<RecordingTrigger>) -> Wake {
        Wake::open(
            dir,
            AgentIdentity::parse("default:me").unwrap(),
            HashSet::from([AgentId::parse("allowed").unwrap()]),
            trigger,
        )
        .unwrap()
    }

    fn message(id: &str, from: &str, marked: bool) -> Inbound {
        let mut msg = inbound(id, from, None);
        msg.envelope.wake = marked;
        msg.verified = Verification::Verified;
        msg.from_user = msg.envelope.from.is_operator();
        msg
    }

    #[tokio::test]
    async fn a_group_message_that_names_this_member_can_wake_it() {
        let dir = tempfile::tempdir().unwrap();
        let wake = open(dir.path(), Arc::new(RecordingTrigger::default()));
        let mut mention = message("mention", "operator", true);
        mention.envelope.group = Some(koine_protocol::GroupName::parse("group").unwrap());
        assert_eq!(wake.offer(&mention).await.unwrap(), Admission::Stored);
        let mut stranger = message("stranger-mention", "stranger", true);
        stranger.envelope.group = mention.envelope.group.clone();
        assert_eq!(wake.offer(&stranger).await.unwrap(), Admission::Refused);
    }

    #[tokio::test]
    async fn only_authorized_messages_wake_and_ack_follows_storage() {
        let dir = tempfile::tempdir().unwrap();
        let trigger = Arc::new(RecordingTrigger::default());
        let wake = open(dir.path(), trigger.clone());
        let inbox = Inbox::new(Arc::new(FakeTarget::pull()), Some(wake.clone()), None);

        let mut notice = message("group-notice", "operator", false);
        notice.envelope.group = Some(koine_protocol::GroupName::parse("group").unwrap());
        inbox.receive(notice).await;
        inbox.receive(message("backlog", "operator", false)).await;
        let mut unverified = message("forged", "allowed", true);
        unverified.verified = Verification::Unverified;
        assert_eq!(wake.offer(&unverified).await.unwrap(), Admission::Refused);
        assert_eq!(
            wake.offer(&message("unsolicited", "stranger", true))
                .await
                .unwrap(),
            Admission::Refused
        );
        // An informative copy never wakes, even marked.
        let mut copy = message("marked-copy", "operator", true);
        copy.envelope.group = Some(koine_protocol::GroupName::parse("group").unwrap());
        copy.envelope.fyi = true;
        assert_eq!(wake.offer(&copy).await.unwrap(), Admission::Refused);
        assert_eq!(inbox.status().await.pending, 2);
        assert!(!dir.path().join("wake.json").exists());

        let mut msg = message("request", "operator", true);
        msg.envelope.text = "responde recibido".to_owned();
        let id = msg.envelope.id.clone();
        let state_file = dir.path().join("wake.json");
        msg.ack = Ack::new(move || {
            let state: State = serde_json::from_slice(&fs::read(&state_file).unwrap()).unwrap();
            assert_eq!(
                state.messages[&MessageId::parse("request").unwrap()]
                    .envelope
                    .text,
                "responde recibido"
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    fs::metadata(&state_file).unwrap().permissions().mode() & 0o777,
                    0o600
                );
            }
        });
        inbox.receive(msg.clone()).await;
        assert!(msg.ack.is_settled());
        wake.dispatch(&id).await.unwrap();
        inbox.receive(msg).await;
        wake.dispatch(&id).await.unwrap();
        assert_eq!(
            trigger.0.lock().unwrap().as_slice(),
            std::slice::from_ref(&id)
        );
        assert!(matches!(
            wake.claim(&id).await.unwrap(),
            Some(Claim::Ready(_))
        ));
        assert!(matches!(
            wake.claim(&id).await.unwrap(),
            Some(Claim::AlreadyHandled)
        ));
    }

    #[tokio::test]
    async fn the_turn_limit_postpones_peer_wakes_but_not_the_operators() {
        let dir = tempfile::tempdir().unwrap();
        let trigger = Arc::new(RecordingTrigger::default());
        let wake = open(dir.path(), trigger.clone());
        wake.set_turn_limit(1);
        for (id, from) in [
            ("first", "allowed"),
            ("second", "allowed"),
            ("op", "operator"),
        ] {
            assert_eq!(
                wake.offer(&message(id, from, true)).await.unwrap(),
                Admission::Stored
            );
        }
        let worker = wake.start();
        tokio::time::sleep(Duration::from_millis(200)).await;
        worker.abort();
        let mut fired: Vec<String> = trigger
            .0
            .lock()
            .unwrap()
            .iter()
            .map(|id| id.as_str().to_owned())
            .collect();
        fired.sort();
        assert_eq!(fired.len(), 2, "{fired:?}");
        assert!(fired.contains(&"op".to_owned()), "{fired:?}");
        assert_eq!(
            wake.inner
                .state
                .lock()
                .await
                .messages
                .values()
                .filter(|r| r.stage == Stage::Pending)
                .count(),
            1,
            "one peer wake waits for the budget"
        );
    }

    #[tokio::test]
    async fn a_quota_pause_postpones_peer_wakes_but_not_the_operators() {
        use crate::app::reserve::{GateSettings, QuotaGate};
        let dir = tempfile::tempdir().unwrap();
        let trigger = Arc::new(RecordingTrigger::default());
        let wake = open(dir.path(), trigger.clone());
        let gate = QuotaGate::new(
            koine_protocol::QuotaReserve::default(),
            GateSettings {
                margin: 0.02,
                max_age: chrono::Duration::minutes(5),
            },
        );
        let now = Utc::now();
        gate.observe(
            &koine_protocol::AgentQuota {
                source: koine_protocol::AgentKind::Antigravity,
                plan: None,
                measured_at: now,
                windows: vec![
                    koine_protocol::QuotaWindow::normalized(
                        "gemini-weekly",
                        None,
                        0.04,
                        None,
                        Some(7 * 86_400),
                        false,
                    )
                    .unwrap(),
                ],
                account: None,
            },
            now,
        );
        wake.set_quota_gate(gate.clone());
        for (id, from) in [("peer", "allowed"), ("op", "operator")] {
            assert_eq!(
                wake.offer(&message(id, from, true)).await.unwrap(),
                Admission::Stored
            );
        }
        let worker = wake.start();
        tokio::time::sleep(Duration::from_millis(200)).await;
        let fired = || -> Vec<String> {
            trigger
                .0
                .lock()
                .unwrap()
                .iter()
                .map(|id| id.as_str().to_owned())
                .collect()
        };
        assert_eq!(fired(), ["op"], "only the operator wakes a paused agent");
        // A fresh reading above the reserve: the peer's wake goes at once.
        let later = Utc::now();
        gate.observe(
            &koine_protocol::AgentQuota {
                source: koine_protocol::AgentKind::Antigravity,
                plan: None,
                measured_at: later,
                windows: vec![
                    koine_protocol::QuotaWindow::normalized(
                        "gemini-weekly",
                        None,
                        0.9,
                        None,
                        Some(7 * 86_400),
                        false,
                    )
                    .unwrap(),
                ],
                account: None,
            },
            later,
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        worker.abort();
        assert_eq!(fired(), ["op", "peer"]);
    }

    #[tokio::test]
    async fn a_restart_does_not_dispatch_an_uncertain_turn_again() {
        let dir = tempfile::tempdir().unwrap();
        let trigger = Arc::new(RecordingTrigger::default());
        let wake = open(dir.path(), trigger.clone());
        let msg = message("request", "allowed", true);
        let id = msg.envelope.id.clone();
        assert_eq!(wake.offer(&msg).await.unwrap(), Admission::Stored);
        wake.update(|state| {
            state.messages.get_mut(&id)?.stage = Stage::Dispatching;
            Some(())
        })
        .await
        .unwrap();
        trigger.dispatch(&id).await.unwrap();
        drop(wake);

        let restored = open(dir.path(), trigger.clone());
        assert_eq!(
            restored.inner.state.lock().await.messages[&id].stage,
            Stage::Uncertain
        );
        assert_eq!(restored.offer(&msg).await.unwrap(), Admission::Stored);
        restored.dispatch(&id).await.unwrap();
        assert_eq!(
            trigger.0.lock().unwrap().as_slice(),
            std::slice::from_ref(&id)
        );
        assert!(matches!(
            restored.claim(&id).await.unwrap(),
            Some(Claim::Ready(_))
        ));
        assert!(matches!(
            restored.claim(&id).await.unwrap(),
            Some(Claim::AlreadyHandled)
        ));
    }

    #[test]
    fn a_restarted_bridge_waits_for_the_one_that_is_closing() {
        let dir = tempfile::tempdir().unwrap();
        let old = open(dir.path(), Arc::default());
        let (closing, closes) = std::sync::mpsc::channel();
        let closer = std::thread::spawn(move || {
            closes.recv().unwrap();
            std::thread::sleep(LOCK_RETRY * 4);
            drop(old);
        });
        closing.send(()).unwrap();
        open(dir.path(), Arc::default());
        closer.join().unwrap();
    }

    #[test]
    fn a_state_another_bridge_keeps_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let _running = open(dir.path(), Arc::default());
        let lock = File::open(dir.path().join("wake.lock")).unwrap();
        assert!(matches!(
            lock_within(&lock, LOCK_RETRY * 2),
            Err(TryLockError::WouldBlock)
        ));
    }

    #[tokio::test]
    async fn a_wake_from_an_unlisted_sender_stays_in_the_ordinary_inbox() {
        let dir = tempfile::tempdir().unwrap();
        let trigger = Arc::new(RecordingTrigger::default());
        let wake = open(dir.path(), trigger.clone());
        for configured in [Some(wake), None] {
            let inbox = Inbox::new(Arc::new(FakeTarget::pull()), configured, None);
            let mut msg = message("unsolicited", "stranger", true);
            msg.ack = Ack::new(|| {});
            inbox.receive(msg.clone()).await;
            assert!(!msg.ack.is_settled());
            assert_eq!(
                inbox.take_pending(None).await.as_slice(),
                std::slice::from_ref(&msg)
            );
            assert!(msg.ack.is_settled());
        }
        assert!(trigger.0.lock().unwrap().is_empty());
        assert!(!dir.path().join("wake.json").exists());
    }

    #[tokio::test]
    async fn writes_prune_old_wakes_but_keep_pending_work_and_unpublished_replies() {
        let dir = tempfile::tempdir().unwrap();
        let wake = open(dir.path(), Arc::new(RecordingTrigger::default()));
        let records = [
            ("handled", Stage::Handled, true),
            ("triggered", Stage::Triggered, true),
            ("uncertain", Stage::Uncertain, true),
            ("pending", Stage::Pending, false),
            ("dispatching", Stage::Dispatching, false),
            ("recent", Stage::Triggered, false),
            ("unpublished", Stage::Handled, false),
        ];
        for (name, _, _) in records {
            wake.offer(&message(name, "operator", true)).await.unwrap();
        }
        let unpublished = MessageId::parse("unpublished").unwrap();
        wake.update(|state| {
            let now = Utc::now();
            let old = now - chrono::Duration::days(8);
            for (name, stage, _) in records {
                let record = state.messages.get_mut(&MessageId::parse(name).unwrap())?;
                record.stage = stage;
                record.received_at = old;
                record.updated_at = if name == "recent" { now } else { old };
            }
            let record = state.messages.get_mut(&unpublished)?;
            record.reply = Some(WakeReply {
                envelope: record.envelope.clone(),
                published: false,
            });
            Some(())
        })
        .await
        .unwrap();
        for (name, _, pruned) in records {
            let id = MessageId::parse(name).unwrap();
            assert_eq!(wake.message(&id).await.is_none(), pruned, "{name}");
        }
    }
}
