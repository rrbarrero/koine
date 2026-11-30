//! The operator: administrators write to agents from the admin panel and
//! read their replies. koined signs for the reserved `operator` id with a
//! key of its own, keeps its card on the bus in every namespace, and keeps
//! each conversation.

use std::sync::Arc;
use std::time::Duration as StdDuration;

use bytes::Bytes;
use chrono::{DateTime, Utc};
use koine_protocol::{
    AgentIdentity, Attachment, Envelope, FileName, MessageId, Namespace, SigningKey, Topic,
};
use sha2::Digest;
use tokio::sync::broadcast;

use super::attachments::{Attachments, DownloadError, UploadError, UploadRequest};
use super::audit::record;
use super::live::LiveCards;
use crate::domain::attachment::StoredAttachment;
use crate::domain::audit::{AuditAction, AuditEvent};
use crate::domain::operator::{self, Direction, OperatorMessage};
use crate::ports::{ByteStream, Clock, OperatorBus, Random, Store, StoreError};

/// Messages of a conversation the panel shows.
pub const CONVERSATION_LIMIT: u32 = 200;
/// Most files in one message.
pub const MAX_FILES: usize = 10;
/// New messages kept for slow panel feeds.
const EVENTS_CAPACITY: usize = 64;
/// How long a send waits for a newly published card to come back.
const CARD_WAIT: StdDuration = StdDuration::from_secs(3);

/// Why a message could not be sent.
#[derive(Debug, thiserror::Error)]
pub enum OperatorError {
    /// Bad request data (`400`).
    #[error("{0}")]
    Invalid(String),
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

/// A file to send.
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
        let to = AgentIdentity::parse(to).map_err(|e| OperatorError::Invalid(e.to_string()))?;
        if to.agent_id().is_operator() {
            return Err(OperatorError::Invalid(
                "cannot write to the operator".into(),
            ));
        }
        if text.trim().is_empty() && files.is_empty() {
            return Err(OperatorError::Invalid("the message is empty".into()));
        }
        if files.len() > MAX_FILES {
            return Err(OperatorError::Invalid(format!(
                "at most {MAX_FILES} files per message"
            )));
        }
        if !self.live.get(&to).is_some_and(|c| c.online) {
            return Err(OperatorError::Offline(to));
        }
        let ns = to.namespace();
        self.ensure_card(ns).await?;
        let id = MessageId::parse(uuid::Uuid::new_v4().simple().to_string())
            .expect("a uuid is a message id");
        let attachments = self.upload(ns, &to, &id, files).await?;
        let now = self.clock.now();
        let mut envelope = Envelope {
            id,
            from: koine_protocol::AgentId::operator(),
            to: Some(to.agent_id().clone()),
            text,
            in_reply_to: None,
            hops: 0,
            sent_at: now,
            attachments,
            signature: None,
        };
        envelope
            .check_limits()
            .map_err(|e| OperatorError::Invalid(e.to_string()))?;
        self.key.sign(&mut envelope);
        self.bus
            .deliver(ns, &envelope)
            .await
            .map_err(|e| OperatorError::Broker(format!("{e:#}")))?;
        let message = OperatorMessage {
            peer: to.clone(),
            direction: Direction::Sent,
            envelope,
            verified: true,
            by: Some(by.to_owned()),
            at: now,
        };
        // Delivered: a storage failure must not make the panel resend it.
        if let Err(e) = self.store.record_message(&message) {
            tracing::warn!(peer = %to, "could not keep a sent message: {e}");
        }
        record(
            &*self.store,
            &AuditEvent::new(now, AuditAction::MessageSent, to.to_string(), by),
        );
        let _ = self.events.send(message.clone());
        Ok(message)
    }

    async fn upload(
        &self,
        ns: &Namespace,
        to: &AgentIdentity,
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
                recipient: Some(to.agent_id().to_string()),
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
        let Some(message) = OperatorMessage::received(&ns, envelope, verified, self.clock.now())
        else {
            return;
        };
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

    /// The latest messages with `peer`, oldest first.
    pub fn conversation(&self, peer: &str) -> Result<Vec<OperatorMessage>, OperatorError> {
        let peer = AgentIdentity::parse(peer).map_err(|e| OperatorError::Invalid(e.to_string()))?;
        Ok(self.store.conversation(&peer, CONVERSATION_LIMIT)?)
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
