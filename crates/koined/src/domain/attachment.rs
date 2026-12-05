//! The stored attachment and who may download it.

use chrono::{DateTime, Utc};
use koine_protocol::{
    AgentId, AgentIdentity, Attachment, AttachmentKey, FileName, GroupName, Sha256,
};

/// An attachment kept by the control plane, with its owner and recipient.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredAttachment {
    /// Storage key (`koine/<ns>/<owner>/<message_id>/<name>`).
    pub key: AttachmentKey,
    /// Addressee of the direct message, or `None` for a broadcast.
    pub recipient: Option<AgentId>,
    /// Working group of a message to a group (no single recipient): only
    /// its members may download it.
    pub group: Option<GroupName>,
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
    /// expired, and the caller is the owner, the recipient, a member of its
    /// group now (`is_member`) or the operator for a group's file, or anyone
    /// for a broadcast.
    pub fn can_download(
        &self,
        caller: &AgentIdentity,
        now: DateTime<Utc>,
        is_member: impl FnOnce(&GroupName, &AgentId) -> bool,
    ) -> bool {
        if caller.namespace() != self.key.namespace() || now >= self.expires_at {
            return false;
        }
        let me = caller.agent_id();
        if me == self.key.owner() {
            return true;
        }
        match (&self.recipient, &self.group) {
            (Some(to), _) => to == me,
            (None, Some(group)) => me.is_operator() || is_member(group, me),
            (None, None) => true,
        }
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
            group: None,
            size: 1,
            sha256: Sha256::parse("a".repeat(64)).unwrap(),
            created_at: DateTime::UNIX_EPOCH,
            expires_at: DateTime::UNIX_EPOCH + Duration::days(7),
        }
    }

    impl StoredAttachment {
        fn can_download_any(&self, caller: &AgentIdentity, now: DateTime<Utc>) -> bool {
            self.can_download(caller, now, |_, _| false)
        }
    }

    fn who(s: &str) -> AgentIdentity {
        AgentIdentity::parse(s).unwrap()
    }

    #[test]
    fn direct_attachments_reach_only_owner_and_recipient() {
        let a = att(Some("bob"));
        let now = DateTime::UNIX_EPOCH;
        assert!(a.can_download_any(&who("ns:alice"), now));
        assert!(a.can_download_any(&who("ns:bob"), now));
        assert!(!a.can_download_any(&who("ns:carol"), now));
        assert!(!a.can_download_any(&who("other:bob"), now));
    }

    #[test]
    fn broadcast_attachments_reach_the_namespace() {
        let a = att(None);
        let now = DateTime::UNIX_EPOCH;
        assert!(a.can_download_any(&who("ns:carol"), now));
        assert!(!a.can_download_any(&who("other:carol"), now));
    }

    #[test]
    fn a_groups_attachments_reach_its_members_and_the_operator() {
        let mut a = att(None);
        a.group = Some(GroupName::parse("payments").unwrap());
        let now = DateTime::UNIX_EPOCH;
        let members =
            |g: &GroupName, id: &AgentId| g.as_str() == "payments" && id.as_str() == "bob";
        assert!(a.can_download(&who("ns:bob"), now, members));
        assert!(!a.can_download(&who("ns:carol"), now, members));
        assert!(a.can_download(&who("ns:alice"), now, members), "the owner");
        assert!(a.can_download(&who("ns:operator"), now, members));
        assert!(!a.can_download(&who("other:bob"), now, members));
    }

    #[test]
    fn expired_attachments_reach_nobody() {
        let a = att(None);
        assert!(!a.can_download_any(&who("ns:alice"), a.expires_at));
    }
}
