//! The `Invite` aggregate: a one-time, expiring right to enroll.

use chrono::{DateTime, Duration, Utc};
use koine_protocol::{AgentId, Namespace};

use super::credentials::InviteToken;

/// Longest invitation lifetime.
pub const MAX_TTL: Duration = Duration::hours(24);

/// Why an invitation cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InviteError {
    /// It was already redeemed.
    #[error("invitation already used")]
    AlreadyUsed,
    /// It expired.
    #[error("invitation expired")]
    Expired,
    /// No such invitation.
    #[error("unknown invitation")]
    Unknown,
    /// The invitation fixes an agent id and the request asked for another.
    #[error("this invitation is for agent `{0}`")]
    IdMismatch(AgentId),
    /// Neither the invitation nor the request names the agent.
    #[error("agent_id is required for this invitation")]
    MissingAgentId,
    /// The requested lifetime is zero or longer than 24 h.
    #[error("invitation TTL must be between 1 second and 24 hours")]
    BadTtl,
    /// The disabled agent changed after the recovery invitation was issued.
    #[error("recovery invitation is stale; ask for a new one for the disabled agent")]
    StaleRecovery,
    /// Re-enrollment must install a new signing key.
    #[error("a new public_key is required for re-enrollment")]
    RecoveryKeyRequired,
}

/// A one-time invitation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invite {
    /// Opaque id, for listing and deletion.
    pub id: String,
    /// SHA-256 of the token.
    pub token_hash: String,
    /// Namespace the new agent joins.
    pub namespace: Namespace,
    /// Agent id fixed by the administrator, if any.
    pub agent_id: Option<AgentId>,
    /// Client the administrator expects (informative).
    pub target_hint: Option<String>,
    /// After this, the invitation is void.
    pub expires_at: DateTime<Utc>,
    /// When it was redeemed.
    pub used_at: Option<DateTime<Utc>>,
    /// Creation time.
    pub created_at: DateTime<Utc>,
    /// Credential generation of the disabled agent authorized for recovery.
    pub recovery_generation: Option<u64>,
}

impl Invite {
    /// New invitation for `token`, valid for `ttl`.
    pub fn new(
        id: String,
        token: &InviteToken,
        namespace: Namespace,
        agent_id: Option<AgentId>,
        target_hint: Option<String>,
        ttl: Duration,
        now: DateTime<Utc>,
    ) -> Result<Self, InviteError> {
        if ttl <= Duration::zero() || ttl > MAX_TTL {
            return Err(InviteError::BadTtl);
        }
        Ok(Self {
            id,
            token_hash: token.hash(),
            namespace,
            agent_id,
            target_hint,
            expires_at: now + ttl,
            used_at: None,
            created_at: now,
            recovery_generation: None,
        })
    }

    /// Marks the invitation used and returns the agent id to enroll.
    pub fn redeem(
        &mut self,
        requested: Option<AgentId>,
        now: DateTime<Utc>,
    ) -> Result<AgentId, InviteError> {
        if self.used_at.is_some() {
            return Err(InviteError::AlreadyUsed);
        }
        if now >= self.expires_at {
            return Err(InviteError::Expired);
        }
        let id = match (&self.agent_id, requested) {
            (Some(fixed), Some(asked)) if *fixed != asked => {
                return Err(InviteError::IdMismatch(fixed.clone()));
            }
            (Some(fixed), _) => fixed.clone(),
            (None, Some(asked)) => asked,
            (None, None) => return Err(InviteError::MissingAgentId),
        };
        self.used_at = Some(now);
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invite(agent: Option<&str>) -> Invite {
        Invite::new(
            "i1".into(),
            &InviteToken::from_random([1; 32]),
            Namespace::default(),
            agent.map(|a| AgentId::parse(a).unwrap()),
            None,
            Duration::minutes(15),
            DateTime::UNIX_EPOCH,
        )
        .unwrap()
    }

    fn id(s: &str) -> AgentId {
        AgentId::parse(s).unwrap()
    }

    #[test]
    fn redeems_once() {
        let now = DateTime::UNIX_EPOCH + Duration::minutes(1);
        let mut i = invite(None);
        assert_eq!(i.redeem(Some(id("a")), now), Ok(id("a")));
        assert_eq!(i.redeem(Some(id("a")), now), Err(InviteError::AlreadyUsed));
    }

    #[test]
    fn expires() {
        let mut i = invite(None);
        let later = DateTime::UNIX_EPOCH + Duration::minutes(15);
        assert_eq!(i.redeem(Some(id("a")), later), Err(InviteError::Expired));
        assert!(i.used_at.is_none());
    }

    #[test]
    fn fixed_agent_id_wins_and_conflicts_are_refused() {
        let now = DateTime::UNIX_EPOCH;
        assert_eq!(invite(Some("fixed")).redeem(None, now), Ok(id("fixed")));
        assert_eq!(
            invite(Some("fixed")).redeem(Some(id("other")), now),
            Err(InviteError::IdMismatch(id("fixed")))
        );
        assert_eq!(
            invite(None).redeem(None, now),
            Err(InviteError::MissingAgentId)
        );
    }

    #[test]
    fn ttl_is_bounded() {
        let new = |ttl| {
            Invite::new(
                "x".into(),
                &InviteToken::from_random([1; 32]),
                Namespace::default(),
                None,
                None,
                ttl,
                DateTime::UNIX_EPOCH,
            )
        };
        assert_eq!(new(Duration::zero()), Err(InviteError::BadTtl));
        assert_eq!(new(Duration::hours(25)), Err(InviteError::BadTtl));
        assert!(new(Duration::hours(24)).is_ok());
    }
}
