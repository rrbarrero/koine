//! The `Machine` aggregate: a computer enrolled once by an administrator.
//! Its token lets the bridges started on it enroll their own agents, one
//! per project, without a new invitation. It never reaches the broker: each
//! agent it creates still has its own token, signing key and inbox.

use chrono::{DateTime, Utc};
use koine_protocol::{AgentId, AgentIdentity, Namespace};

use super::credentials::{AgentToken, digest_eq};

/// Longest machine name. The agent ids a machine creates start with
/// `<name>-`, and the rest of the id must still fit in 64 characters.
pub const MAX_NAME_LEN: usize = 32;

/// An enrolled machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    /// Namespace its agents join.
    pub namespace: Namespace,
    /// Name; every agent id it creates starts with `<name>-`.
    pub name: AgentId,
    /// Public lookup key of the current token.
    pub token_id: String,
    /// SHA-256 of the current token's secret.
    pub token_hash: String,
    /// Disabled machines cannot enroll agents.
    pub enabled: bool,
    /// Enrollment time.
    pub created_at: DateTime<Utc>,
}

impl Machine {
    /// A freshly enrolled machine holding `token`.
    pub fn enroll(
        namespace: Namespace,
        name: AgentId,
        token: &AgentToken,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            namespace,
            name,
            token_id: token.token_id().to_owned(),
            token_hash: token.secret_hash(),
            enabled: true,
            created_at: now,
        }
    }

    /// `<namespace>:<name>`, how the panel and the audit trail name it.
    pub fn identity(&self) -> AgentIdentity {
        AgentIdentity::new(self.namespace.clone(), self.name.clone())
    }

    /// Whether `token` is this machine's current, enabled credential.
    pub fn accepts(&self, token: &AgentToken) -> bool {
        self.enabled
            && self.token_id == token.token_id()
            && digest_eq(&self.token_hash, &token.secret_hash())
    }

    /// Whether this machine may create the agent `id`: ids that start with
    /// `<name>-` and have something after it.
    pub fn may_create(&self, id: &AgentId) -> bool {
        id.as_str()
            .strip_prefix(self.name.as_str())
            .and_then(|rest| rest.strip_prefix('-'))
            .is_some_and(|rest| !rest.is_empty())
    }

    /// Disables the machine.
    pub fn disable(&mut self) {
        self.enabled = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine() -> (Machine, AgentToken) {
        let token = AgentToken::from_random([1; 8], [2; 32]);
        let m = Machine::enroll(
            Namespace::parse("ns").unwrap(),
            AgentId::parse("ser5").unwrap(),
            &token,
            DateTime::UNIX_EPOCH,
        );
        (m, token)
    }

    #[test]
    fn creates_only_ids_under_its_name() {
        let (m, _) = machine();
        let id = |s: &str| AgentId::parse(s).unwrap();
        assert!(m.may_create(&id("ser5-claude-koine")));
        assert!(m.may_create(&id("ser5-x")));
        for other in [
            "ser5",
            "ser5-",
            "ser50-claude-x",
            "ser-claude",
            "laptop-ser5-x",
        ] {
            assert!(!m.may_create(&id(other)), "{other}");
        }
    }

    #[test]
    fn accepts_only_its_current_token_while_enabled() {
        let (mut m, token) = machine();
        assert!(m.accepts(&token));
        assert!(!m.accepts(&AgentToken::from_random([1; 8], [3; 32])));
        m.disable();
        assert!(!m.accepts(&token));
        assert_eq!(m.identity().to_string(), "ns:ser5");
    }
}
