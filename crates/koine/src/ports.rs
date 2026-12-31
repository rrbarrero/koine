//! Ports: the traits the application core depends on. Adapters implement
//! them; `main.rs` wires concrete adapters in.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::time::Duration;

use async_trait::async_trait;
use koine_protocol::{
    AgentCard, AgentId, AgentIdentity, AgentKind, AgentQuota, Alias, Attachment, Envelope, Groups,
};
use serde_json::{Map, Value};

/// Connection to the message bus.
#[async_trait]
pub trait BusPort: Send + Sync {
    /// This bridge's `<namespace>:<agent_id>`.
    fn identity(&self) -> &AgentIdentity;
    /// This bridge's alias now.
    fn alias(&self) -> Alias;
    /// Changes the alias on this bridge's card and republishes it.
    async fn set_alias(&self, alias: Alias) -> anyhow::Result<()>;
    /// The cards retained in the namespace, read again from the broker, so
    /// none it dropped on the way here is missing.
    async fn read_agents(&self) -> anyhow::Result<Vec<AgentCard>>;
    /// Cards currently retained in this bridge's namespace.
    async fn agents(&self) -> Vec<AgentCard>;
    /// Gets the sender's card, waiting up to `key_wait` for a published key.
    /// Returns the current card at the deadline even if it still has no key.
    /// A zero wait returns the current card immediately.
    async fn sender_card(&self, id: &AgentId, key_wait: Duration) -> Option<AgentCard>;
    /// Working groups of the namespace, as the control plane last
    /// published them (none without koined).
    async fn groups(&self) -> Groups;
    /// Waits up to `limit` for the first publish of the groups, so the
    /// agent's own groups can be told when it starts.
    async fn groups_loaded(&self, _limit: std::time::Duration) {}
    /// Publishes `env` and waits for the broker to acknowledge it.
    async fn publish(&self, env: &Envelope) -> anyhow::Result<()>;
    /// Updates this bridge's card with the latest client quota snapshot and republishes it.
    async fn update_quota(&self, _quota: Option<AgentQuota>) -> anyhow::Result<()> {
        Ok(())
    }
    /// Updates this bridge's card with its quota pause and republishes it.
    async fn update_pause(&self, _pause: Option<koine_protocol::QuotaPause>) -> anyhow::Result<()> {
        Ok(())
    }
    /// Last connection error that stopped the bus, if any (e.g. id taken over).
    async fn error(&self) -> Option<String>;
    /// Marks the agent offline and disconnects.
    async fn shutdown(&self);
}

/// Where the last role koined gave is kept, for a start without koined.
pub trait RoleStore: Send + Sync {
    /// The one kept.
    fn load(&self) -> Option<crate::app::role::SavedRole>;
    /// Keeps `role`, or forgets it when there is none.
    fn save(&self, role: Option<&crate::app::role::SavedRole>) -> anyhow::Result<()>;
}

/// Where an alias changed while the agent runs is kept for its next start.
pub trait AliasStore: Send + Sync {
    /// Keeps `alias`.
    fn save(&self, alias: &Alias) -> anyhow::Result<()>;
}

/// What an agent has not read yet.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Unread {
    /// Messages to act on; informative copies do not count.
    pub count: usize,
    /// Who sent them, without repeats.
    pub from: Vec<String>,
    /// When every one is over the turn limit: not before this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl Unread {
    /// Whether the agent should read them now.
    pub fn ready(&self, now: chrono::DateTime<chrono::Utc>) -> bool {
        self.count > 0 && self.ready_at.is_none_or(|at| at <= now)
    }
}

/// Tells `koine wait`, on the same host, what the agent has not read.
pub trait UnreadSignal: Send + Sync {
    /// Replaces what was announced. On return the change is visible: a wait
    /// started after reading the inbox must not end for what was just read.
    fn announce(&self, unread: Unread);
}

/// What the bridge knows about the `koine wait` of its agent, on the same
/// host.
pub trait WaitWatch: Send + Sync {
    /// Whether one was used while this bridge runs and none runs now.
    fn stopped(&self) -> bool;
}

