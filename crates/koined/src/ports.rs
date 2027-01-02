//! Ports the control plane's use cases depend on.

use std::pin::Pin;

use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use futures_util::Stream;
use koine_protocol::approval::{ApprovalManagement, ApprovalRequest, SignedApproval};
use koine_protocol::{
    AgentCard, AgentId, AgentIdentity, AttachmentKey, Envelope, Group, GroupMode, GroupName,
    Groups, MessageId, Namespace, Roster,
};

use crate::app::waiting::Stopped;
use crate::domain::agent::Agent;
use crate::domain::attachment::StoredAttachment;
use crate::domain::audit::AuditEvent;
use crate::domain::confirmation::{Confirmation, ConfirmationClear, ConfirmationReader};
use crate::domain::device::Device;
use crate::domain::favorite::Favorite;
use crate::domain::host_label::HostLabel;
use crate::domain::invite::{Invite, InviteError};
use crate::domain::janitor::Observation;
use crate::domain::machine::Machine;
use crate::domain::norm::{Norm, Origin};
use crate::domain::operator::{ChatActivity, ChatEntry, GroupActivity, OperatorMessage};
use crate::domain::proposal::{Before, Change, Proposal, Role, State};
use crate::domain::push::PushNotice;
use crate::domain::starred::{MessageContext, MessageRef, StarChange};
use crate::domain::telemetry::{EventQuery, StoredEvent};
use crate::domain::totp::TotpSecret;

/// A stream of bytes (request or object bodies).
pub type ByteStream = Pin<Box<dyn Stream<Item = Result<Bytes, std::io::Error>> + Send>>;

/// Object storage for attachment contents.
#[async_trait]
pub trait ObjectStore: Send + Sync {
    /// Stores exactly `size` bytes from `body` under `key`. Fails if the
    /// body errors or does not match `size`.
    async fn put(&self, key: &str, size: u64, body: ByteStream) -> anyhow::Result<()>;
    /// Streams the object at `key`.
    async fn get(&self, key: &str) -> anyhow::Result<ByteStream>;
    /// Deletes `key` (no error if it does not exist).
    async fn delete(&self, key: &str) -> anyhow::Result<()>;
}

/// What [`CardBus::cards`] read.
#[derive(Debug, Default)]
pub struct CardRead {
    /// Every card found.
    pub cards: Vec<AgentCard>,
    /// How many of them only the exact reads found: the broker had dropped
    /// them from the wildcard read.
    pub missed: usize,
}

/// Retained cards on the broker, seen with the internal account.
#[async_trait]
pub trait CardBus: Send + Sync {
    /// The retained cards of every namespace: one wildcard read, which the
    /// broker cuts to what fits the subscriber's queue, then, on the same
    /// connection, the cards of `expected` it missed, by their exact topics
    /// in batches small enough that the broker drops none.
    async fn cards(&self, expected: &[AgentIdentity]) -> anyhow::Result<CardRead>;
    /// The retained card of one agent, read fresh.
    async fn card(&self, identity: &AgentIdentity) -> anyhow::Result<Option<AgentCard>>;
    /// Whether the agent's bridge answers a liveness probe.
    async fn alive(&self, identity: &AgentIdentity) -> anyhow::Result<bool>;
    /// Clears the retained card.
    async fn delete_card(&self, identity: &AgentIdentity) -> anyhow::Result<()>;
}

/// The operator's side of the broker, with the internal account.
#[async_trait]
pub trait OperatorBus: Send + Sync {
    /// Publishes (retained) the operator's card and waits for the broker.
    async fn publish_card(&self, card: &AgentCard) -> anyhow::Result<()>;
    /// Clears a retained card.
    async fn clear_card(&self, identity: &AgentIdentity) -> anyhow::Result<()>;
    /// Publishes `envelope` on the inbox of its recipient in `namespace` and
    /// waits for the broker.
    async fn deliver(&self, namespace: &Namespace, envelope: &Envelope) -> anyhow::Result<()>;
}

/// Publishes each namespace's working groups, retained, for its bridges.
#[async_trait]
pub trait GroupBus: Send + Sync {
    /// Replaces the retained groups of `ns`.
    async fn publish_groups(&self, ns: &Namespace, groups: &Groups) -> anyhow::Result<()>;
    /// Clears the retained groups of `ns` (deleted namespace).
    async fn clear_groups(&self, ns: &Namespace) -> anyhow::Result<()>;
}

/// Publishes each namespace's roster, retained, for its bridges.
#[async_trait]
pub trait RosterBus: Send + Sync {
    /// Replaces the retained roster of `ns`.
    async fn publish_roster(&self, ns: &Namespace, roster: &Roster) -> anyhow::Result<()>;
    /// Clears the retained roster of `ns` (deleted namespace).
    async fn clear_roster(&self, ns: &Namespace) -> anyhow::Result<()>;
}

