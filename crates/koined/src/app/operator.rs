//! The operator: administrators write to agents from the admin panel and
//! read their replies. koined signs for the reserved `operator` id with a
//! key of its own, keeps its card on the bus in every namespace, and keeps
//! each conversation.

mod approvals;
pub mod asked_open;
pub mod frequent;
pub use approvals::Read;
mod launch;
pub mod reopen;
mod terminal;

pub use terminal::{LauncherHistory, LauncherScreen, Watch};

use std::sync::Arc;
use std::time::Duration as StdDuration;

use bytes::Bytes;
use chrono::{DateTime, Utc};
use koine_protocol::{
    AgentId, AgentIdentity, Attachment, Envelope, FileName, Group, GroupName, MessageId, Namespace,
    SigningKey, Topic,
};
use sha2::Digest;
use tokio::sync::broadcast;

use super::attachments::{Attachments, DownloadError, UploadError, UploadRequest};
use super::audit::record;
use super::live::LiveCards;
use crate::domain::attachment::StoredAttachment;
use crate::domain::audit::{AuditAction, AuditEvent};
use crate::domain::operator::{
    self, ChatActivity, ChatEntry, Direction, GroupActivity, OperatorMessage,
};
use crate::domain::starred::MessageRef;
use crate::ports::{ByteStream, Clock, OperatorBus, Random, Store, StoreError};

/// Messages of a conversation the panel shows.
pub const CONVERSATION_LIMIT: u32 = 200;
/// Most files in one message.
pub const MAX_FILES: usize = 10;
/// New messages kept for slow panel feeds.
const EVENTS_CAPACITY: usize = 64;
/// Pending ticks per reader; a lagging reader reads the list again anyway.
const APPROVAL_TICKS: usize = 16;
/// How long a send waits for a newly published card to come back.
const CARD_WAIT: StdDuration = StdDuration::from_secs(3);

