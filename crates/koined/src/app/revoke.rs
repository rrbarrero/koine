//! Revocation: rotating or disabling an agent's credential takes effect at
//! once on every open MQTT session and every later HTTP request.

use koine_protocol::{AgentIdentity, PublicKey};

use super::mqtt_access::AccessControl;
use crate::domain::credentials::AgentToken;
use crate::ports::StoreError;

/// What to do with the credential.
#[derive(Debug)]
pub enum Revocation {
    /// Replace the token (the agent can reconnect with the new one).
    Rotate(AgentToken),
    /// Replace the token and the signing key (a machine enrolling again an
    /// agent whose profile it lost).
    Reprovision(AgentToken, PublicKey),
    /// Disable the agent.
    Disable,
}

impl AccessControl {
    /// Applies `change` to `identity`: stores the new generation, forgets
    /// every session of the identity and disconnects them.
    ///
    /// The storage write happens under the access lock, so an
    /// authentication either sees the new generation and fails, or
    /// registered its session before and is kicked here.
    pub async fn revoke(
        &self,
        identity: &AgentIdentity,
        change: Revocation,
    ) -> Result<(), StoreError> {
        let to_kick = {
            let mut st = self.state.lock().await;
            let mut agent = self
                .store
                .agent(identity)?
                .ok_or_else(|| StoreError::NotFound(format!("agent {identity}")))?;
            match &change {
                Revocation::Rotate(token) => agent.rotate(token),
                Revocation::Reprovision(token, key) => agent.reprovision(token, *key),
                Revocation::Disable => agent.disable(),
            }
            self.store.save_agent(&agent)?;
            st.generations.insert(identity.clone(), agent.generation);
            let ids = st.sessions.drain(identity);
            st.pending_kicks.extend(ids.iter().cloned());
            ids
        };
        tracing::info!(%identity, sessions = to_kick.len(), "credential revoked");
        self.kick_all(to_kick).await;
        Ok(())
    }

    /// Deletes a disabled agent and forgets its credential generation, so
    /// its machine can create the same id again (starting at generation 1).
    /// Under the access lock, like a revocation.
    pub async fn delete(&self, identity: &AgentIdentity) -> Result<(), StoreError> {
        let to_kick = {
            let mut st = self.state.lock().await;
            self.store.delete_agent(identity)?;
            st.generations.remove(identity);
            let ids = st.sessions.drain(identity);
            st.pending_kicks.extend(ids.iter().cloned());
            ids
        };
        tracing::info!(%identity, "agent deleted");
        self.kick_all(to_kick).await;
        Ok(())
    }
}