/// Store for message attachments.
#[async_trait]
pub trait BlobStore: Send + Sync {
    /// Uploads `files` for message `message_id`. `recipient` is the addressee
    /// of a direct message and `None` for a broadcast; `group`, the working
    /// group of a message without a single recipient. The server enforces
    /// access with them.
    async fn upload(
        &self,
        message_id: &koine_protocol::MessageId,
        recipient: Option<&AgentId>,
        group: Option<&koine_protocol::GroupName>,
        files: &[PathBuf],
    ) -> anyhow::Result<Vec<Attachment>>;
    /// Downloads `att`, verifying its digest, to `dest` (or a default
    /// directory). Returns the written path and its size.
    async fn fetch(&self, att: &Attachment, dest: Option<&Path>) -> anyhow::Result<(PathBuf, u64)>;
}

/// Tools a target exposes on top of the common ones.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ToolSet {
    /// `wait_message` (reactive listening).
    pub wait_message: bool,
    /// `bind_session` (choose the session messages are pushed into).
    pub bind_session: bool,
}

/// Successful push into the agent session.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Delivered {
    /// Session the message went into, when the target has sessions.
    pub session: Option<String>,
    /// True to keep the session discovered during this push as a binding.
    pub discovered: bool,
}

/// Why a push failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PushError {
    /// Worth retrying later (network, timeout, 5xx, 408, 429).
    #[error("{0}")]
    Transient(String),
    /// The destination is broken (most 4xx): retrying will not fix it.
    #[error("{0}")]
    Permanent(String),
    /// This message alone was refused (413): keep it, go on with the rest.
    #[error("{0}")]
    Rejected(String),
    /// The local push timeout expired: the client may have received it.
    #[error("{0}")]
    TimedOut(String),
}

impl PushError {
    /// Whether the request may have reached the client before the local
    /// timeout, so the push may already have started a model turn.
    pub fn may_have_started(&self) -> bool {
        matches!(self, Self::TimedOut(_))
    }
}

/// A coding-agent client: how messages reach its session and which tools it
/// sees. Adding a client means adding one implementation of this trait.
#[async_trait]
pub trait TargetAdapter: Send + Sync {
    /// Kind published in the agent card.
    fn kind(&self) -> AgentKind;
    /// Whether messages are pushed into the session (otherwise the agent
    /// pulls them with `inbox`, `wait_reply` or `wait_message`).
    fn supports_direct_push(&self) -> bool;
    /// Whether every pushed message is also kept for `inbox` (Claude: the
    /// server cannot tell whether its channel is shown).
    fn keeps_inbox_copy(&self) -> bool {
        false
    }
    /// Whether messages may not show on their own, so the agent should leave
    /// `koine wait` in the background.
    fn uses_wait_command(&self) -> bool {
        false
    }
    /// Whether the bridge may serve this target over loopback HTTP.
    fn supports_http_listen(&self) -> bool {
        false
    }
    /// Target-specific tools.
    fn exposes_tools(&self) -> ToolSet;
    /// Session the caller reports for itself in a tool call's `_meta`, or in
    /// the hidden `__session` hint argument.
    fn caller_session(&self, _meta: &Map<String, Value>, _hint: Option<&str>) -> Option<String> {
        None
    }
    /// Discovers the session to deliver into when none is bound.
    async fn infer_session(&self) -> anyhow::Result<String> {
        anyhow::bail!("binding with no session id is only supported for OpenCode and Codex")
    }
    /// Pushes `msg` into `session` (or a discovered one).
    async fn push(&self, msg: &Inbound, session: Option<&str>) -> Result<Delivered, PushError>;
    /// The bridge bound a new session (from the agent's tool calls, a bind
    /// or a discovery).
    fn session_bound(&self, _session: &str) {}
    /// Target-specific part of the MCP server instructions.
    fn instructions(&self) -> &'static str;
}

