//! The stored attachment and who may download it.

use chrono::{DateTime, Utc};
use koine_protocol::{AgentId, AgentIdentity, Attachment, AttachmentKey, FileName, Sha256};

/// An attachment kept by the control plane, with its owner and recipient.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredAttachment {
    /// Storage key (`koine/<ns>/<owner>/<message_id>/<name>`).
    pub key: AttachmentKey,
    /// Addressee of the direct message, or `None` for a broadcast.
    pub recipient: Option<AgentId>,
    /// Real size, verified while streaming.
    pub size: u64,
    /// Real digest, verified while streaming.
    pub sha256: Sha256,
    /// Upload time.
    pub created_at: DateTime<Utc>,
    /// After this it is gone.
    pub expires_at: DateTime<Utc>,
}

impl StoredAttachment {
    /// Whether `caller` may download it at `now`: same namespace, not
    /// expired, and the caller is the owner, the recipient, or anyone for a
    /// broadcast.
    pub fn can_download(&self, caller: &AgentIdentity, now: DateTime<Utc>) -> bool {
        if caller.namespace() != self.key.namespace() || now >= self.expires_at {
            return false;
        }
        let me = caller.agent_id();
        me == self.key.owner() || self.recipient.as_ref().is_none_or(|r| r == me)
    }

    /// Name of the file.
    pub fn name(&self) -> &FileName {
        self.key.name()
    }

    /// The record carried in envelopes.
    pub fn to_attachment(&self) -> Attachment {
        Attachment {
            key: self.key.clone(),
            name: self.key.name().clone(),
            size: self.size,
            sha256: self.sha256.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::Duration;
    use koine_protocol::{MessageId, Namespace};

    use super::*;

    fn att(recipient: Option<&str>) -> StoredAttachment {
        StoredAttachment {
            key: AttachmentKey::new(
                Namespace::parse("ns").unwrap(),
                AgentId::parse("alice").unwrap(),
                MessageId::parse("m1").unwrap(),
                FileName::parse("f.bin").unwrap(),
            ),
            recipient: recipient.map(|r| AgentId::parse(r).unwrap()),
            size: 1,
            sha256: Sha256::parse("a".repeat(64)).unwrap(),
            created_at: DateTime::UNIX_EPOCH,
            expires_at: DateTime::UNIX_EPOCH + Duration::days(7),
        }
    }

    fn who(s: &str) -> AgentIdentity {
        AgentIdentity::parse(s).unwrap()
    }

    #[test]
    fn direct_attachments_reach_only_owner_and_recipient() {
        let a = att(Some("bob"));
        let now = DateTime::UNIX_EPOCH;
        assert!(a.can_download(&who("ns:alice"), now));
        assert!(a.can_download(&who("ns:bob"), now));
        assert!(!a.can_download(&who("ns:carol"), now));
        assert!(!a.can_download(&who("other:bob"), now));
    }

    #[test]
    fn broadcast_attachments_reach_the_namespace() {
        let a = att(None);
        let now = DateTime::UNIX_EPOCH;
        assert!(a.can_download(&who("ns:carol"), now));
        assert!(!a.can_download(&who("other:carol"), now));
    }

    #[test]
    fn expired_attachments_reach_nobody() {
        let a = att(None);
        assert!(!a.can_download(&who("ns:alice"), a.expires_at));
    }
}
