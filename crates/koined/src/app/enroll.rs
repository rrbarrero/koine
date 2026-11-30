//! Enrollment: redeem a one-time invitation for a machine token, and let
//! an enrolled machine create its own agents.

use std::sync::Arc;

use koine_protocol::{AgentId, AgentIdentity, Namespace, PublicKey};
use serde::Serialize;

use super::audit::record;
use super::mqtt_access::AccessControl;
use super::revoke::Revocation;
use crate::domain::agent::Agent;
use crate::domain::audit::{AuditAction, AuditEvent};
use crate::domain::credentials::{AgentToken, InviteToken};
use crate::domain::machine::Machine;
use crate::ports::{Clock, Random, StoreError};

/// Why enrollment failed.
#[derive(Debug, thiserror::Error)]
pub enum EnrollError {
    /// Bad request data.
    #[error("{0}")]
    Invalid(String),
    /// Storage refused (used/expired invite, existing machine, …).
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Why a machine could not create an agent.
#[derive(Debug, thiserror::Error)]
pub enum ProvisionError {
    /// Unknown, malformed or disabled machine token.
    #[error("unauthorized")]
    Unauthorized,
    /// Bad request data.
    #[error("{0}")]
    Invalid(String),
    /// The id belongs to an agent this machine did not create.
    #[error("agent {0} exists and was not created by this machine")]
    Taken(AgentIdentity),
    /// An administrator disabled the agent.
    #[error("agent {0} is disabled; ask an administrator to reactivate it")]
    Disabled(AgentIdentity),
    /// Storage failed.
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// What a new machine needs. Contains its only copy of the token.
#[derive(Debug, Serialize)]
pub struct EnrolledMachine {
    /// Always `machine`, so clients can tell the answers apart.
    pub kind: &'static str,
    /// Namespace its agents join.
    pub namespace: Namespace,
    /// Machine name: the prefix of the agent ids it creates.
    pub machine: AgentId,
    /// The machine token (API bearer token for creating agents).
    pub token: String,
    /// Broker URL for clients.
    pub broker_url: String,
    /// API URL for clients.
    pub api_url: String,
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

    fn parse_invite(invite_token: &str) -> Result<InviteToken, EnrollError> {
        InviteToken::parse(invite_token)
            .map_err(|_| EnrollError::Invalid("malformed invite_token".into()))
    }

    fn enrolled(&self, identity: &AgentIdentity, token: &AgentToken) -> Enrolled {
        Enrolled {
            agent_id: identity.agent_id().clone(),
            namespace: identity.namespace().clone(),
            username: identity.to_string(),
            client_id: identity.to_string(),
            token: token.reveal(),
            broker_url: self.broker_url.clone(),
            api_url: self.api_url.clone(),
        }
    }

    /// Redeems a machine invitation for a machine token.
    pub async fn enroll_machine(
        &self,
        invite_token: &str,
        name: Option<&str>,
    ) -> Result<EnrolledMachine, EnrollError> {
        let invite = Self::parse_invite(invite_token)?;
        let requested = name
            .map(AgentId::parse)
            .transpose()
            .map_err(|e| EnrollError::Invalid(e.to_string()))?;
        let token = new_agent_token(&*self.random);
        let now = self.clock.now();
        let store = &*self.access.store;
        let (machine, invite_id) =
            store.enroll_machine(&invite.hash(), requested, now, &mut |ns, name| {
                Machine::enroll(ns, name, &token, now)
            })?;
        record(
            store,
            &AuditEvent::new(
                now,
                AuditAction::MachineEnrolled,
                machine.identity().to_string(),
                format!("invite:{invite_id}"),
            ),
        );
        Ok(EnrolledMachine {
            kind: "machine",
            namespace: machine.namespace,
            machine: machine.name,
            token: token.reveal(),
            broker_url: self.broker_url.clone(),
            api_url: self.api_url.clone(),
        })
    }

