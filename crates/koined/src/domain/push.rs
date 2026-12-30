//! Notifications for the administrators' devices. They say that something
//! happened and its id, never what: they go through a third party. The
//! device asks koined for the rest.

use chrono::{DateTime, Duration, Utc};

/// Version of the payload, its `v`.
pub const VERSION: &str = "1";
/// How long a message's notification waits for a device that is off.
const MESSAGE_TTL: Duration = Duration::hours(24);
/// How long a resolved approval's does: past any request's life.
const RESOLVED_TTL: Duration = Duration::minutes(10);

/// What happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushKind {
    /// A tool approval waits for a decision.
    Approval,
    /// It no longer does: decided, withdrawn or expired.
    ApprovalResolved,
    /// An agent wrote to the operator.
    Message,
    /// An agent proposes a change that waits for the operator.
    Proposal,
    /// Nobody answered an approval in time.
    Unanswered,
    /// An agent may be stuck.
    Waiting,
    /// It no longer is.
    WaitingResolved,
}

impl PushKind {
    /// Name in the payload, its `type`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approval => "approval",
            Self::ApprovalResolved => "approval_resolved",
            Self::Message => "message",
            Self::Proposal => "proposal",
            Self::Unanswered => "unanswered",
            Self::Waiting => "waiting",
            Self::WaitingResolved => "waiting_resolved",
        }
    }

    /// Whether it should wake a sleeping device: only what shows a
    /// notification does.
    pub fn urgent(self) -> bool {
        !matches!(self, Self::ApprovalResolved | Self::WaitingResolved)
    }
}

/// One notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushNotice {
    /// What happened.
    pub kind: PushKind,
    /// The approval's or the message's id.
    pub id: String,
    /// From when it is of no use.
    pub expires_at: DateTime<Utc>,
}

impl PushNotice {
    /// A request that waits until `expires_at`.
    pub fn approval(id: impl Into<String>, expires_at: DateTime<Utc>) -> Self {
        Self {
            kind: PushKind::Approval,
            id: id.into(),
            expires_at,
        }
    }

    /// A request that stopped waiting.
    pub fn resolved(id: impl Into<String>, now: DateTime<Utc>) -> Self {
        Self {
            kind: PushKind::ApprovalResolved,
            id: id.into(),
            expires_at: now + RESOLVED_TTL,
        }
    }

    /// A message received.
    pub fn message(id: impl Into<String>, now: DateTime<Utc>) -> Self {
        Self {
            kind: PushKind::Message,
            id: id.into(),
            expires_at: now + MESSAGE_TTL,
        }
    }

    /// A proposal to decide on; it waits days, its notification not so long.
    pub fn proposal(id: impl Into<String>, now: DateTime<Utc>) -> Self {
        Self {
            kind: PushKind::Proposal,
            id: id.into(),
            expires_at: now + MESSAGE_TTL,
        }
    }

    /// A request nobody answered in time; the agent can be asked to try
    /// again.
    pub fn unanswered(id: impl Into<String>, now: DateTime<Utc>) -> Self {
        Self {
            kind: PushKind::Unanswered,
            id: id.into(),
            expires_at: now + MESSAGE_TTL,
        }
    }

    /// An agent that may be stuck until somebody looks.
    pub fn waiting(id: impl Into<String>, now: DateTime<Utc>) -> Self {
        Self {
            kind: PushKind::Waiting,
            id: id.into(),
            expires_at: now + MESSAGE_TTL,
        }
    }

    /// An agent that no longer is. It outlives the notice it takes back.
    pub fn waiting_resolved(id: impl Into<String>, now: DateTime<Utc>) -> Self {
        Self {
            kind: PushKind::WaitingResolved,
            id: id.into(),
            expires_at: now + MESSAGE_TTL,
        }
    }

    /// Whole seconds it is still useful at `now`; `None` once it is not.
    pub fn ttl_secs(&self, now: DateTime<Utc>) -> Option<u64> {
        u64::try_from((self.expires_at - now).num_seconds())
            .ok()
            .filter(|s| *s > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notice_is_useful_until_it_expires() {
        let now = DateTime::UNIX_EPOCH;
        let n = PushNotice::approval("a", now + Duration::seconds(30));
        assert_eq!(n.ttl_secs(now), Some(30));
        assert_eq!(n.ttl_secs(now + Duration::seconds(30)), None);
        assert_eq!(n.ttl_secs(now + Duration::seconds(99)), None);
        assert!(n.kind.urgent() && !PushNotice::resolved("a", now).kind.urgent());
    }
}