/// Starts a turn for a previously stored message. The trigger receives only its ID.
#[async_trait]
pub trait WakeTrigger: Send + Sync {
    /// Runs the configured trigger to completion, or returns an error.
    async fn dispatch(&self, id: &koine_protocol::MessageId) -> anyhow::Result<()>;
}

/// Source of normalized quota snapshots for a coding-agent client.
/// Adding a new client means adding one implementation of this trait.
#[async_trait]
pub trait QuotaProvider: Send + Sync {
    /// Observes client quota updates and sends each valid snapshot on `tx`.
    async fn run(self: Box<Self>, tx: tokio::sync::mpsc::Sender<AgentQuota>);
}

/// Result of checking an inbound envelope's signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verification {
    /// Signature valid for the sender's published key.
    Verified,
    /// Missing or wrong signature, or no key to check against.
    Unverified,
    /// Verification is off.
    Unchecked,
}

/// Tells the broker it no longer needs to keep a received message. The broker
/// redelivers unsettled messages to the next bridge. Clones share one
/// settlement: only the first call acknowledges.
#[derive(Clone, Default)]
pub struct Ack(Option<Arc<AckInner>>);

struct AckInner {
    done: AtomicBool,
    send: Box<dyn Fn() + Send + Sync>,
}

impl Ack {
    /// Settlement that runs `send` once.
    pub fn new(send: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Some(Arc::new(AckInner {
            done: AtomicBool::new(false),
            send: Box::new(send),
        })))
    }

    /// Whether the message was acknowledged (a message without a broker
    /// counts as settled).
    pub fn is_settled(&self) -> bool {
        self.0
            .as_ref()
            .is_none_or(|i| i.done.load(AtomicOrdering::Acquire))
    }

    /// Acknowledges the message, the first time only.
    pub fn settle(&self) {
        if let Some(inner) = &self.0
            && !inner.done.swap(true, AtomicOrdering::AcqRel)
        {
            (inner.send)();
        }
    }
}

impl std::fmt::Debug for Ack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = match &self.0 {
            None => "none",
            Some(i) if i.done.load(AtomicOrdering::Acquire) => "settled",
            Some(_) => "open",
        };
        write!(f, "Ack({state})")
    }
}

/// Every settlement is alike: messages compare by content.
impl PartialEq for Ack {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// A message from the bus with its pending settlement.
pub type Received = (Envelope, Ack);

/// A received message as the agent sees it.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Inbound {
    /// The envelope as received.
    #[serde(flatten)]
    pub envelope: Envelope,
    /// Outcome of the signature check.
    pub verified: Verification,
    /// Written by the user in the admin panel: sent by the reserved
    /// `operator` id with a verified signature.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub from_user: bool,
    /// A line of koine's own to push with it; not part of the message.
    #[serde(skip)]
    pub note: Option<String>,
    /// Settles the message when the bridge no longer needs the broker to keep it.
    #[serde(skip)]
    pub ack: Ack,
}

/// Why a telemetry batch was not taken.
#[derive(Debug, thiserror::Error)]
pub enum SinkError {
    /// koined does not take events: stop sending.
    #[error("telemetry is not accepted")]
    Disabled,
    /// This batch failed; later ones may work.
    #[error("{0}")]
    Failed(String),
}

/// Where the bridge's operational events go (koined).
#[async_trait]
pub trait TelemetrySink: Send + Sync {
    /// Sends one batch.
    async fn send(&self, batch: &koine_protocol::telemetry::Batch) -> Result<(), SinkError>;
}

/// Where the bridge learns the quota reserves koined keeps.
#[async_trait]
pub trait ReserveSource: Send + Sync {
    /// The reserves now.
    async fn fetch(&self) -> anyhow::Result<koine_protocol::QuotaReserves>;
}

/// Tells the client's tool hooks, on this machine, that the agent is
/// paused for quota.
pub trait PauseMarker: Send + Sync {
    /// Marks `pause`, or clears the mark. Called again while paused, so a
    /// mark nobody refreshes stops counting.
    /// `subtask` is the group subtask the agent holds, named in the
    /// hooks' refusal.
    fn mark(
        &self,
        pause: Option<&koine_protocol::QuotaPause>,
        subtask: Option<&str>,
    ) -> anyhow::Result<()>;
}