/// Current time.
pub trait Clock: Send + Sync {
    /// Now.
    fn now(&self) -> DateTime<Utc>;
}

/// Source of cryptographic randomness.
pub trait Random: Send + Sync {
    /// Fills `buf` with random bytes.
    fn fill(&self, buf: &mut [u8]);
}

/// Control over live broker sessions.
#[async_trait]
pub trait BrokerControl: Send + Sync {
    /// Disconnects the session using `client_id` (by taking it over with the
    /// internal account and leaving at once).
    async fn kick(&self, client_id: &str) -> anyhow::Result<()>;
}

/// Storage failure.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    /// A unique value already exists.
    #[error("{0} already exists")]
    Conflict(String),
    /// The referenced row does not exist.
    #[error("{0} not found")]
    NotFound(String),
    /// The invitation cannot be redeemed.
    #[error(transparent)]
    Invite(#[from] InviteError),
    /// The storage backend failed.
    #[error("storage error: {0}")]
    Backend(String),
}

/// A namespace as the admin panel lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamespaceInfo {
    /// Name.
    pub name: Namespace,
    /// Free text.
    pub description: String,
    /// Creation time.
    pub created_at: DateTime<Utc>,
    /// Enabled agents in it.
    pub enabled_agents: u64,
}

/// A session opened from the panel: where, which client, which folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionLaunch {
    /// The launcher's identity.
    pub launcher: String,
    /// Its machine, as its card said; empty when not known.
    pub host: String,
    /// Client.
    pub client: String,
    /// Project folder.
    pub project: String,
    /// When.
    pub at: DateTime<Utc>,
}

/// What the operator chose about one of the sessions opened often, and
/// the agent last seen in it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionSpot {
    /// The launcher's identity.
    pub launcher: String,
    /// Client.
    pub client: String,
    /// Project folder.
    pub project: String,
    /// Pinned to the top, since then.
    pub pinned_at: Option<DateTime<Utc>>,
    /// Taken off the list then; back once opened again after it.
    pub hidden_at: Option<DateTime<Utc>>,
    /// `<namespace>:<agent>` last seen there.
    pub agent: Option<String>,
    /// Its alias then.
    pub alias: Option<String>,
}

