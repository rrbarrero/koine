//! The `Agent` aggregate: an enrolled identity and its credential.

use chrono::{DateTime, Utc};
use koine_protocol::{AgentId, AgentIdentity, PublicKey};

use super::credentials::{AgentToken, digest_eq};

/// An enrolled agent. Every credential change (rotation, disabling) bumps
/// `generation`, which invalidates sessions authenticated before it.
#[derive(Debug, Clone, PartialEq)]
pub struct Agent {
    /// `<namespace>:<agent_id>`.
    pub identity: AgentIdentity,
    /// Public lookup key of the current token.
    pub token_id: String,
    /// SHA-256 of the current token's secret.
    pub token_hash: String,
    /// Credential generation, starting at 1.
    pub generation: u64,
    /// Key that verifies the agent's envelope signatures.
    pub public_key: Option<PublicKey>,
    /// Disabled agents cannot authenticate.
    pub enabled: bool,
    /// Enrollment time.
    pub created_at: DateTime<Utc>,
    /// Name of the machine that created it, if a machine did.
    pub machine: Option<AgentId>,
}

impl Agent {
    /// A freshly enrolled agent holding `token`.
    pub fn enroll(
        identity: AgentIdentity,
        token: &AgentToken,
        public_key: Option<PublicKey>,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            identity,
            token_id: token.token_id().to_owned(),
            token_hash: token.secret_hash(),
            generation: 1,
            public_key,
            enabled: true,
            created_at: now,
            machine: None,
        }
    }

    /// Replaces both the credential and the signing key, for a machine
    /// enrolling again an agent whose local profile was lost.
    pub fn reprovision(&mut self, token: &AgentToken, public_key: PublicKey) {
        self.rotate(token);
        self.public_key = Some(public_key);
    }

    /// Whether `token` is this agent's current, enabled credential.
    pub fn accepts(&self, token: &AgentToken) -> bool {
        self.enabled
            && self.token_id == token.token_id()
            && digest_eq(&self.token_hash, &token.secret_hash())
    }

    /// Replaces the credential with `token` and re-enables the agent.
    pub fn rotate(&mut self, token: &AgentToken) {
        self.token_id = token.token_id().to_owned();
        self.token_hash = token.secret_hash();
        self.enabled = true;
        self.generation += 1;
    }

    /// Disables the agent.
    pub fn disable(&mut self) {
        self.enabled = false;
        self.generation += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent() -> (Agent, AgentToken) {
        let token = AgentToken::from_random([1; 8], [2; 32]);
        let id = AgentIdentity::parse("ns:a").unwrap();
        (Agent::enroll(id, &token, None, DateTime::UNIX_EPOCH), token)
    }

    #[test]
    fn accepts_only_its_current_token() {
        let (mut a, old) = agent();
        assert!(a.accepts(&old));
        assert!(
            !a.accepts(&AgentToken::from_random([1; 8], [3; 32])),
            "same id, other secret"
        );
        let new = AgentToken::from_random([4; 8], [5; 32]);
        a.rotate(&new);
        assert_eq!(a.generation, 2);
        assert!(!a.accepts(&old) && a.accepts(&new));
    }

    #[test]
    fn reprovisioning_replaces_token_and_key() {
        let (mut a, old) = agent();
        let key = koine_protocol::SigningKey::from_bytes(&[9; 32]).public_key();
        let new = AgentToken::from_random([4; 8], [5; 32]);
        a.reprovision(&new, key);
        assert!(!a.accepts(&old) && a.accepts(&new));
        assert_eq!((a.public_key, a.generation), (Some(key), 2));
    }

    #[test]
    fn disabling_rejects_and_bumps_the_generation() {
        let (mut a, token) = agent();
        a.disable();
        assert!(!a.accepts(&token));
        assert_eq!(a.generation, 2);
    }
}
