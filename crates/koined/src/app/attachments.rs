//! Attachment proxy: uploads are counted and hashed while they stream to the
//! object store, and only recorded once size and SHA-256 match what the
//! client declared. Downloads are authorized per recipient.

use std::sync::{Arc, Mutex};

use chrono::Duration;
use futures_util::StreamExt;
use koine_protocol::{
    AgentId, AgentIdentity, Attachment, AttachmentKey, FileName, MessageId, Sha256,
};
use sha2::Digest;

use crate::domain::attachment::StoredAttachment;
use crate::domain::audit::{AuditAction, AuditEvent};
use crate::ports::{ByteStream, Clock, ObjectStore, Store, StoreError};

/// Default largest attachment (25 MiB).
pub const DEFAULT_MAX_BYTES: u64 = 25 * 1024 * 1024;
/// Default attachment lifetime.
pub const DEFAULT_TTL: Duration = Duration::days(7);

/// What the client declares about an upload.
#[derive(Debug, Clone)]
pub struct UploadRequest {
    /// Message the file goes with.
    pub message_id: String,
    /// File name.
    pub filename: String,
    /// Declared digest.
    pub sha256: String,
    /// Declared size.
    pub declared_size: u64,
    /// Recipient agent id (same namespace), `None` for a broadcast.
    pub recipient: Option<String>,
    /// Working group of the caller's namespace the message goes to, when it
    /// has no single recipient: only its members may download the file.
    pub group: Option<String>,
}

/// Why an upload failed.
#[derive(Debug, thiserror::Error)]
pub enum UploadError {
    /// Bad request data (`400`).
    #[error("{0}")]
    Invalid(String),
    /// Larger than declared or than the quota (`413`).
    #[error("attachment too large")]
    TooLarge,
    /// Real size or digest differ from the declared ones (`422`).
    #[error("attachment does not match the declared size or sha256")]
    Mismatch,
    /// The same key was already uploaded (`409`).
    #[error("attachment already exists")]
    Exists,
    /// Storage failure (`500`).
    #[error("storage error: {0}")]
    Backend(String),
}

/// Why a download failed.
#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    /// No such (live) attachment (`404`).
    #[error("attachment not found")]
    NotFound,
    /// The caller is not owner or recipient (`403`).
    #[error("forbidden")]
    Forbidden,
    /// Storage failure (`500`).
    #[error("storage error: {0}")]
    Backend(String),
}

#[derive(Default)]
struct Tally {
    bytes: u64,
    hasher: sha2::Sha256,
    overflow: bool,
}

/// Attachment use cases.
pub struct Attachments {
    store: Arc<dyn Store>,
    objects: Arc<dyn ObjectStore>,
    clock: Arc<dyn Clock>,
    max_bytes: u64,
    ttl: Duration,
}

fn backend(e: impl std::fmt::Display) -> UploadError {
    UploadError::Backend(e.to_string())
}

impl Attachments {
    /// Attachments with a quota of `max_bytes` per file, kept for `ttl`.
    pub fn new(
        store: Arc<dyn Store>,
        objects: Arc<dyn ObjectStore>,
        clock: Arc<dyn Clock>,
        max_bytes: u64,
        ttl: Duration,
    ) -> Self {
        Self {
            store,
            objects,
            clock,
            max_bytes,
            ttl,
        }
    }

