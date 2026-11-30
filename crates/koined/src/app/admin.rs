//! Administration: login sessions and the operations the panel and the
//! Admin API offer (namespaces, invitations, token rotation, disabling
//! agents and machines, deleting disabled agents, forgetting cards, audit
//! trail). Every change is recorded with the
//! administrator who made it.

use std::collections::HashMap;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use koine_protocol::{AgentId, AgentIdentity, Namespace};
use tokio::sync::Mutex;

use super::audit::record;
use super::enroll::new_agent_token;
use super::mqtt_access::AccessControl;
use super::passwords::{Busy, PasswordPool};
use super::revoke::Revocation;
use crate::domain::agent::Agent;
use crate::domain::audit::{AuditAction, AuditEvent};
use crate::domain::credentials::{InviteToken, digest_eq};
use crate::domain::invite::{Invite, InviteError};
use crate::domain::machine::Machine;
use crate::domain::rate::{Limiter, Rate};
use crate::ports::{CardBus, Clock, NamespaceInfo, Random, Store, StoreError};

/// Default lifetime of an admin session (12 h).
pub const DEFAULT_SESSION_TTL: Duration = Duration::hours(12);
/// Default invitation lifetime (15 min).
pub const DEFAULT_INVITE_TTL: Duration = Duration::minutes(15);
/// Default limit of failed logins per username.
pub const DEFAULT_LOGIN_FAILURES: Rate = Rate {
    per_minute: 5.0,
    burst: 5.0,
};