/// Why a message could not be sent.
#[derive(Debug, thiserror::Error)]
pub enum OperatorError {
    /// Bad request data (`400`).
    #[error("{0}")]
    Invalid(String),
    /// The host does not allow it (`403`).
    #[error("{0}")]
    Forbidden(String),
    /// The agent is not connected (`409`).
    #[error("{0} is offline; messages only reach connected agents")]
    Offline(AgentIdentity),
    /// An attachment was refused.
    #[error(transparent)]
    Upload(#[from] UploadError),
    /// The broker could not be reached (`502`).
    #[error("broker unavailable: {0}")]
    Broker(String),
    /// Storage failed.
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// A message sent to a working group.
#[derive(Debug)]
pub struct GroupSent {
    /// Id shared by every member's copy.
    pub message_id: MessageId,
    /// One copy per connected member.
    pub sent: Vec<OperatorMessage>,
    /// Members that were not connected and got nothing.
    pub offline: Vec<AgentId>,
}

/// A change to a working group that its agents are told about.
#[derive(Debug, Clone, Copy)]
pub enum GroupChange<'a> {
    /// This agent joined.
    Added(&'a AgentId),
    /// The description changed.
    Described,
    /// The name the panel shows for the group changed.
    Aliased,
    /// This agent left.
    Removed(&'a AgentId),
    /// The group was deleted.
    Deleted,
}

fn new_message_id() -> MessageId {
    MessageId::parse(uuid::Uuid::new_v4().simple().to_string()).expect("a uuid is a message id")
}

fn check_message(text: &str, files: &[OutgoingFile]) -> Result<(), OperatorError> {
    if text.trim().is_empty() && files.is_empty() {
        return Err(OperatorError::Invalid("the message is empty".into()));
    }
    if files.len() > MAX_FILES {
        return Err(OperatorError::Invalid(format!(
            "at most {MAX_FILES} files per message"
        )));
    }
    Ok(())
}

/// Most agents one circular can go to.
pub const MAX_RECIPIENTS: usize = 200;

/// What a circular did for each agent it was meant for.
#[derive(Debug, Default)]
pub struct CircularSent {
    /// One message per connected agent.
    pub sent: Vec<OperatorMessage>,
    /// Agents that were not connected and got nothing.
    pub offline: Vec<AgentIdentity>,
    /// Agents it could not be sent to, with why.
    pub failed: Vec<(String, String)>,
}

/// A file to send.
#[derive(Clone)]
pub struct OutgoingFile {
    /// File name.
    pub name: String,
    /// Contents.
    pub data: Bytes,
}

/// Operator use cases.
pub struct Operator {
    store: Arc<dyn Store>,
    clock: Arc<dyn Clock>,
    bus: Arc<dyn OperatorBus>,
    live: Arc<LiveCards>,
    attachments: Option<Arc<Attachments>>,
    key: SigningKey,
    since: DateTime<Utc>,
    version: String,
    events: broadcast::Sender<OperatorMessage>,
    /// Ticks when a question stops waiting.
    questions: broadcast::Sender<()>,
    /// Ticks when the list of pending tool approvals may have changed.
    approvals: broadcast::Sender<()>,
    /// First messages waiting for sessions opened from the panel.
    first_messages: std::sync::Mutex<Vec<launch::FirstMessage>>,
    /// Sessions agents asked to open.
    asked_opens: asked_open::AskedOpens,
    /// When the bridge of each open prompt last asked for its answer.
    followed: std::sync::Mutex<std::collections::HashMap<MessageId, DateTime<Utc>>>,
    /// Screens of watched launcher sessions, as they arrive.
    screens: broadcast::Sender<terminal::LauncherScreen>,
    /// Histories launchers sent back, as they arrive.
    histories: broadcast::Sender<terminal::LauncherHistory>,
    /// Who watches which terminal at what size, and recent typing requests.
    terminals: terminal::TerminalState,
}

impl Operator {
    /// The operator, with the signing key kept in `store` (created on first
    /// use).
    pub fn new(
        store: Arc<dyn Store>,
        clock: Arc<dyn Clock>,
        random: &dyn Random,
        bus: Arc<dyn OperatorBus>,
        live: Arc<LiveCards>,
        attachments: Option<Arc<Attachments>>,
        version: String,
    ) -> Result<Self, StoreError> {
        let mut fresh = [0u8; 32];
        random.fill(&mut fresh);
        let key = SigningKey::from_bytes(&store.operator_key(&fresh)?);
        let mut typing_key = [0u8; 32];
        random.fill(&mut typing_key);
        let since = clock.now();
        Ok(Self {
            store,
            clock,
            bus,
            live,
            attachments,
            key,
            since,
            version,
            events: broadcast::channel(EVENTS_CAPACITY).0,
            questions: broadcast::channel(APPROVAL_TICKS).0,
            approvals: broadcast::channel(APPROVAL_TICKS).0,
            first_messages: std::sync::Mutex::default(),
            asked_opens: asked_open::AskedOpens::default(),
            screens: broadcast::channel(terminal::SCREENS_CAPACITY).0,
            histories: broadcast::channel(terminal::HISTORIES_CAPACITY).0,
            followed: std::sync::Mutex::default(),
            terminals: terminal::TerminalState::new(typing_key),
        })
    }

    /// Whether files can be attached.
    pub fn attachments_enabled(&self) -> bool {
        self.attachments.is_some()
    }

    /// Largest file, or `None` when attachments are disabled.
    pub fn max_file_bytes(&self) -> Option<u64> {
        self.attachments.as_ref().map(|a| a.max_bytes())
    }

    /// Every later message, sent or received.
    pub fn subscribe(&self) -> broadcast::Receiver<OperatorMessage> {
        self.events.subscribe()
    }

    /// A tick after each change that may alter the pending tool approvals.
    /// Expiry sends none: readers drop a request at its `expires_at`.
    pub fn follow_approvals(&self) -> broadcast::Receiver<()> {
        self.approvals.subscribe()
    }

    fn approvals_changed(&self) {
        // No receiver means no open panel.
        let _ = self.approvals.send(());
    }

    /// Publishes the operator's card where it is missing or stale, and
    /// clears it from namespaces that no longer exist.
    pub async fn ensure_cards(&self) -> anyhow::Result<()> {
        let key = self.key.public_key();
        let namespaces = self.store.list_namespaces()?;
        for ns in &namespaces {
            let identity = operator::identity(&ns.name);
            if !operator::is_current(self.live.get(&identity).as_ref(), key) {
                self.bus.publish_card(&self.card(&ns.name)).await?;
            }
        }
        for card in self.live.snapshot() {
            if card.id.is_operator() && !namespaces.iter().any(|n| n.name == card.namespace) {
                self.bus.clear_card(&card.identity()).await?;
            }
        }
        Ok(())
    }

    fn card(&self, namespace: &Namespace) -> koine_protocol::AgentCard {
        operator::card(namespace, self.key.public_key(), self.since, &self.version)
    }

    /// Makes sure bridges in `namespace` know the operator's key before a
    /// message arrives: they drop signed messages from unknown keys.
    async fn ensure_card(&self, namespace: &Namespace) -> Result<(), OperatorError> {
        let key = self.key.public_key();
        let identity = operator::identity(namespace);
        if operator::is_current(self.live.get(&identity).as_ref(), key) {
            return Ok(());
        }
        let broker = |e: anyhow::Error| OperatorError::Broker(format!("{e:#}"));
        self.bus
            .publish_card(&self.card(namespace))
            .await
            .map_err(broker)?;
        let deadline = tokio::time::Instant::now() + CARD_WAIT;
        while !operator::is_current(self.live.get(&identity).as_ref(), key) {
            if tokio::time::Instant::now() >= deadline {
                return Err(OperatorError::Broker(
                    "the operator's card did not come back from the broker".into(),
                ));
            }
            tokio::time::sleep(StdDuration::from_millis(50)).await;
        }
        Ok(())
    }

    /// Sends `text` and `files` from administrator `by` to the connected
    /// agent `to`.
    pub async fn send(
        &self,
        by: &str,
        to: &str,
        text: String,
        files: Vec<OutgoingFile>,
    ) -> Result<OperatorMessage, OperatorError> {
        self.send_to(by, to, text, files, true).await
    }

    async fn send_to(
        &self,
        by: &str,
        to: &str,
        text: String,
        files: Vec<OutgoingFile>,
        allow_wake: bool,
    ) -> Result<OperatorMessage, OperatorError> {
        let to = AgentIdentity::parse(to).map_err(|e| OperatorError::Invalid(e.to_string()))?;
        if to.agent_id().is_operator() {
            return Err(OperatorError::Invalid(
                "cannot write to the operator".into(),
            ));
        }
        check_message(&text, &files)?;
        let Some(card) = self.live.get(&to).filter(|c| c.online) else {
            return Err(OperatorError::Offline(to));
        };
        let ns = to.namespace();
        self.ensure_card(ns).await?;
        let id = new_message_id();
        let attachments = self
            .upload(ns, Some(to.agent_id()), None, &id, files)
            .await?;
        let mut env = self.envelope(id, None, text, attachments);
        env.wake = allow_wake && card.wake;
        let message = self.deliver(by, ns, env, to.agent_id()).await?;
        record(
            &*self.store,
            &AuditEvent::new(message.at, AuditAction::MessageSent, to.to_string(), by),
        );
        Ok(message)
    }

    /// Sends the same `text` and `files` from administrator `by` to each of
    /// `to` (`<ns>:<agent_id>`, any namespace), as one separate message per
    /// agent, like writing to each in turn. Agents that are not connected
    /// are reported, not queued.
    pub async fn send_many(
        &self,
        by: &str,
        to: &[String],
        text: String,
        files: Vec<OutgoingFile>,
    ) -> Result<CircularSent, OperatorError> {
        check_message(&text, &files)?;
        let mut recipients: Vec<AgentIdentity> = Vec::with_capacity(to.len());
        for id in to {
            let id = AgentIdentity::parse(id.trim())
                .map_err(|e| OperatorError::Invalid(e.to_string()))?;
            if id.agent_id().is_operator() {
                return Err(OperatorError::Invalid(
                    "cannot write to the operator".into(),
                ));
            }
            if !recipients.contains(&id) {
                recipients.push(id);
            }
        }
        if recipients.is_empty() {
            return Err(OperatorError::Invalid("choose at least one agent".into()));
        }
        if recipients.len() > MAX_RECIPIENTS {
            return Err(OperatorError::Invalid(format!(
                "at most {MAX_RECIPIENTS} agents per circular"
            )));
        }
        let mut out = CircularSent::default();
        for id in recipients {
            match self
                .send_to(by, &id.to_string(), text.clone(), files.clone(), false)
                .await
            {
                Ok(m) => out.sent.push(m),
                Err(OperatorError::Offline(id)) => out.offline.push(id),
                // A bad request is the same for everyone: stop.
                Err(e @ (OperatorError::Invalid(_) | OperatorError::Upload(_)))
                    if out.sent.is_empty() =>
                {
                    return Err(e);
                }
                Err(e) => out.failed.push((id.to_string(), e.to_string())),
            }
        }
        Ok(out)
    }

    /// Sends `text` and `files` from administrator `by` to every connected
    /// member of `group` in `ns`, or, when the group's mode lets mentions
    /// choose and `only` (the members named) is not empty, only to them:
    /// each gets its own copy, with the same message id and the group named
    /// in it. A member named that can wake is woken. When replies reach the
    /// whole group, the other members whose bridge follows group modes get
    /// an informative copy, so the replies they see make sense.
    pub async fn send_group(
        &self,
        by: &str,
        ns: &Namespace,
        group: &Group,
        only: &[AgentId],
        text: String,
        files: Vec<OutgoingFile>,
    ) -> Result<GroupSent, OperatorError> {
        check_message(&text, &files)?;
        if let Some(stranger) = only.iter().find(|m| !group.has(m)) {
            return Err(OperatorError::Invalid(format!(
                "{stranger} is not a member of {ns}:{}",
                group.name
            )));
        }
        let only = if group.mode.mentions_only { only } else { &[] };
        let card = |m: &AgentId| self.live.get(&AgentIdentity::new(ns.clone(), m.clone()));
        let (online, offline): (Vec<AgentId>, Vec<AgentId>) = group
            .members
            .iter()
            .filter(|m| !m.is_operator() && (only.is_empty() || only.contains(m)))
            .cloned()
            .partition(|m| card(m).is_some_and(|c| c.online));
        let informed: Vec<AgentId> = if only.is_empty() || !group.mode.replies_to_group {
            Vec::new()
        } else {
            group
                .members
                .iter()
                .filter(|m| !m.is_operator() && !only.contains(m))
                .filter(|m| card(m).is_some_and(|c| c.online && c.group_modes))
                .cloned()
                .collect()
        };
        if online.is_empty() {
            let who = if only.is_empty() {
                "member"
            } else {
                "mentioned member"
            };
            return Err(OperatorError::Invalid(format!(
                "no {who} of {ns}:{} is connected; messages only reach connected agents",
                group.name
            )));
        }
        self.ensure_card(ns).await?;
        let id = new_message_id();
        // Any member may download them, and only members.
        let attachments = self.upload(ns, None, Some(&group.name), &id, files).await?;
        let env = self.envelope(id.clone(), Some(group.name.clone()), text, attachments);
        let mut sent = Vec::with_capacity(online.len());
        for member in &online {
            let mut copy = env.clone();
            // Naming a member asks it to act: wake it if it can be woken.
            copy.wake = !only.is_empty() && card(member).is_some_and(|c| c.wake);
            sent.push(self.deliver(by, ns, copy, member).await?);
        }
        for member in &informed {
            let mut copy = env.clone();
            copy.fyi = true;
            copy.to = Some(member.clone());
            self.key.sign(&mut copy);
            // Best effort: the message itself already went out.
            if let Err(e) = self.bus.deliver(ns, &copy).await {
                tracing::warn!(%ns, %member, "could not send an informative copy: {e:#}");
            }
        }
        record(
            &*self.store,
            &AuditEvent::new(
                self.clock.now(),
                AuditAction::GroupMessageSent,
                format!("{ns}:{}", group.name),
                by,
            ),
        );
        Ok(GroupSent {
            message_id: id,
            sent,
            offline,
        })
    }

    /// Tells the connected agents a group change concerns: an agent added
    /// gets the group's purpose and members, every member gets a new
    /// description, and an agent removed (or every member of a deleted
    /// group) learns it no longer applies. Agents that are not connected
    /// get nothing: their bridge shows their groups when it starts. Returns
    /// the notices sent.
    pub async fn notify_group(
        &self,
        by: &str,
        ns: &Namespace,
        group: &Group,
        change: GroupChange<'_>,
    ) -> Vec<OperatorMessage> {
        self.notify_group_but(by, ns, group, change, None).await
    }

    /// The same, leaving out `but`: it learns of the change otherwise.
    pub async fn notify_group_but(
        &self,
        by: &str,
        ns: &Namespace,
        group: &Group,
        change: GroupChange<'_>,
        but: Option<&AgentId>,
    ) -> Vec<OperatorMessage> {
        let (to, text, named): (Vec<AgentId>, String, bool) = match change {
            GroupChange::Added(agent) => (
                vec![agent.clone()],
                format!(
                    "You were added to the working group `{name}` (namespace {ns}). {purpose}\n\n\
                     Members: {members}.\n\nTake your part as described. `broadcast` with \
                     group=\"{name}\" writes to the whole group; `list_groups` shows it again.",
                    name = group.name,
                    purpose = self.purpose(group),
                    members = self.members(ns, group),
                ),
                true,
            ),
            GroupChange::Described => (
                group.members.clone(),
                format!(
                    "The description of your working group `{name}` changed. {purpose}\n\n\
                     Members: {members}.",
                    name = group.name,
                    purpose = self.purpose(group),
                    members = self.members(ns, group),
                ),
                true,
            ),
            GroupChange::Aliased => (
                group.members.clone(),
                match &group.alias {
                    Some(alias) => format!(
                        "Your working group `{name}` (namespace {ns}) is now shown as \"{alias}\" \
                         in the panel. Its name stays `{name}`; when someone calls it \"{alias}\", \
                         they mean this group. `broadcast` accepts either.",
                        name = group.name,
                    ),
                    None => format!(
                        "Your working group `{name}` (namespace {ns}) is shown by its name \
                         `{name}` in the panel again; it no longer has another name.",
                        name = group.name,
                    ),
                },
                true,
            ),
            GroupChange::Removed(agent) => (
                vec![agent.clone()],
                format!(
                    "You were removed from the working group `{}` (namespace {ns}): what it \
                     describes no longer applies to you.",
                    group.name
                ),
                false,
            ),
            GroupChange::Deleted => (
                group.members.clone(),
                format!(
                    "The working group `{}` (namespace {ns}) was deleted: what it described no \
                     longer applies.",
                    group.name
                ),
                false,
            ),
        };
        let online: Vec<AgentId> = to
            .into_iter()
            .filter(|m| !m.is_operator() && Some(m) != but)
            .filter(|m| {
                self.live
                    .get(&AgentIdentity::new(ns.clone(), m.clone()))
                    .is_some_and(|c| c.online)
            })
            .collect();
        if online.is_empty() {
            return Vec::new();
        }
        if let Err(e) = self.ensure_card(ns).await {
            tracing::warn!(%ns, group = %group.name, "could not tell the members: {e}");
            return Vec::new();
        }
        let mut sent = Vec::with_capacity(online.len());
        for member in online {
            let env = self.envelope(
                new_message_id(),
                named.then(|| group.name.clone()),
                text.clone(),
                Vec::new(),
            );
            match self.deliver(by, ns, env, &member).await {
                Ok(m) => sent.push(m),
                Err(e) => tracing::warn!(%ns, %member, group = %group.name, "could not tell: {e}"),
            }
        }
        sent
    }

    fn purpose(&self, group: &Group) -> String {
        if group.description.is_empty() {
            "It has no description yet.".to_owned()
        } else {
            format!("What it works on:\n\n{}", group.description)
        }
    }

    /// `alias (id)` of each member, or just the id when it has no card.
    fn members(&self, ns: &Namespace, group: &Group) -> String {
        if group.members.is_empty() {
            return "none".to_owned();
        }
        group
            .members
            .iter()
            .map(|m| {
                match self
                    .live
                    .get(&AgentIdentity::new(ns.clone(), m.clone()))
                    .and_then(|c| c.alias)
                {
                    Some(alias) => format!("{alias} ({m})"),
                    None => m.to_string(),
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn envelope(
        &self,
        id: MessageId,
        group: Option<GroupName>,
        text: String,
        attachments: Vec<Attachment>,
    ) -> Envelope {
        Envelope {
            id,
            from: AgentId::operator(),
            to: None,
            group,
            wake: false,
            fyi: false,
            for_user: None,
            text,
            in_reply_to: None,
            hops: 0,
            sent_at: self.clock.now(),
            attachments,
            signature: None,
            launch: None,
        }
    }

    /// Signs `env` for `to`, publishes it on its inbox and keeps it in the
    /// conversation.
    async fn deliver(
        &self,
        by: &str,
        ns: &Namespace,
        mut envelope: Envelope,
        to: &AgentId,
    ) -> Result<OperatorMessage, OperatorError> {
        envelope.to = Some(to.clone());
        envelope
            .check_limits()
            .map_err(|e| OperatorError::Invalid(e.to_string()))?;
        self.key.sign(&mut envelope);
        self.bus
            .deliver(ns, &envelope)
            .await
            .map_err(|e| OperatorError::Broker(format!("{e:#}")))?;
        let peer = AgentIdentity::new(ns.clone(), to.clone());
        let message = OperatorMessage {
            peer: peer.clone(),
            direction: Direction::Sent,
            group: envelope.group.clone(),
            envelope,
            verified: true,
            by: Some(by.to_owned()),
            at: self.clock.now(),
        };
        // Delivered: a storage failure must not make the panel resend it.
        if let Err(e) = self.store.record_message(&message) {
            tracing::warn!(%peer, "could not keep a sent message: {e}");
        }
        let _ = self.events.send(message.clone());
        Ok(message)
    }

    async fn upload(
        &self,
        ns: &Namespace,
        to: Option<&AgentId>,
        group: Option<&GroupName>,
        id: &MessageId,
        files: Vec<OutgoingFile>,
    ) -> Result<Vec<Attachment>, OperatorError> {
        if files.is_empty() {
            return Ok(Vec::new());
        }
        let Some(attachments) = &self.attachments else {
            return Err(OperatorError::Invalid("attachments are disabled".into()));
        };
        let me = operator::identity(ns);
        let mut out = Vec::with_capacity(files.len());
        for file in files {
            let name =
                FileName::parse(file.name).map_err(|e| OperatorError::Invalid(e.to_string()))?;
            if out.iter().any(|a: &Attachment| a.name == name) {
                return Err(OperatorError::Invalid(format!(
                    "{} is attached twice",
                    name.as_str()
                )));
            }
            let req = UploadRequest {
                message_id: id.to_string(),
                filename: name.as_str().to_owned(),
                sha256: hex::encode(sha2::Sha256::digest(&file.data)),
                declared_size: file.data.len() as u64,
                recipient: to.map(ToString::to_string),
                group: group.map(ToString::to_string),
            };
            let data = file.data;
            let body: ByteStream = Box::pin(futures_util::stream::once(async move { Ok(data) }));
            out.push(attachments.upload(&me, req, body).await?);
        }
        Ok(out)
    }

    /// Handles a publish on the operator's inbox: keeps a direct message
    /// from an agent, marking whether its signature matches the agent's
    /// card.
    pub fn receive(&self, topic: &str, payload: &[u8]) {
        let Some((ns, Topic::Inbox(to))) = Topic::parse(topic) else {
            return;
        };
        if !to.is_operator() {
            return;
        }
        let envelope: Envelope = match serde_json::from_slice(payload) {
            Ok(e) => e,
            Err(e) => {
                tracing::warn!(%ns, "dropped a malformed message to the operator: {e}");
                return;
            }
        };
        let sender = AgentIdentity::new(ns.clone(), envelope.from.clone());
        let verified = self
            .live
            .get(&sender)
            .and_then(|c| c.public_key)
            .is_some_and(|key| key.verify(&envelope).is_ok());
        let Some(mut message) =
            OperatorMessage::received(&ns, envelope, verified, self.clock.now())
        else {
            return;
        };
        if message.verified
            && let Some(command) = &message.envelope.in_reply_to
        {
            self.launcher_answered(&message.peer, command, &message.envelope.text);
        }
        // A message names its group only if it is genuine and its sender
        // is a member: anyone else could slip into a group's conversation.
        if let Some(name) = message.group.take()
            && message.verified
            && self.is_member(&ns, &name, &message.envelope.from)
        {
            message.group = Some(name);
        }
        // A reply belongs to the group of the message it answers. Bridges
        // before the group was kept in replies leave it out.
        if message.group.is_none()
            && let Some(parent) = &message.envelope.in_reply_to
        {
            match self.store.sent_group(&message.peer, parent.as_str()) {
                Ok(group) => message.group = group,
                Err(e) => {
                    tracing::warn!(peer = %message.peer, "could not look up a reply's group: {e}")
                }
            }
        }
        match self.store.record_message(&message) {
            Ok(true) => {
                let _ = self.events.send(message);
            }
            Ok(false) => {}
            Err(e) => {
                tracing::warn!(peer = %message.peer, "could not keep a received message: {e}")
            }
        }
    }

    /// Whether `agent` belongs to group `name` of `ns`.
    fn is_member(&self, ns: &Namespace, name: &GroupName, agent: &AgentId) -> bool {
        match self.store.groups() {
            Ok(groups) => groups
                .iter()
                .any(|(n, g)| n == ns && &g.name == name && g.has(agent)),
            Err(e) => {
                tracing::warn!(%ns, group = %name, "could not check a group's members: {e}");
                false
            }
        }
    }

    /// The latest messages with `peer`, oldest first.
    pub fn conversation(&self, peer: &str) -> Result<Vec<ChatEntry>, OperatorError> {
        let peer = AgentIdentity::parse(peer).map_err(|e| OperatorError::Invalid(e.to_string()))?;
        Ok(self.store.conversation(&peer, CONVERSATION_LIMIT)?)
    }

    /// Each chat the operator has messages in: when the latest was, and
    /// what is unread.
    pub fn activity(&self) -> Result<(Vec<ChatActivity>, Vec<GroupActivity>), OperatorError> {
        Ok(self.store.activity()?)
    }

    /// Marks the chat with `peer` read up to its latest message.
    pub fn mark_read(&self, peer: &str) -> Result<(), OperatorError> {
        let peer = AgentIdentity::parse(peer).map_err(|e| OperatorError::Invalid(e.to_string()))?;
        Ok(self.store.mark_read(&peer)?)
    }

    /// A tick when a question of an agent stops waiting.
    pub fn follow_questions(&self) -> broadcast::Receiver<()> {
        self.questions.subscribe()
    }

    /// The operator wrote `sent`, a person and not koined in their name: the
    /// questions of those agents in that chat are answered.
    pub fn answered(&self, sent: &[OperatorMessage]) {
        let mut changed = false;
        for m in sent {
            match self.store.answer_questions(&m.peer, m.group.as_ref()) {
                Ok(some) => changed |= some,
                Err(e) => tracing::warn!(peer = %m.peer, "could not close its questions: {e}"),
            }
        }
        if changed {
            // No receivers is fine: nobody is looking.
            let _ = self.questions.send(());
        }
    }

    /// The question `message` needs no answer; again does nothing.
    pub fn put_question_away(&self, message: &MessageRef) -> Result<(), OperatorError> {
        if self.store.put_question_away(message)? {
            let _ = self.questions.send(());
        }
        Ok(())
    }

    /// Marks the conversation of `group` in `ns` read up to its latest
    /// message.
    pub fn mark_group_read(&self, ns: &Namespace, group: &GroupName) -> Result<(), OperatorError> {
        Ok(self.store.mark_group_read(ns, group)?)
    }

    /// The latest entries of the conversation of `group` in `ns`, oldest
    /// first.
    pub fn group_conversation(
        &self,
        ns: &Namespace,
        group: &GroupName,
    ) -> Result<Vec<ChatEntry>, OperatorError> {
        Ok(self
            .store
            .group_conversation(ns, group, CONVERSATION_LIMIT)?)
    }

    /// The pictures administrators chose for agents.
    pub fn pictures(&self) -> Result<Vec<crate::domain::picture::Picture>, StoreError> {
        self.store.pictures()
    }

    /// Administrator `by` chooses the picture of `agent`, or with `None`
    /// leaves it its own.
    pub fn set_picture(
        &self,
        by: &str,
        agent: &AgentIdentity,
        emoji: Option<&str>,
    ) -> Result<(), StoreError> {
        let subject = emoji.map_or_else(|| agent.to_string(), |e| format!("{agent} {e}"));
        let now = self.clock.now();
        let audit = AuditEvent::new(now, AuditAction::PictureChanged, subject, by);
        self.store.set_picture(agent, emoji, now, &audit)
    }

    /// A file of a message the operator sent or received.
    pub async fn download(
        &self,
        key: &str,
    ) -> Result<(StoredAttachment, ByteStream), DownloadError> {
        let Some(attachments) = &self.attachments else {
            return Err(DownloadError::NotFound);
        };
        let parsed =
            koine_protocol::AttachmentKey::parse(key).map_err(|_| DownloadError::NotFound)?;
        attachments
            .download(&operator::identity(parsed.namespace()), key)
            .await
    }
}
