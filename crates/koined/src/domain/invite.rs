//! The `Invite` aggregate: a one-time, expiring right to enroll a machine.

use chrono::{DateTime, Duration, Utc};
use koine_protocol::{AgentId, Namespace};

use super::credentials::InviteToken;
use super::machine::MAX_NAME_LEN;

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
    /// The invitation fixes a machine name and the request asked for another.
    #[error("this invitation is for machine `{0}`")]
    NameMismatch(AgentId),
    /// Neither the invitation nor the request names the machine.
    #[error("a machine name is required for this invitation")]
    MissingName,
    /// The requested lifetime is zero or longer than 24 h.
    #[error("invitation TTL must be between 1 second and 24 hours")]
    BadTtl,
    /// The machine name leaves no room for the agent ids under it.
    #[error("machine names have at most {MAX_NAME_LEN} characters")]
    NameTooLong,
}

/// A one-time invitation for a machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invite {
    /// Opaque id, for listing and deletion.
    pub id: String,
    /// SHA-256 of the token.
    pub token_hash: String,
    /// Namespace the machine's agents join.
    pub namespace: Namespace,
    /// Machine name fixed by the administrator, if any.
    pub name: Option<AgentId>,
    /// After this, the invitation is void.
    pub expires_at: DateTime<Utc>,
    /// When it was redeemed.
    pub used_at: Option<DateTime<Utc>>,
    /// Creation time.
    pub created_at: DateTime<Utc>,
}

impl Invite {
    /// New invitation for `token`, valid for `ttl`.
    pub fn new(
        id: String,
        token: &InviteToken,
        namespace: Namespace,
        name: Option<AgentId>,
        ttl: Duration,
        now: DateTime<Utc>,
    ) -> Result<Self, InviteError> {
        if ttl <= Duration::zero() || ttl > MAX_TTL {
            return Err(InviteError::BadTtl);
        }
        if name
            .as_ref()
            .is_some_and(|n| n.as_str().len() > MAX_NAME_LEN)
        {
            return Err(InviteError::NameTooLong);
        }
        Ok(Self {
            id,
            token_hash: token.hash(),
            namespace,
            name,
            expires_at: now + ttl,
            used_at: None,
            created_at: now,
        })
    }

    /// Marks the invitation used and returns the machine name to enroll.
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
        let name = match (&self.name, requested) {
            (Some(fixed), Some(asked)) if *fixed != asked => {
                return Err(InviteError::NameMismatch(fixed.clone()));
            }
            (Some(fixed), _) => fixed.clone(),
            (None, Some(asked)) => asked,
            (None, None) => return Err(InviteError::MissingName),
        };
        if name.as_str().len() > MAX_NAME_LEN {
            return Err(InviteError::NameTooLong);
        }
        self.used_at = Some(now);
        Ok(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invite(name: Option<&str>) -> Invite {
        Invite::new(
            "i1".into(),
            &InviteToken::from_random([1; 32]),
            Namespace::default(),
            name.map(|a| AgentId::parse(a).unwrap()),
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
    fn fixed_name_wins_and_conflicts_are_refused() {
        let now = DateTime::UNIX_EPOCH;
        assert_eq!(invite(Some("fixed")).redeem(None, now), Ok(id("fixed")));
        assert_eq!(
            invite(Some("fixed")).redeem(Some(id("other")), now),
            Err(InviteError::NameMismatch(id("fixed")))
        );
        assert_eq!(
            invite(None).redeem(None, now),
            Err(InviteError::MissingName)
        );
    }

    #[test]
    fn machine_names_are_short() {
        let now = DateTime::UNIX_EPOCH;
        let mut i = invite(None);
        assert_eq!(
            i.redeem(Some(id(&"m".repeat(33))), now),
            Err(InviteError::NameTooLong)
        );
        assert!(i.used_at.is_none(), "refusals leave it unused");
        assert_eq!(i.redeem(Some(id("ser5")), now), Ok(id("ser5")));
        let fixed = Invite::new(
            "x".into(),
            &InviteToken::from_random([1; 32]),
            Namespace::default(),
            Some(id(&"m".repeat(33))),
            Duration::minutes(1),
            DateTime::UNIX_EPOCH,
        );
        assert_eq!(fixed, Err(InviteError::NameTooLong));
    }

    #[test]
    fn ttl_is_bounded() {
        let new = |ttl| {
            Invite::new(
                "x".into(),
                &InviteToken::from_random([1; 32]),
                Namespace::default(),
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