    /// Creates the agent `agent_id` for the machine holding `machine_token`,
    /// with its own token and the signing key `public_key`. If the machine
    /// already created that agent (its profile was lost), the agent gets a
    /// new token and key and its open sessions are closed.
    pub async fn provision(
        &self,
        machine_token: &str,
        agent_id: &str,
        public_key: &str,
    ) -> Result<Enrolled, ProvisionError> {
        let store = &*self.access.store;
        let (machine, id) = self.machine_and_id(machine_token, agent_id)?;
        let public_key =
            PublicKey::parse(public_key).map_err(|e| ProvisionError::Invalid(e.to_string()))?;
        let identity = AgentIdentity::new(machine.namespace.clone(), id);
        let actor = format!("machine:{}", machine.identity());
        let new_token = new_agent_token(&*self.random);
        let now = self.clock.now();
        let mut agent = Agent::enroll(identity.clone(), &new_token, Some(public_key), now);
        agent.machine = Some(machine.name.clone());
        let action = match store.insert_agent(&agent) {
            Ok(()) => AuditAction::AgentEnrolled,
            Err(StoreError::Conflict(_)) => {
                let existing = store
                    .agent(&identity)?
                    .ok_or_else(|| StoreError::NotFound(format!("agent {identity}")))?;
                if existing.machine.as_ref() != Some(&machine.name) {
                    return Err(ProvisionError::Taken(identity));
                }
                if !existing.enabled {
                    return Err(ProvisionError::Disabled(identity));
                }
                self.access
                    .revoke(
                        &identity,
                        Revocation::Reprovision(new_token.clone(), public_key),
                    )
                    .await?;
                AuditAction::AgentReenrolled
            }
            Err(e) => return Err(e.into()),
        };
        record(
            store,
            &AuditEvent::new(now, action, identity.to_string(), actor),
        );
        Ok(self.enrolled(&identity, &new_token))
    }

    /// Whether the agent `agent_id` of the machine holding `machine_token`
    /// exists (`Some(enabled)`) or not (`None`). Bridges ask this when they
    /// start, so a project whose agent was deleted gets a new one.
    pub fn machine_agent(
        &self,
        machine_token: &str,
        agent_id: &str,
    ) -> Result<Option<bool>, ProvisionError> {
        let (machine, id) = self.machine_and_id(machine_token, agent_id)?;
        let identity = AgentIdentity::new(machine.namespace.clone(), id);
        match self.access.store.agent(&identity)? {
            None => Ok(None),
            Some(agent) if agent.machine.as_ref() != Some(&machine.name) => {
                Err(ProvisionError::Taken(identity))
            }
            Some(agent) => Ok(Some(agent.enabled)),
        }
    }

    /// The enabled machine holding `machine_token`, and `agent_id` if that
    /// machine may create it.
    fn machine_and_id(
        &self,
        machine_token: &str,
        agent_id: &str,
    ) -> Result<(Machine, AgentId), ProvisionError> {
        let token = AgentToken::parse(machine_token).map_err(|_| ProvisionError::Unauthorized)?;
        let machine = self
            .access
            .store
            .machine_by_token_id(token.token_id())?
            .filter(|m| m.accepts(&token))
            .ok_or(ProvisionError::Unauthorized)?;
        let id = AgentId::parse(agent_id).map_err(|e| ProvisionError::Invalid(e.to_string()))?;
        if !machine.may_create(&id) {
            return Err(ProvisionError::Invalid(format!(
                "machine {} can only create agent ids that start with `{}-`",
                machine.name, machine.name
            )));
        }
        Ok((machine, id))
    }
}

/// A fresh random agent token.
pub fn new_agent_token(random: &dyn Random) -> AgentToken {
    let (mut id, mut secret) = ([0u8; 8], [0u8; 32]);
    random.fill(&mut id);
    random.fill(&mut secret);
    AgentToken::from_random(id, secret)
}