/// Why an admin operation failed.
#[derive(Debug, thiserror::Error)]
pub enum AdminError {
    /// Wrong username or password, or no valid session.
    #[error("unauthorized")]
    Unauthorized,
    /// Missing or wrong CSRF token on a mutation.
    #[error("missing or invalid CSRF token")]
    Csrf,
    /// Too many attempts; retry after this many seconds.
    #[error("too many attempts")]
    RateLimited(u64),
    /// The password hashing pool is saturated.
    #[error(transparent)]
    Busy(#[from] Busy),
    /// Bad request data.
    #[error("{0}")]
    Invalid(String),
    /// The agent answered a liveness probe: its card is in use.
    #[error("the agent is online; disable it before forgetting its card")]
    Online,
    /// The broker could not be reached.
    #[error("broker unavailable: {0}")]
    Broker(String),
    /// Storage refused.
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<InviteError> for AdminError {
    fn from(e: InviteError) -> Self {
        Self::Invalid(e.to_string())
    }
}

/// A logged-in administrator.
#[derive(Debug, Clone)]
pub struct AdminSession {
    /// Who.
    pub username: String,
    /// Token the client must echo in `X-Koine-Csrf` on mutations.
    pub csrf: String,
    /// End of the session.
    pub expires_at: DateTime<Utc>,
}

/// A created invitation, with the only copy of its token.
#[derive(Debug)]
pub struct CreatedInvite {
    /// The stored invitation.
    pub invite: Invite,
    /// `kinv_…`, shown once.
    pub token: String,
}

/// Administration use cases.
pub struct Admin {
    store: Arc<dyn Store>,
    clock: Arc<dyn Clock>,
    random: Arc<dyn Random>,
    access: Arc<AccessControl>,
    cards: Arc<dyn CardBus>,
    pool: Arc<PasswordPool>,
    sessions: Mutex<HashMap<String, AdminSession>>,
    failures: std::sync::Mutex<Limiter>,
    session_ttl: Duration,
    /// Hash of a random password nobody knows: verifying an unknown username
    /// against it costs the same as a real check.
    dummy_phc: String,
}

impl Admin {
    /// Administration over the given ports.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        store: Arc<dyn Store>,
        clock: Arc<dyn Clock>,
        random: Arc<dyn Random>,
        access: Arc<AccessControl>,
        cards: Arc<dyn CardBus>,
        pool: Arc<PasswordPool>,
        session_ttl: Duration,
        login_failures: Rate,
    ) -> Self {
        let mut secret = [0u8; 32];
        random.fill(&mut secret);
        let dummy_phc = pool.hash_blocking(&hex::encode(secret));
        Self {
            dummy_phc,
            store,
            clock,
            random,
            access,
            cards,
            pool,
            sessions: Mutex::default(),
            failures: std::sync::Mutex::new(Limiter::new(login_failures)),
            session_ttl,
        }
    }

    fn random_token(&self) -> String {
        let mut bytes = [0u8; 32];
        self.random.fill(&mut bytes);
        URL_SAFE_NO_PAD.encode(bytes)
    }

    /// Ensures an administrator exists. With no `password`, a random one is
    /// generated and returned so the caller can show it once.
    pub fn bootstrap(
        &self,
        username: &str,
        password: Option<&str>,
    ) -> Result<Option<String>, AdminError> {
        if self.store.admin_count()? > 0 {
            return Ok(None);
        }
        let generated = password.is_none().then(|| self.random_token());
        let password = password.or(generated.as_deref()).expect("one of them");
        let hash = self.pool.hash_blocking(password);
        self.store.create_admin(username, &hash, self.clock.now())?;
        Ok(generated)
    }

    /// Checks credentials and opens a session. Returns `(session_id, csrf)`.
    pub async fn login(
        &self,
        username: &str,
        password: &str,
    ) -> Result<(String, AdminSession), AdminError> {
        let now = self.clock.now();
        self.failures
            .lock()
            .expect("limiter")
            .check(username, now)
            .map_err(AdminError::RateLimited)?;
        // Unknown users cost the same Argon2 work as known ones.
        let phc = self.store.admin_password_hash(username)?;
        let known = phc.is_some();
        let phc = phc.unwrap_or_else(|| self.dummy_phc.clone());
        let ok = self.pool.verify(phc, password.to_owned()).await? && known;
        if !ok {
            self.failures.lock().expect("limiter").record(username, now);
            return Err(AdminError::Unauthorized);
        }
        let session = AdminSession {
            username: username.to_owned(),
            csrf: self.random_token(),
            expires_at: now + self.session_ttl,
        };
        let id = self.random_token();
        self.sessions
            .lock()
            .await
            .insert(id.clone(), session.clone());
        Ok((id, session))
    }

    /// The session for `session_id`. Mutations must pass the CSRF token.
    pub async fn authorize(
        &self,
        session_id: Option<&str>,
        csrf: Option<&str>,
        mutation: bool,
    ) -> Result<AdminSession, AdminError> {
        let now = self.clock.now();
        let mut sessions = self.sessions.lock().await;
        sessions.retain(|_, s| s.expires_at > now);
        let session = session_id
            .and_then(|id| sessions.get(id))
            .cloned()
            .ok_or(AdminError::Unauthorized)?;
        if mutation && !csrf.is_some_and(|c| digest_eq(c, &session.csrf)) {
            return Err(AdminError::Csrf);
        }
        Ok(session)
    }

    /// Ends a session.
    pub async fn logout(&self, session_id: &str) {
        self.sessions.lock().await.remove(session_id);
    }

    fn audit(&self, by: &AdminSession, action: AuditAction, subject: impl Into<String>) {
        let event = AuditEvent::new(self.clock.now(), action, subject, by.username.clone());
        record(&*self.store, &event);
    }

    /// Every namespace.
    pub fn list_namespaces(&self) -> Result<Vec<NamespaceInfo>, AdminError> {
        Ok(self.store.list_namespaces()?)
    }

    /// Creates a namespace.
    pub fn create_namespace(
        &self,
        by: &AdminSession,
        name: &str,
        description: &str,
    ) -> Result<Namespace, AdminError> {
        let ns = parse_ns(name)?;
        self.store
            .create_namespace(&ns, description, self.clock.now())?;
        self.audit(by, AuditAction::NamespaceCreated, ns.as_str());
        Ok(ns)
    }

    /// Deletes a namespace that holds no enabled agent.
    pub fn delete_namespace(&self, by: &AdminSession, name: &str) -> Result<(), AdminError> {
        let ns = parse_ns(name)?;
        self.store.delete_namespace(&ns)?;
        self.audit(by, AuditAction::NamespaceDeleted, ns.as_str());
        Ok(())
    }

    /// Creates a one-time machine invitation into `namespace`, with the
    /// machine name fixed if `name` is given.
    pub fn create_invite(
        &self,
        by: &AdminSession,
        namespace: &str,
        name: Option<&str>,
        ttl: Duration,
    ) -> Result<CreatedInvite, AdminError> {
        let ns = parse_ns(namespace)?;
        if !self.store.namespace_exists(&ns)? {
            return Err(AdminError::Store(StoreError::NotFound(format!(
                "namespace {ns}"
            ))));
        }
        let name = name
            .map(AgentId::parse)
            .transpose()
            .map_err(|e| AdminError::Invalid(e.to_string()))?;
        let mut bytes = [0u8; 32];
        self.random.fill(&mut bytes);
        let token = InviteToken::from_random(bytes);
        let mut id = [0u8; 8];
        self.random.fill(&mut id);
        let invite = Invite::new(hex::encode(id), &token, ns, name, ttl, self.clock.now())?;
        self.store.create_invite(&invite)?;
        self.audit(by, AuditAction::InviteCreated, invite.id.clone());
        Ok(CreatedInvite {
            invite,
            token: token.reveal(),
        })
    }

    /// Every invitation.
    pub fn list_invites(&self) -> Result<Vec<Invite>, AdminError> {
        Ok(self.store.list_invites()?)
    }

    /// Withdraws an unused invitation.
    pub fn delete_invite(&self, by: &AdminSession, id: &str) -> Result<(), AdminError> {
        let invite = self.store.delete_invite(id)?;
        self.audit(by, AuditAction::InviteRevoked, invite.id);
        Ok(())
    }

    /// Every agent.
    pub fn list_agents(&self) -> Result<Vec<Agent>, AdminError> {
        Ok(self.store.list_agents()?)
    }

    /// Every machine.
    pub fn list_machines(&self) -> Result<Vec<Machine>, AdminError> {
        Ok(self.store.list_machines()?)
    }

    /// Disables the machine `identity` (`<ns>:<name>`) and every agent it
    /// created, cutting their sessions.
    pub async fn disable_machine(
        &self,
        by: &AdminSession,
        identity: &str,
    ) -> Result<(), AdminError> {
        let identity = parse_identity(identity)?;
        let mut machine = self
            .store
            .machine(&identity)?
            .ok_or_else(|| StoreError::NotFound(format!("machine {identity}")))?;
        machine.disable();
        self.store.save_machine(&machine)?;
        self.audit(by, AuditAction::MachineDisabled, identity.to_string());
        let created = self.store.list_agents()?.into_iter().filter(|a| {
            a.enabled
                && a.identity.namespace() == &machine.namespace
                && a.machine.as_ref() == Some(&machine.name)
        });
        for agent in created {
            self.access
                .revoke(&agent.identity, Revocation::Disable)
                .await?;
            self.clear_card(&agent.identity).await;
            self.audit(by, AuditAction::AgentDisabled, agent.identity.to_string());
        }
        Ok(())
    }

    /// Issues a new token for `identity`, cutting every session of the old
    /// one. Returns the new token (shown once).
    pub async fn rotate_token(
        &self,
        by: &AdminSession,
        identity: &str,
    ) -> Result<String, AdminError> {
        let identity = parse_identity(identity)?;
        let token = new_agent_token(&*self.random);
        let shown = token.reveal();
        self.access
            .revoke(&identity, Revocation::Rotate(token))
            .await?;
        self.clear_card(&identity).await;
        self.audit(by, AuditAction::TokenRotated, identity.to_string());
        Ok(shown)
    }

    /// Disables `identity`, cutting every session.
    pub async fn disable(&self, by: &AdminSession, identity: &str) -> Result<(), AdminError> {
        let identity = parse_identity(identity)?;
        self.access.revoke(&identity, Revocation::Disable).await?;
        self.clear_card(&identity).await;
        self.audit(by, AuditAction::AgentDisabled, identity.to_string());
        Ok(())
    }

    /// Deletes a disabled agent. Its machine, if any, can create the same id
    /// again; the audit trail keeps its history.
    pub async fn delete_agent(&self, by: &AdminSession, identity: &str) -> Result<(), AdminError> {
        let identity = parse_identity(identity)?;
        self.access.delete(&identity).await?;
        self.audit(by, AuditAction::AgentDeleted, identity.to_string());
        Ok(())
    }

    /// After a revocation the kicked bridge cannot reconnect and a taken
    /// over session fires no last will, so its card would stay `online`.
    /// Mosquitto also stops handing a retained message to new subscribers
    /// once its publisher loses access (`check_retain_source`), so the
    /// janitor could never see it again. Clear it now. Best effort: the
    /// revocation itself already happened.
    async fn clear_card(&self, identity: &AgentIdentity) {
        if let Err(e) = self.cards.delete_card(identity).await {
            tracing::warn!(%identity, "could not clear the card: {e:#}");
        }
    }

    /// Removes the retained card of an agent that does not answer a
    /// liveness probe (an online agent would keep using it).
    pub async fn forget_card(&self, by: &AdminSession, identity: &str) -> Result<(), AdminError> {
        let identity = parse_identity(identity)?;
        let broker = |e: anyhow::Error| AdminError::Broker(format!("{e:#}"));
        if self.cards.alive(&identity).await.map_err(broker)? {
            return Err(AdminError::Online);
        }
        self.cards.delete_card(&identity).await.map_err(broker)?;
        self.audit(by, AuditAction::CardForgotten, identity.to_string());
        Ok(())
    }

    /// The latest `limit` audit events, newest first.
    pub fn audit_trail(&self, limit: u32) -> Result<Vec<AuditEvent>, AdminError> {
        Ok(self.store.recent_events(limit)?)
    }
}

fn parse_ns(name: &str) -> Result<Namespace, AdminError> {
    Namespace::parse(name).map_err(|e| AdminError::Invalid(e.to_string()))
}

fn parse_identity(identity: &str) -> Result<AgentIdentity, AdminError> {
    AgentIdentity::parse(identity).map_err(|e| AdminError::Invalid(e.to_string()))
}
