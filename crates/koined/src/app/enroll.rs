//! Enrollment: redeem a one-time invitation for an agent token.

use std::sync::Arc;

use koine_protocol::{AgentId, AgentIdentity, PublicKey};
use serde::Serialize;

use super::audit::record;
use super::mqtt_access::AccessControl;
use crate::domain::agent::Agent;
use crate::domain::audit::{AuditAction, AuditEvent};
use crate::domain::credentials::{AgentToken, InviteToken};
use crate::ports::{Clock, Random, StoreError};

/// Why enrollment failed.
#[derive(Debug, thiserror::Error)]
pub enum EnrollError {
    /// Bad request data.
    #[error("{0}")]
    Invalid(String),
    /// Storage refused (used/expired invite, existing agent, …).
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// What a new agent needs to connect. Contains its only copy of the token.
#[derive(Debug, Serialize)]
pub struct Enrolled {
    /// Agent id inside the namespace.
    pub agent_id: AgentId,
    /// Namespace joined.
    pub namespace: koine_protocol::Namespace,
    /// MQTT username.
    pub username: String,
    /// MQTT client id.
    pub client_id: String,
    /// The agent token (MQTT password and API bearer token).
    pub token: String,
    /// Broker URL for clients.
    pub broker_url: String,
    /// API URL for clients.
    pub api_url: String,
}

/// Enrollment use case.
pub struct Enrollment {
    access: Arc<AccessControl>,
    clock: Arc<dyn Clock>,
    random: Arc<dyn Random>,
    broker_url: String,
    api_url: String,
}

impl Enrollment {
    /// Enrollment issuing tokens for `broker_url` and `api_url`.
    pub fn new(
        access: Arc<AccessControl>,
        clock: Arc<dyn Clock>,
        random: Arc<dyn Random>,
        broker_url: String,
        api_url: String,
    ) -> Self {
        Self {
            access,
            clock,
            random,
            broker_url,
            api_url,
        }
    }

    /// Redeems `invite_token` for a new or recovering agent.
    pub async fn enroll(
        &self,
        invite_token: &str,
        agent_id: Option<&str>,
        public_key: Option<&str>,
    ) -> Result<Enrolled, EnrollError> {
        let invite = InviteToken::parse(invite_token)
            .map_err(|_| EnrollError::Invalid("malformed invite_token".into()))?;
        let requested = agent_id
            .map(AgentId::parse)
            .transpose()
            .map_err(|e| EnrollError::Invalid(e.to_string()))?;
        let public_key = public_key
            .map(PublicKey::parse)
            .transpose()
            .map_err(|e| EnrollError::Invalid(e.to_string()))?;
        let token = new_agent_token(&*self.random);
        let now = self.clock.now();
        let store = &*self.access.store;
        let (agent, invite_id) = {
            // Credential changes must reach the ACL registry before the next CONNECT.
            let mut state = self.access.state.lock().await;
            let (agent, invite_id) =
                store.enroll(&invite.hash(), requested, now, &mut |id: AgentIdentity| {
                    Agent::enroll(id, &token, public_key, now)
                })?;
            if agent.generation > 1 {
                state
                    .generations
                    .insert(agent.identity.clone(), agent.generation);
            }
            (agent, invite_id)
        };
        let action = if agent.generation == 1 {
            AuditAction::AgentEnrolled
        } else {
            AuditAction::AgentReenrolled
        };
        let identity = agent.identity;
        record(
            store,
            &AuditEvent::new(
                now,
                action,
                identity.to_string(),
                format!("invite:{invite_id}"),
            ),
        );
        Ok(Enrolled {
            agent_id: identity.agent_id().clone(),
            namespace: identity.namespace().clone(),
            username: identity.to_string(),
            client_id: identity.to_string(),
            token: token.reveal(),
            broker_url: self.broker_url.clone(),
            api_url: self.api_url.clone(),
        })
    }
}

/// A fresh random agent token.
pub fn new_agent_token(random: &dyn Random) -> AgentToken {
    let (mut id, mut secret) = ([0u8; 8], [0u8; 32]);
    random.fill(&mut id);
    random.fill(&mut secret);
    AgentToken::from_random(id, secret)
}