/// Why koined did not do a task request.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TaskApiError {
    /// This koined has no such thing (older than the bridge).
    #[error("koined does not support this yet: update koined")]
    Unsupported,
    /// koined refused it; the message says why.
    #[error("{0}")]
    Refused(String),
    /// koined could not be reached or failed.
    #[error("koined failed: {0}")]
    Failed(String),
}

/// Group tasks in koined, as the agent's token allows.
#[async_trait]
pub trait TaskApi: Send + Sync {
    /// `GET /api/v1/<path...>`.
    async fn get(&self, path: &[&str]) -> Result<Value, TaskApiError>;
    /// `POST /api/v1/<path...>` with `body`.
    async fn post(&self, path: &[&str], body: Value) -> Result<Value, TaskApiError>;
}

/// A worktree as git reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitState {
    /// Top of the worktree.
    pub path: PathBuf,
    /// Branch checked out.
    pub branch: String,
    /// Commit checked out.
    pub head: String,
    /// Where the branch leaves the task's base.
    pub base: String,
    /// Whether tracked files have changes not committed.
    pub dirty: bool,
}

/// The git repository the bridge runs in, and its worktrees.
#[async_trait]
pub trait Repo: Send + Sync {
    /// The worktree at `path` (one of this repository's), measured against
    /// the task's base branch `base`.
    async fn read(&self, path: &Path, base: &str) -> anyhow::Result<GitState>;
    /// Writes the commits of `state.base..state.branch` to `file`.
    async fn bundle(&self, state: &GitState, file: &Path) -> anyhow::Result<()>;
    /// Whether the repository has `commit`.
    async fn has_commit(&self, commit: &str) -> bool;
    /// Takes in branch `branch` of bundle `file` as ref `incoming`, with
    /// every object checked and no hooks, and checks that it is `head` and
    /// comes from `base`.
    async fn take_in(
        &self,
        file: &Path,
        branch: &str,
        base: &str,
        head: &str,
        incoming: &str,
    ) -> anyhow::Result<()>;
    /// Branch `branch` at `commit`: created, or already there.
    async fn branch_at(&self, branch: &str, commit: &str) -> anyhow::Result<()>;
    /// A new worktree at `path` on a new branch `branch` at `commit`.
    async fn add_worktree(&self, path: &Path, branch: &str, commit: &str) -> anyhow::Result<()>;
    /// A directory next to the repository, named after it and `name`.
    fn sibling(&self, name: &str) -> PathBuf;
    /// The commit branch `branch` is at.
    async fn tip(&self, branch: &str) -> anyhow::Result<String>;
    /// Refuses `remote` unless git would push to exactly that URL: not a
    /// remote's name, and no `url.*.insteadOf` or `pushInsteadOf` rewrite.
    async fn check_remote(&self, remote: &str) -> anyhow::Result<()>;
    /// Pushes exactly `commit` to branch `branch` of `remote`, without force.
    async fn push(&self, remote: &str, commit: &str, branch: &str) -> anyhow::Result<()>;
    /// Top of the repository's main worktree.
    fn top(&self) -> PathBuf;
}

/// The operator's answer to a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperatorAnswer {
    /// Approved, in request `id`.
    Approved(String),
    /// Denied, with the operator's reason.
    Denied(Option<String>),
    /// No answer in time, or no operator to ask.
    None,
}

/// Asks the operator in the panel, whatever the agent's approval
/// management says.
#[async_trait]
pub trait OperatorApproval: Send + Sync {
    /// Asks to approve `summary` (tool `tool`, in `cwd`), waiting up to
    /// `wait`.
    async fn ask(
        &self,
        tool: &str,
        summary: &str,
        cwd: &str,
        wait: Duration,
    ) -> anyhow::Result<OperatorAnswer>;
}