/// Persistent state of the control plane.
pub trait Store: Send + Sync {
    /// Keeps a session opened from the panel; forgets those older than
    /// `keep_after`.
    fn record_session_launch(
        &self,
        launch: &SessionLaunch,
        keep_after: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let _ = (launch, keep_after);
        Ok(())
    }
    /// Those kept from `since` on.
    fn session_launches(&self, since: DateTime<Utc>) -> Result<Vec<SessionLaunch>, StoreError> {
        let _ = since;
        Ok(Vec::new())
    }
    /// The choices kept about sessions opened often.
    fn session_spots(&self) -> Result<Vec<SessionSpot>, StoreError> {
        Ok(Vec::new())
    }
    /// Keeps one.
    fn save_session_spot(&self, spot: &SessionSpot) -> Result<(), StoreError> {
        let _ = spot;
        Ok(())
    }
    /// Creates a namespace.
    fn create_namespace(
        &self,
        ns: &Namespace,
        description: &str,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError>;
    /// Every namespace, by name.
    fn list_namespaces(&self) -> Result<Vec<NamespaceInfo>, StoreError>;
    /// Deletes `ns` with its disabled agents and machines, invitations and
    /// attachment records. `Conflict` while it holds an enabled agent or
    /// machine.
    fn delete_namespace(&self, ns: &Namespace) -> Result<(), StoreError>;
    /// Whether `ns` exists.
    fn namespace_exists(&self, ns: &Namespace) -> Result<bool, StoreError>;
    /// Stores an invitation.
    fn create_invite(&self, invite: &Invite) -> Result<(), StoreError>;
    /// Every invitation, newest first.
    fn list_invites(&self) -> Result<Vec<Invite>, StoreError>;
    /// Deletes an unused invitation and returns it. `Conflict` if it was
    /// already redeemed.
    fn delete_invite(&self, id: &str) -> Result<Invite, StoreError>;
    /// Atomically redeems the invitation whose token hashes to
    /// `invite_hash` and stores the machine `make` builds for its namespace
    /// and name. Nothing changes if any step fails. Returns the machine and
    /// the id of the redeemed invitation. `Conflict` if the namespace
    /// already has a machine with that name.
    fn enroll_machine(
        &self,
        invite_hash: &str,
        requested: Option<AgentId>,
        now: DateTime<Utc>,
        make: &mut dyn FnMut(Namespace, AgentId) -> Machine,
    ) -> Result<(Machine, String), StoreError>;
    /// The machine `<namespace>:<name>`.
    fn machine(&self, identity: &AgentIdentity) -> Result<Option<Machine>, StoreError>;
    /// The machine whose current token has `token_id`.
    fn machine_by_token_id(&self, token_id: &str) -> Result<Option<Machine>, StoreError>;
    /// Persists a machine's state.
    fn save_machine(&self, machine: &Machine) -> Result<(), StoreError>;
    /// Every machine.
    fn list_machines(&self) -> Result<Vec<Machine>, StoreError>;
    /// Deletes a disabled machine. `NotFound` if it does not exist,
    /// `Conflict` while it is enabled or an agent it created is left.
    fn delete_machine(&self, identity: &AgentIdentity) -> Result<(), StoreError>;
    /// Stores a new agent created by a machine. `Conflict` if it exists.
    fn insert_agent(&self, agent: &Agent) -> Result<(), StoreError>;
    /// An agent by identity.
    fn agent(&self, identity: &AgentIdentity) -> Result<Option<Agent>, StoreError>;
    /// The agent whose current token has `token_id`.
    fn agent_by_token_id(&self, token_id: &str) -> Result<Option<Agent>, StoreError>;
    /// Deletes a disabled agent. `NotFound` if it does not exist,
    /// `Conflict` while it is enabled.
    fn delete_agent(&self, identity: &AgentIdentity) -> Result<(), StoreError>;
    /// Persists credential changes and invalidates the agent's MQTT session.
    fn save_agent(&self, agent: &Agent) -> Result<(), StoreError>;
    /// Records a main MQTT session if the authenticated credential is still current.
    fn remember_mqtt_main(&self, agent: &Agent) -> Result<bool, StoreError>;
    /// Main MQTT sessions whose agents and authenticated generations are still valid.
    fn mqtt_main_sessions(&self) -> Result<Vec<(AgentIdentity, u64)>, StoreError>;
    /// Every agent.
    fn list_agents(&self) -> Result<Vec<Agent>, StoreError>;
    /// Argon2id hash of an administrator's password.
    fn admin_password_hash(&self, username: &str) -> Result<Option<String>, StoreError>;
    /// Creates an administrator.
    fn create_admin(
        &self,
        username: &str,
        password_hash: &str,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError>;
    /// How many administrators exist.
    fn admin_count(&self) -> Result<u64, StoreError>;
    /// The administrator's second-factor secret; `None` if not set up (or
    /// no such administrator).
    fn admin_totp(&self, username: &str) -> Result<Option<TotpSecret>, StoreError>;
    /// Sets up the second factor with the step of its first accepted code
    /// and the hashes of the recovery codes. `Conflict` if already set up.
    fn enable_totp(
        &self,
        username: &str,
        secret: &TotpSecret,
        step: u64,
        recovery_hashes: &[String],
    ) -> Result<(), StoreError>;
    /// Records `step` as used if it is later than the last used one, so a
    /// code works only once; `false` if it is not.
    fn use_totp_step(&self, username: &str, step: u64) -> Result<bool, StoreError>;
    /// Spends a recovery code; the codes left, or `None` if it was not one.
    fn use_recovery_code(&self, username: &str, hash: &str) -> Result<Option<u64>, StoreError>;
    /// Removes the second factor and its recovery codes; `false` if there
    /// was none.
    fn reset_totp(&self, username: &str) -> Result<bool, StoreError>;
    /// Creates a working group. `Conflict` if the name is taken,
    /// `NotFound` if the namespace does not exist.
    fn create_group(
        &self,
        ns: &Namespace,
        name: &GroupName,
        description: &str,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError>;
    /// Replaces a group's description.
    fn update_group(
        &self,
        ns: &Namespace,
        name: &GroupName,
        description: &str,
    ) -> Result<(), StoreError>;
    /// Sets or clears (`None`) the name the panel shows for a group.
    /// `Conflict` when another group of the namespace is called that, by
    /// name or alias (case ignored); its own name clears the alias.
    fn set_group_alias(
        &self,
        ns: &Namespace,
        name: &GroupName,
        alias: Option<&str>,
    ) -> Result<(), StoreError>;
    /// Replaces how messages flow in a group.
    fn set_group_mode(
        &self,
        ns: &Namespace,
        name: &GroupName,
        mode: GroupMode,
    ) -> Result<(), StoreError>;
    /// Deletes a group and its memberships.
    fn delete_group(&self, ns: &Namespace, name: &GroupName) -> Result<(), StoreError>;
    /// Adds an agent of the namespace to a group; `false` if it was already
    /// in it. `NotFound` for an unknown group or agent.
    fn add_group_member(
        &self,
        ns: &Namespace,
        name: &GroupName,
        agent: &AgentId,
    ) -> Result<bool, StoreError>;
    /// Removes an agent from a group; `false` if it was not in it.
    fn remove_group_member(
        &self,
        ns: &Namespace,
        name: &GroupName,
        agent: &AgentId,
    ) -> Result<bool, StoreError>;
    /// Every group, by namespace and name, with sorted members. Deleting an
    /// agent or a namespace removes its memberships and groups.
    fn groups(&self) -> Result<Vec<(Namespace, Group)>, StoreError>;
    /// Every host label, by host.
    fn host_labels(&self) -> Result<Vec<HostLabel>, StoreError>;
    /// Sets (`Some`) or removes (`None`) the label of `host`, recording
    /// `audit` in the same transaction when something changed. `false`
    /// if it already was so.
    fn set_host_label(
        &self,
        host: &str,
        label: Option<&str>,
        now: DateTime<Utc>,
        audit: &AuditEvent,
    ) -> Result<bool, StoreError>;
    /// The commands approved beforehand, by agent.
    fn allow_rules(&self) -> Result<Vec<crate::domain::allow_rule::AllowRule>, StoreError>;
    /// Approves beforehand the commands of `agent` that `cover` says.
    /// The same again changes nothing. `NotFound`: no such agent;
    /// `Conflict`: past the most allowed.
    fn add_allow_rule(
        &self,
        agent: &AgentIdentity,
        cover: &crate::domain::allow_rule::Cover,
        audit: &AuditEvent,
    ) -> Result<(), StoreError>;
    /// Removes a rule; `false` if there was none.
    fn remove_allow_rule(&self, id: i64, audit: &AuditEvent) -> Result<bool, StoreError>;
    /// Counts one more command that a rule approved.
    fn allow_rule_used(&self, id: i64, now: DateTime<Utc>) -> Result<(), StoreError>;
    /// The pictures administrators chose for agents, by agent.
    fn pictures(&self) -> Result<Vec<crate::domain::picture::Picture>, StoreError>;
    /// Chooses the picture of `agent`, or with `None` leaves it its own.
    /// `NotFound`: no such agent.
    fn set_picture(
        &self,
        agent: &AgentIdentity,
        emoji: Option<&str>,
        now: DateTime<Utc>,
        audit: &AuditEvent,
    ) -> Result<(), StoreError>;
    /// The operator's favorite chats, in the order they were added. Deleting
    /// an agent or a group removes its own.
    fn favorites(&self) -> Result<Vec<Favorite>, StoreError>;
    /// Adds a favorite: `false` if it already was one, `NotFound` if its
    /// agent or group does not exist, `Conflict` past the most allowed.
    fn add_favorite(&self, chat: &Favorite, now: DateTime<Utc>) -> Result<bool, StoreError>;
    /// Removes a favorite; `false` if it was not one.
    fn remove_favorite(&self, chat: &Favorite) -> Result<bool, StoreError>;
    /// Records a verified attachment.
    fn insert_attachment(&self, attachment: &StoredAttachment) -> Result<(), StoreError>;
    /// An attachment by key.
    fn attachment(&self, key: &AttachmentKey) -> Result<Option<StoredAttachment>, StoreError>;
    /// Every attachment not expired at `now`, the latest first.
    fn attachments(&self, now: DateTime<Utc>) -> Result<Vec<StoredAttachment>, StoreError>;
    /// Attachments expired at `now`.
    fn expired_attachments(&self, now: DateTime<Utc>) -> Result<Vec<AttachmentKey>, StoreError>;
    /// Removes an attachment record.
    fn delete_attachment(&self, key: &AttachmentKey) -> Result<(), StoreError>;
    /// Keeps an attachment until `until` at least.
    fn renew_attachment(&self, key: &AttachmentKey, until: DateTime<Utc>)
    -> Result<(), StoreError>;
    /// Every janitor observation.
    fn observations(&self) -> Result<Vec<Observation>, StoreError>;
    /// Replaces every janitor observation at once.
    fn replace_observations(&self, observations: &[Observation]) -> Result<(), StoreError>;
    /// Appends to the audit trail (old entries may be pruned).
    fn record_event(&self, event: &AuditEvent) -> Result<(), StoreError>;
    /// The latest `limit` audit events, newest first.
    fn recent_events(&self, limit: u32) -> Result<Vec<AuditEvent>, StoreError>;
    /// The operator's approval policy for an agent, off by default.
    fn approval_management(&self, agent: &AgentIdentity) -> Result<ApprovalManagement, StoreError>;
    /// Changes one conversation override or the whole agent and cancels requests
    /// that are no longer managed.
    fn set_approval_management(
        &self,
        agent: &AgentIdentity,
        conversation: Option<&str>,
        managed: bool,
        audit: &AuditEvent,
    ) -> Result<(), StoreError>;
    /// Adds an approval while it is managed, with an audit event on first delivery.
    fn begin_approval(
        &self,
        request: &ApprovalRequest,
        audit: &AuditEvent,
    ) -> Result<bool, StoreError>;
    /// The current decision (if any), scoped to the calling agent.
    fn approval_status(
        &self,
        agent: &AgentIdentity,
        id: &koine_protocol::MessageId,
        now: DateTime<Utc>,
    ) -> Result<crate::domain::approval::ApprovalStatus, StoreError>;
    /// Active requests waiting for a decision.
    fn pending_approvals(&self, now: DateTime<Utc>) -> Result<Vec<ApprovalRequest>, StoreError>;
    /// Looks up a request that still accepts a decision.
    fn pending_approval(
        &self,
        id: &koine_protocol::MessageId,
        now: DateTime<Utc>,
    ) -> Result<Option<ApprovalRequest>, StoreError>;
    /// Records at most one decision, atomically with its audit event.
    fn decide_approval(
        &self,
        id: &koine_protocol::MessageId,
        decision: &SignedApproval,
        audit: &AuditEvent,
    ) -> Result<bool, StoreError>;
    /// The agent's decided request with its decision, used up: it is found
    /// once.
    fn take_approval(
        &self,
        agent: &AgentIdentity,
        id: &koine_protocol::MessageId,
    ) -> Result<Option<(ApprovalRequest, SignedApproval)>, StoreError>;
    /// Withdraws the agent's own request while it still awaits a decision,
    /// atomically with its audit event. `false` if nothing was withdrawn.
    fn cancel_approval(
        &self,
        agent: &AgentIdentity,
        id: &koine_protocol::MessageId,
        audit: &AuditEvent,
    ) -> Result<bool, StoreError>;
    /// Forgets the commands of answered requests and removes the expired
    /// ones, whether or not another request arrives.
    fn settle_approvals(&self, now: DateTime<Utc>) -> Result<(), StoreError>;
    /// The operator's signing key, storing `fresh` if there is none yet.
    fn operator_key(&self, fresh: &[u8; 32]) -> Result<[u8; 32], StoreError>;
    /// Keeps a message of the operator (old ones may be pruned, but not starred ones). `false` if
    /// it was already kept (a redelivery).
    fn record_message(&self, message: &OperatorMessage) -> Result<bool, StoreError>;
    /// The latest `limit` direct messages between the operator and `peer`,
    /// oldest first: what belongs to a group is in the group's conversation.
    fn conversation(&self, peer: &AgentIdentity, limit: u32) -> Result<Vec<ChatEntry>, StoreError>;
    /// Each agent and working group the operator has messages with: when
    /// the latest was and how many are unread. A message of a group counts
    /// for the group, not for its agent.
    fn activity(&self) -> Result<(Vec<ChatActivity>, Vec<GroupActivity>), StoreError>;
    /// Marks every message received from `peer` so far as read.
    fn mark_read(&self, peer: &AgentIdentity) -> Result<(), StoreError>;
    /// The operator wrote to `peer`, in `group` or directly: the questions of
    /// that agent there wait no more. `false` if there were none.
    fn answer_questions(
        &self,
        peer: &AgentIdentity,
        group: Option<&GroupName>,
    ) -> Result<bool, StoreError>;
    /// The question `message` needs no answer. `false` if it did not wait.
    fn put_question_away(&self, message: &MessageRef) -> Result<bool, StoreError>;
    /// Marks every message of the conversation of `group` so far as read.
    fn mark_group_read(&self, namespace: &Namespace, group: &GroupName) -> Result<(), StoreError>;
    /// The working group of the message `message_id` the operator sent to
    /// `peer`, if it was sent to a group.
    fn sent_group(
        &self,
        peer: &AgentIdentity,
        message_id: &str,
    ) -> Result<Option<GroupName>, StoreError>;
    /// The latest `limit` entries of the conversation of `group` in
    /// `namespace`, oldest first.
    fn group_conversation(
        &self,
        namespace: &Namespace,
        group: &GroupName,
        limit: u32,
    ) -> Result<Vec<ChatEntry>, StoreError>;
    /// Stars a kept message, which then is not pruned. `None` if it already
    /// was, `NotFound` if it is not kept, `Conflict` past the most allowed.
    fn star_message(
        &self,
        message: &MessageRef,
        now: DateTime<Utc>,
    ) -> Result<Option<StarChange>, StoreError>;
    /// Removes a star; `None` if there was none. The message can be pruned
    /// again when the next one arrives.
    fn unstar_message(&self, message: &MessageRef) -> Result<Option<StarChange>, StoreError>;
    /// Every starred message, or those of `chat`; the latest message first.
    fn starred_messages(&self, chat: Option<&Favorite>) -> Result<Vec<ChatEntry>, StoreError>;
    /// A kept message with at most `each` entries of its conversation at
    /// either side. `NotFound` if it is not kept.
    fn message_context(
        &self,
        message: &MessageRef,
        each: u32,
    ) -> Result<MessageContext, StoreError>;
}

/// Storage of operational events, with retention.
pub trait EventLog: Send + Sync {
    /// Appends `events` in one transaction.
    fn append_events(&self, events: &[StoredEvent]) -> Result<(), StoreError>;
    /// Events matching `query`, newest first.
    fn query_events(&self, query: &EventQuery) -> Result<Vec<StoredEvent>, StoreError>;
    /// Removes events older than `before`, then all but the newest `keep`.
    /// Returns how many went.
    fn prune_events(&self, before: DateTime<Utc>, keep: u64) -> Result<u64, StoreError>;
    /// What each agent with events at or after `since` did, added up.
    fn event_counters(
        &self,
        since: DateTime<Utc>,
    ) -> Result<
        std::collections::HashMap<AgentIdentity, crate::domain::telemetry::Counters>,
        StoreError,
    >;
    /// The rows usage is worked out from: events at or after `since`.
    fn usage_rows(&self, since: DateTime<Utc>) -> Result<crate::domain::usage::Rows, StoreError>;
}

/// Storage of the quota reserves, one per client.
pub trait ReserveStore: Send + Sync {
    /// Every reserve set so far, by client.
    fn quota_reserves(
        &self,
    ) -> Result<std::collections::BTreeMap<String, koine_protocol::QuotaReserve>, StoreError>;
    /// Sets `client`'s reserve.
    fn set_quota_reserve(
        &self,
        client: &str,
        reserve: koine_protocol::QuotaReserve,
        at: DateTime<Utc>,
        by: &str,
    ) -> Result<(), StoreError>;
    /// Agents that ignore the reserve at `now`, and until when.
    fn quota_overrides(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<(AgentIdentity, DateTime<Utc>)>, StoreError>;
    /// Lets `agent` ignore the reserve until `until`.
    fn set_quota_override(
        &self,
        agent: &AgentIdentity,
        until: DateTime<Utc>,
        at: DateTime<Utc>,
        by: &str,
    ) -> Result<(), StoreError>;
    /// Ends `agent`'s override; whether one was running at `now`.
    fn clear_quota_override(
        &self,
        agent: &AgentIdentity,
        now: DateTime<Utc>,
    ) -> Result<bool, StoreError>;
}

/// Storage of group tasks, who coordinates each group and what each agent
/// may do.
pub trait TaskStore: Send + Sync {
    /// Every task, by id.
    fn tasks(&self) -> Result<Vec<crate::domain::task::Task>, StoreError>;
    /// The task `id`.
    fn task(&self, id: &str) -> Result<Option<crate::domain::task::Task>, StoreError>;
    /// Saves `task` whole (new or changed).
    fn save_task(&self, task: &crate::domain::task::Task) -> Result<(), StoreError>;
    /// Who coordinates each group that has someone.
    fn coordinators(
        &self,
    ) -> Result<Vec<(Namespace, GroupName, crate::domain::task::Coordinators)>, StoreError>;
    /// Sets who coordinates `group`.
    fn set_coordinators(
        &self,
        ns: &Namespace,
        group: &GroupName,
        who: &crate::domain::task::Coordinators,
    ) -> Result<(), StoreError>;
    /// The capabilities of every agent that has some.
    fn capabilities(&self) -> Result<Vec<(AgentIdentity, Vec<String>)>, StoreError>;
    /// Replaces `agent`'s capabilities.
    fn set_capabilities(&self, agent: &AgentIdentity, list: &[String]) -> Result<(), StoreError>;
}

/// An agent whose confirmations stay in its client.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct UnseenConfirmations {
    /// `<namespace>:<agent>`.
    pub agent: String,
    /// How many.
    pub count: u32,
    /// The first of them.
    pub first: DateTime<Utc>,
    /// The latest.
    pub last: DateTime<Utc>,
}

/// Storage of the record of confirmations.
pub trait ConfirmationStore: Send + Sync {
    /// Keeps `new`, or its new state. Of an agent that is gone, nothing.
    fn save_confirmation(&self, new: &Confirmation) -> Result<(), StoreError>;
    /// The one with this id.
    fn confirmation(&self, id: &str) -> Result<Option<Confirmation>, StoreError>;
    /// Those asked from `since` on, of `agent` or of all, latest first.
    fn confirmations(
        &self,
        since: DateTime<Utc>,
        agent: Option<&str>,
    ) -> Result<Vec<Confirmation>, StoreError>;
    /// Those of [`Self::confirmations`] recorded as waiting, whether or not
    /// their time is over.
    fn waiting_confirmations(
        &self,
        since: DateTime<Utc>,
        agent: Option<&str>,
    ) -> Result<Vec<Confirmation>, StoreError>;
    /// Drops those asked before `before` and all but the latest `max`.
    fn prune_confirmations(&self, before: DateTime<Utc>, max: u32) -> Result<(), StoreError>;
    /// Counts what stays in `agent`'s client from `since` on, or, `hidden`,
    /// not at all.
    fn quiet_confirmations(
        &self,
        agent: &AgentIdentity,
        since: DateTime<Utc>,
        hidden: bool,
    ) -> Result<(), StoreError>;
    /// The agents with confirmations that stayed in their client from
    /// `since` on because nobody manages them.
    fn unseen_confirmations(
        &self,
        since: DateTime<Utc>,
    ) -> Result<Vec<UnseenConfirmations>, StoreError>;
    /// Lets `reader.agent` read the record; one already reading keeps its
    /// first `since`.
    fn grant_reader(&self, reader: &ConfirmationReader) -> Result<(), StoreError> {
        let _ = reader;
        Err(StoreError::Backend("readers are not kept here".into()))
    }
    /// Takes it back; whether it was there.
    fn remove_reader(&self, agent: &str) -> Result<bool, StoreError> {
        let _ = agent;
        Err(StoreError::Backend("readers are not kept here".into()))
    }
    /// The agents that may read the record.
    fn readers(&self) -> Result<Vec<ConfirmationReader>, StoreError> {
        Err(StoreError::Backend("readers are not kept here".into()))
    }
    /// Keeps a clear.
    fn save_clear(&self, clear: &ConfirmationClear) -> Result<(), StoreError> {
        let _ = clear;
        Err(StoreError::Backend("clears are not kept here".into()))
    }
    /// Undoes one; whether it was there.
    fn remove_clear(&self, id: &str) -> Result<bool, StoreError> {
        let _ = id;
        Err(StoreError::Backend("clears are not kept here".into()))
    }
    /// Every clear kept, oldest first.
    fn clears(&self) -> Result<Vec<ConfirmationClear>, StoreError> {
        Ok(Vec::new())
    }
    /// When the operator was last told of `what` and has not looked since.
    fn told(&self, what: &str) -> Result<Option<DateTime<Utc>>, StoreError> {
        let _ = what;
        Ok(None)
    }
    /// Keeps that, or forgets it (`None`) once the operator looked.
    fn set_told(&self, what: &str, at: Option<DateTime<Utc>>) -> Result<(), StoreError> {
        let _ = (what, at);
        Ok(())
    }
    /// From when `agent`'s confirmations that stay in its client are told,
    /// and whether that is hidden.
    fn quiet_of(&self, agent: &str) -> Result<Option<(DateTime<Utc>, bool)>, StoreError> {
        let _ = agent;
        Ok(None)
    }
}

/// Storage of the norms of groups.
pub trait NormStore: Send + Sync {
    /// Every norm, by group, oldest first.
    fn norms(&self) -> Result<Vec<Norm>, StoreError>;
    /// Makes changes to norms of `ns`, all or none, in the name of the audit
    /// event's actor, and returns the new norms. `Err` with why the group
    /// cannot take them.
    fn change_norms(
        &self,
        ns: &Namespace,
        changes: &[Change],
        origin: &Origin,
        audit: &AuditEvent,
    ) -> Result<Result<Vec<Norm>, String>, StoreError>;
    /// Marks as confirmed the norms with those ids, all or none: `false` if
    /// the text of any is not the one given.
    fn confirm_norms(
        &self,
        seen: &[(String, String)],
        audit: &AuditEvent,
    ) -> Result<bool, StoreError>;
    /// When the last notice of norms to confirm was opened. Opens one if it
    /// is time for it.
    fn norm_review(&self, now: DateTime<Utc>) -> Result<Option<DateTime<Utc>>, StoreError>;
}

/// Storage of what agents propose and of their roles.
pub trait ProposalStore: NormStore {
    /// What each of `changes` would replace now.
    fn befores(&self, ns: &Namespace, changes: &[Change]) -> Result<Vec<Before>, StoreError>;
    /// Every proposal kept, oldest first.
    fn proposals(&self) -> Result<Vec<Proposal>, StoreError>;
    /// Keeps `new` and closes the open ones it replaces.
    fn add_proposal(
        &self,
        new: &Proposal,
        replaced: &[String],
        audit: &AuditEvent,
    ) -> Result<(), StoreError>;
    /// Closes an open proposal without applying it; `None` if it is not
    /// open.
    fn close_proposal(
        &self,
        id: &str,
        state: State,
        by: Option<&str>,
        note: Option<&str>,
        audit: &AuditEvent,
    ) -> Result<Option<Proposal>, StoreError>;
    /// Applies `changes` and closes `proposal`, all or none, in the name of
    /// the audit event's actor. `Err` with what is there now if that is not
    /// `seen`.
    fn approve_proposal(
        &self,
        proposal: &Proposal,
        changes: &[Change],
        seen: &[Before],
        audit: &AuditEvent,
    ) -> Result<Result<Proposal, Vec<Before>>, StoreError>;
    /// The role of every agent that has one.
    fn roles(&self) -> Result<Vec<Role>, StoreError>;
    /// Sets an agent's role, empty for none, in the name of the audit
    /// event's actor. `false` if it was already so.
    fn set_role(
        &self,
        agent: &AgentIdentity,
        text: &str,
        audit: &AuditEvent,
    ) -> Result<bool, StoreError>;
}

/// Storage of what is known of agents that may be stuck: the open sessions
/// where koine stopped, and the notices put away.
pub trait WaitStore: Send + Sync {
    /// Those kept last.
    fn stopped(&self) -> Result<Vec<Stopped>, StoreError>;
    /// Keeps `now` in their place.
    fn keep_stopped(&self, now: &[Stopped]) -> Result<(), StoreError>;
    /// The waits whose notification was withdrawn because the agent went
    /// away, with their agent and whether koine stopped.
    fn withdrawn_waits(&self) -> Result<Vec<(MessageId, AgentIdentity, bool)>, StoreError>;
    /// Keeps `now` in their place.
    fn keep_withdrawn(&self, now: &[(MessageId, AgentIdentity, bool)]) -> Result<(), StoreError>;
    /// The waits whose notice was put away.
    fn hidden_waits(&self) -> Result<Vec<MessageId>, StoreError>;
    /// Puts away the notice of a wait.
    fn hide_wait(&self, id: &MessageId, at: DateTime<Utc>) -> Result<(), StoreError>;
    /// Whether `agent` is enrolled.
    fn is_agent(&self, agent: &AgentIdentity) -> Result<bool, StoreError>;
}

/// Storage of the administrators' devices.
pub trait DeviceStore: Send + Sync {
    /// Stores a new device with its audit event.
    fn insert_device(&self, device: &Device, audit: &AuditEvent) -> Result<(), StoreError>;
    /// The device `id`.
    fn device(&self, id: &str) -> Result<Option<Device>, StoreError>;
    /// Every device, newest first.
    fn devices(&self) -> Result<Vec<Device>, StoreError>;
    /// Records a sign-in of `id` with its audit event; `false` if it is gone.
    fn device_used(
        &self,
        id: &str,
        at: DateTime<Utc>,
        audit: &AuditEvent,
    ) -> Result<bool, StoreError>;
    /// Deletes `id` with its audit event; `false` if it is gone.
    fn delete_device(&self, id: &str, audit: &AuditEvent) -> Result<bool, StoreError>;
    /// Sets or clears where `id` gets notifications, taking the token from
    /// any other device; `false` if it is gone.
    fn set_push_token(&self, id: &str, token: Option<&str>) -> Result<bool, StoreError>;
    /// The push token of every device that has one.
    fn push_tokens(&self) -> Result<Vec<String>, StoreError>;
    /// Clears `token` from the device that still has it.
    fn forget_push_token(&self, token: &str) -> Result<(), StoreError>;
}

/// Why a notification was not taken. Never carries the device's token.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PushError {
    /// The app is gone from the device: its token will never work again.
    #[error("the device is no longer registered")]
    Unregistered,
    /// Try again, after this long if the service said so.
    #[error("{reason}")]
    Retry {
        /// What happened.
        reason: String,
        /// The wait the service asks for.
        after: Option<std::time::Duration>,
    },
    /// Trying again would not help.
    #[error("{0}")]
    Refused(String),
}

/// Sends notifications to devices.
#[async_trait]
pub trait PushSender: Send + Sync {
    /// Sends `notice`, useful for `ttl_secs` more, to the device behind
    /// `token`.
    async fn send(&self, token: &str, notice: &PushNotice, ttl_secs: u64) -> Result<(), PushError>;
}