    /// Largest file accepted.
    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// Streams `body` into storage for `caller`, verifying it on the fly.
    pub async fn upload(
        &self,
        caller: &AgentIdentity,
        req: UploadRequest,
        body: ByteStream,
    ) -> Result<Attachment, UploadError> {
        let invalid = |e: koine_protocol::InvalidId| UploadError::Invalid(e.to_string());
        let message_id = MessageId::parse(req.message_id).map_err(invalid)?;
        let name = FileName::parse(req.filename).map_err(invalid)?;
        let sha256 = Sha256::parse(req.sha256.to_lowercase()).map_err(invalid)?;
        if req.declared_size > self.max_bytes {
            return Err(UploadError::TooLarge);
        }
        let recipient = req
            .recipient
            .map(AgentId::parse)
            .transpose()
            .map_err(invalid)?;
        // The operator (the admin panel) has no agent record.
        if let Some(to) = recipient.as_ref().filter(|to| !to.is_operator()) {
            let target = AgentIdentity::new(caller.namespace().clone(), to.clone());
            if self.store.agent(&target).map_err(backend)?.is_none() {
                return Err(UploadError::Invalid(format!("unknown recipient {to}")));
            }
        }
        let group = req
            .group
            .map(koine_protocol::GroupName::parse)
            .transpose()
            .map_err(invalid)?
            .filter(|_| recipient.is_none());
        if let Some(name) = &group {
            let ns = caller.namespace();
            let groups = self.store.groups().map_err(backend)?;
            let Some((_, g)) = groups.iter().find(|(n, g)| n == ns && &g.name == name) else {
                return Err(UploadError::Invalid(format!("unknown group {name}")));
            };
            if !caller.agent_id().is_operator() && !g.has(caller.agent_id()) {
                return Err(UploadError::Invalid(format!("not a member of {name}")));
            }
        }
        let key = AttachmentKey::new(
            caller.namespace().clone(),
            caller.agent_id().clone(),
            message_id,
            name,
        );
        if self.store.attachment(&key).map_err(backend)?.is_some() {
            return Err(UploadError::Exists);
        }

        // Count and hash while streaming; stop as soon as the body exceeds
        // what was declared (which is already within the quota).
        let limit = req.declared_size;
        let tally = Arc::new(Mutex::new(Tally::default()));
        let counter = tally.clone();
        let checked: ByteStream = Box::pin(body.map(move |chunk| {
            let chunk = chunk?;
            let mut t = counter.lock().expect("tally");
            t.bytes += chunk.len() as u64;
            if t.bytes > limit {
                t.overflow = true;
                return Err(std::io::Error::other("body larger than declared"));
            }
            t.hasher.update(&chunk);
            Ok(chunk)
        }));
        let object_key = key.to_string();
        let put = self.objects.put(&object_key, limit, checked).await;
        let (bytes, overflow, digest) = {
            let mut t = tally.lock().expect("tally");
            let digest = hex::encode(std::mem::take(&mut t.hasher).finalize());
            (t.bytes, t.overflow, digest)
        };
        let verdict = if overflow {
            Err(UploadError::TooLarge)
        } else if bytes != limit || digest != sha256.as_str() {
            Err(UploadError::Mismatch)
        } else {
            put.map_err(backend)
        };
        if let Err(e) = verdict {
            // Never leave a partial or wrong object behind.
            if let Err(del) = self.objects.delete(&object_key).await {
                tracing::warn!(key = %object_key, "could not delete rejected upload: {del:#}");
            }
            return Err(e);
        }
        let now = self.clock.now();
        let stored = StoredAttachment {
            key,
            recipient,
            group,
            size: bytes,
            sha256,
            created_at: now,
            expires_at: now + self.ttl,
        };
        match self.store.insert_attachment(&stored) {
            Ok(()) => Ok(stored.to_attachment()),
            Err(StoreError::Conflict(_)) => Err(UploadError::Exists),
            Err(e) => Err(backend(e)),
        }
    }

    /// The attachment at `key` and its content, if `caller` may read it.
    pub async fn download(
        &self,
        caller: &AgentIdentity,
        key: &str,
    ) -> Result<(StoredAttachment, ByteStream), DownloadError> {
        let key = AttachmentKey::parse(key).map_err(|_| DownloadError::NotFound)?;
        let stored = self
            .store
            .attachment(&key)
            .map_err(|e| DownloadError::Backend(e.to_string()))?
            .ok_or(DownloadError::NotFound)?;
        let now = self.clock.now();
        if now >= stored.expires_at {
            return Err(DownloadError::NotFound);
        }
        // Membership as it is now, not when the file was sent.
        let is_member = |group: &koine_protocol::GroupName, id: &koine_protocol::AgentId| {
            self.store.groups().is_ok_and(|groups| {
                groups
                    .iter()
                    .any(|(ns, g)| ns == caller.namespace() && &g.name == group && g.has(id))
            })
        };
        if !stored.can_download(caller, now, is_member) {
            return Err(DownloadError::Forbidden);
        }
        let body = self
            .objects
            .get(&key.to_string())
            .await
            .map_err(|e| DownloadError::Backend(format!("{e:#}")))?;
        Ok((stored, body))
    }

    /// Every file that can still be downloaded, the latest first.
    pub fn list(&self) -> Result<Vec<StoredAttachment>, StoreError> {
        self.store.attachments(self.clock.now())
    }

    /// Deletes the file at `key` now, for the administrator `by`; `false`
    /// if there was none. The copies already downloaded stay where they are.
    pub async fn delete(&self, key: &str, by: &str) -> Result<bool, DownloadError> {
        let backend = |e: StoreError| DownloadError::Backend(e.to_string());
        let Ok(key) = AttachmentKey::parse(key) else {
            return Ok(false);
        };
        if self.store.attachment(&key).map_err(backend)?.is_none() {
            return Ok(false);
        }
        // The object first: with its record left, it can be tried again.
        self.objects
            .delete(&key.to_string())
            .await
            .map_err(|e| DownloadError::Backend(format!("{e:#}")))?;
        self.store.delete_attachment(&key).map_err(backend)?;
        let subject = format!(
            "{}:{} {} {}",
            key.namespace(),
            key.owner(),
            key.message_id(),
            key.name()
        );
        super::audit::record(
            self.store.as_ref(),
            &AuditEvent::new(
                self.clock.now(),
                AuditAction::AttachmentDeleted,
                subject,
                by,
            ),
        );
        Ok(true)
    }

    /// Deletes expired attachments (object first, then record). Returns how
    /// many were removed.
    pub async fn sweep_expired(&self) -> Result<usize, StoreError> {
        let mut removed = 0;
        for key in self.store.expired_attachments(self.clock.now())? {
            match self.objects.delete(&key.to_string()).await {
                Ok(()) => {
                    self.store.delete_attachment(&key)?;
                    removed += 1;
                }
                Err(e) => tracing::warn!(%key, "could not delete expired object: {e:#}"),
            }
        }
        Ok(removed)
    }
}
