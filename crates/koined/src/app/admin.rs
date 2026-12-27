//! Administration: login sessions and the operations the panel and the
//! Admin API offer (namespaces, invitations, token rotation, disabling
//! agents and machines, deleting disabled agents, forgetting cards, audit
//! trail). Every change is recorded with the
//! administrator who made it.

mod devices;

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
use crate::domain::totp::{self, TotpSecret};
use crate::ports::{CardBus, Clock, DeviceStore, NamespaceInfo, Random, Store, StoreError};

/// Default lifetime of an admin session (12 h).
pub const DEFAULT_SESSION_TTL: Duration = Duration::hours(12);
/// Default invitation lifetime (15 min).
pub const DEFAULT_INVITE_TTL: Duration = Duration::minutes(15);
/// How long a sign-in may wait between the password and the code.
pub const PENDING_LOGIN_TTL: Duration = Duration::minutes(5);
/// Wrong codes a pending sign-in takes before it must start again.
const PENDING_LOGIN_ATTEMPTS: u8 = 5;
/// Actor recorded for changes made from the server's console.
pub const CONSOLE: &str = "console";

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
    /// This session may not do it.
    #[error("{0}")]
    Forbidden(&'static str),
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
    /// Agents the operation would cut answer a liveness probe, and the
    /// request did not name them all in `disconnect`.
    #[error("{} still connected: {}; name them in disconnect to go on", plural_agents(.0.len()), .0.iter().map(|a| a.id.as_str()).collect::<Vec<_>>().join(", "))]
    AgentsOnline(Vec<ConnectedAgent>),
    /// Storage refused.
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<InviteError> for AdminError {
    fn from(e: InviteError) -> Self {
        Self::Invalid(e.to_string())
    }
}

/// An agent that answered a liveness probe, as its card shows it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ConnectedAgent {
    /// `<ns>:<id>`.
    pub id: String,
    /// The name it shows, if it has one.
    pub alias: Option<String>,
    /// The host its card reports (empty without a card).
    pub host: String,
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
    /// The device that opened it with its secret, if one did.
    pub device: Option<String>,
}

/// What a right password leads to: every administrator needs a second
/// factor.
#[derive(Debug)]
pub enum LoginStep {
    /// Enter the code from the authenticator app (or a recovery code).
    Code {
        /// Identifies this sign-in in the next request.
        ticket: String,
    },
    /// No second factor yet: add this secret to an authenticator app, then
    /// enter its code.
    Enroll {
        /// Identifies this sign-in in the next request.
        ticket: String,
        /// Who is signing in.
        username: String,
        /// The new secret; it is stored only once a code proves the app
        /// has it.
        secret: TotpSecret,
    },
}

/// A completed sign-in.
#[derive(Debug)]
pub struct SignedIn {
    /// Value of the session cookie.
    pub id: String,
    /// The session.
    pub session: AdminSession,
    /// Recovery codes, shown once: only when the second factor was just set
    /// up.
    pub recovery_codes: Vec<String>,
    /// Recovery codes left, when one was just spent.
    pub recovery_left: Option<u64>,
}

/// A sign-in between the password and the code.
struct PendingLogin {
    username: String,
    enroll: Option<TotpSecret>,
    expires_at: DateTime<Utc>,
    attempts: u8,
}

/// Removes `username`'s second factor, from the server's console: the
/// next sign-in sets up a new one. `false` if it had none.
pub fn reset_totp(
    store: &dyn Store,
    clock: &dyn Clock,
    username: &str,
) -> Result<bool, StoreError> {
    let reset = store.reset_totp(username)?;
    if reset {
        let event = AuditEvent::new(clock.now(), AuditAction::TotpReset, username, CONSOLE);
        record(store, &event);
    }
    Ok(reset)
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
    devices: Arc<dyn DeviceStore>,
    clock: Arc<dyn Clock>,
    random: Arc<dyn Random>,
    access: Arc<AccessControl>,
    cards: Arc<dyn CardBus>,
    pool: Arc<PasswordPool>,
    sessions: Mutex<HashMap<String, AdminSession>>,
    pending: Mutex<HashMap<String, PendingLogin>>,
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
        devices: Arc<dyn DeviceStore>,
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
            devices,
            clock,
            random,
            access,
            cards,
            pool,
            sessions: Mutex::default(),
            pending: Mutex::default(),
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

    /// Sets up `username`'s second factor with `secret` if it has none (for
    /// automated set-ups). `true` if it was set.
    pub fn bootstrap_totp(&self, username: &str, secret: &TotpSecret) -> Result<bool, AdminError> {
        if self.store.admin_totp(username)?.is_some() {
            return Ok(false);
        }
        self.store.enable_totp(username, secret, 0, &[])?;
        Ok(true)
    }

    /// Checks the password; the sign-in then needs a code (see
    /// [`Self::second_factor`]). `from` is the client IP, for the logs.
    pub async fn login(
        &self,
        username: &str,
        password: &str,
        from: &str,
    ) -> Result<LoginStep, AdminError> {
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
            tracing::warn!(username = ?username, from, "failed admin login");
            return Err(AdminError::Unauthorized);
        }
        let enroll = match self.store.admin_totp(username)? {
            Some(_) => None,
            None => {
                let mut bytes = [0u8; 20];
                self.random.fill(&mut bytes);
                Some(TotpSecret::from_bytes(bytes))
            }
        };
        let ticket = self.random_token();
        let mut pending = self.pending.lock().await;
        pending.retain(|_, p| p.expires_at > now);
        pending.insert(
            ticket.clone(),
            PendingLogin {
                username: username.to_owned(),
                enroll: enroll.clone(),
                expires_at: now + PENDING_LOGIN_TTL,
                attempts: 0,
            },
        );
        Ok(match enroll {
            None => LoginStep::Code { ticket },
            Some(secret) => LoginStep::Enroll {
                ticket,
                username: username.to_owned(),
                secret,
            },
        })
    }

    /// Completes the sign-in `ticket` with a code from the authenticator
    /// app or a recovery code, and opens a session. `from` is the client
    /// IP, recorded in the audit trail.
    pub async fn second_factor(
        &self,
        ticket: &str,
        code: &str,
        from: &str,
    ) -> Result<SignedIn, AdminError> {
        let now = self.clock.now();
        let mut pending = self.pending.lock().await;
        pending.retain(|_, p| p.expires_at > now);
        let p = pending.get_mut(ticket).ok_or(AdminError::Unauthorized)?;
        let username = p.username.clone();
        self.failures
            .lock()
            .expect("limiter")
            .check(&username, now)
            .map_err(AdminError::RateLimited)?;
        let mut signed = SignedIn {
            id: String::new(),
            session: self.new_session(&username, now),
            recovery_codes: Vec::new(),
            recovery_left: None,
        };
        let accepted = if let Some(secret) = &p.enroll {
            match secret.verify(code, now) {
                Some(step) => {
                    signed.recovery_codes = (0..totp::RECOVERY_CODES)
                        .map(|_| {
                            let mut bytes = [0u8; 8];
                            self.random.fill(&mut bytes);
                            totp::recovery_code(bytes)
                        })
                        .collect();
                    let hashes: Vec<String> = signed
                        .recovery_codes
                        .iter()
                        .map(|c| totp::recovery_hash(c))
                        .collect();
                    self.store.enable_totp(&username, secret, step, &hashes)?;
                    self.audit_as(&username, AuditAction::TotpEnrolled, &username);
                    true
                }
                None => false,
            }
        } else if totp::is_recovery_code(code) {
            signed.recovery_left = self
                .store
                .use_recovery_code(&username, &totp::recovery_hash(code))?;
            if signed.recovery_left.is_some() {
                self.audit_as(&username, AuditAction::RecoveryCodeUsed, from);
            }
            signed.recovery_left.is_some()
        } else {
            // A code works once: its step must be later than the last used.
            match self
                .store
                .admin_totp(&username)?
                .and_then(|secret| secret.verify(code, now))
            {
                Some(step) => self.store.use_totp_step(&username, step)?,
                None => false,
            }
        };
        if !accepted {
            p.attempts += 1;
            if p.attempts >= PENDING_LOGIN_ATTEMPTS {
                pending.remove(ticket);
            }
            self.failures
                .lock()
                .expect("limiter")
                .record(&username, now);
            self.audit_as(&username, AuditAction::LoginCodeFailed, from);
            return Err(AdminError::Unauthorized);
        }
        pending.remove(ticket);
        drop(pending);
        self.audit_as(&username, AuditAction::LoginSucceeded, from);
        signed.id = self.random_token();
        self.sessions
            .lock()
            .await
            .insert(signed.id.clone(), signed.session.clone());
        Ok(signed)
    }

    fn new_session(&self, username: &str, now: DateTime<Utc>) -> AdminSession {
        AdminSession {
            username: username.to_owned(),
            csrf: self.random_token(),
            expires_at: now + self.session_ttl,
            device: None,
        }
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
    pub async fn logout(&self, by: &AdminSession, session_id: &str) {
        self.sessions.lock().await.remove(session_id);
        self.audit(by, AuditAction::LoggedOut, by.username.clone());
    }

    /// Records that `by` lifted the storm guard's cut of a pair.
    pub fn audit_pair_restored(&self, by: &AdminSession, subject: String) {
        self.audit(by, AuditAction::PairRestored, subject);
    }

    fn audit(&self, by: &AdminSession, action: AuditAction, subject: impl Into<String>) {
        self.audit_as(&by.username, action, subject);
    }

    fn audit_as(&self, username: &str, action: AuditAction, subject: impl Into<String>) {
        let event = AuditEvent::new(self.clock.now(), action, subject, username);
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

    /// The agents the machine created, which disabling or deleting it
    /// takes with it.
    fn agents_of(&self, machine: &Machine) -> Result<Vec<Agent>, AdminError> {
        Ok(self
            .store
            .list_agents()?
            .into_iter()
            .filter(|a| {
                a.identity.namespace() == &machine.namespace
                    && a.machine.as_ref() == Some(&machine.name)
            })
            .collect())
    }

    /// Refuses to cut an agent that answers a liveness probe unless
    /// `disconnect` names it: a machine can have agents on more than one
    /// host (its hostname changed), and an action meant for an old, idle
    /// host must not take the connected ones with it. The probes run at
    /// once; a broker that cannot be asked refuses too.
    async fn check_connected(
        &self,
        agents: &[Agent],
        disconnect: &[String],
    ) -> Result<(), AdminError> {
        let probes = agents.iter().filter(|a| a.enabled).map(|a| async {
            let alive = self.cards.alive(&a.identity).await;
            (a.identity.clone(), alive)
        });
        let broker = |e: anyhow::Error| AdminError::Broker(format!("{e:#}"));
        let mut online = Vec::new();
        for (identity, alive) in futures_util::future::join_all(probes).await {
            if alive.map_err(broker)? && !disconnect.contains(&identity.to_string()) {
                online.push(identity);
            }
        }
        if online.is_empty() {
            return Ok(());
        }
        let mut shown = Vec::new();
        for identity in online {
            let card = self.cards.card(&identity).await.map_err(broker)?;
            shown.push(ConnectedAgent {
                id: identity.to_string(),
                alias: card
                    .as_ref()
                    .and_then(|c| c.alias.as_ref())
                    .map(|a| a.as_str().to_owned()),
                host: card.map(|c| c.host).unwrap_or_default(),
            });
        }
        shown.sort_by(|a, b| a.id.cmp(&b.id));
        Err(AdminError::AgentsOnline(shown))
    }

    /// Disables the machine `identity` (`<ns>:<name>`) and every agent it
    /// created, cutting their sessions. Connected agents must be named in
    /// `disconnect` ([`AdminError::AgentsOnline`] lists them otherwise).
    pub async fn disable_machine(
        &self,
        by: &AdminSession,
        identity: &str,
        disconnect: &[String],
    ) -> Result<(), AdminError> {
        let identity = parse_identity(identity)?;
        let mut machine = self
            .store
            .machine(&identity)?
            .ok_or_else(|| StoreError::NotFound(format!("machine {identity}")))?;
        let agents = self.agents_of(&machine)?;
        self.check_connected(&agents, disconnect).await?;
        machine.disable();
        self.store.save_machine(&machine)?;
        self.audit(by, AuditAction::MachineDisabled, identity.to_string());
        for agent in agents.into_iter().filter(|a| a.enabled) {
            self.access
                .revoke(&agent.identity, Revocation::Disable)
                .await?;
            self.clear_card(&agent.identity).await;
            self.audit(by, AuditAction::AgentDisabled, agent.identity.to_string());
        }
        Ok(())
    }

    /// Deletes the disabled machine `identity` (`<ns>:<name>`) and every
    /// agent it created, which were disabled with it. An agent reactivated
    /// since stops it before anything is deleted. Its bridges need a new
    /// invitation to come back; the audit trail keeps its history.
    pub async fn delete_machine(
        &self,
        by: &AdminSession,
        identity: &str,
    ) -> Result<(), AdminError> {
        let identity = parse_identity(identity)?;
        let machine = self
            .store
            .machine(&identity)?
            .ok_or_else(|| StoreError::NotFound(format!("machine {identity}")))?;
        if machine.enabled {
            return Err(StoreError::Conflict(format!("enabled machine {identity}")).into());
        }
        let created = self.agents_of(&machine)?;
        let enabled: Vec<_> = created
            .iter()
            .filter(|a| a.enabled)
            .map(|a| a.identity.to_string())
            .collect();
        if !enabled.is_empty() {
            return Err(StoreError::Conflict(format!(
                "agents of machine {identity} reactivated since it was disabled: {}; disable them first",
                enabled.join(", ")
            ))
            .into());
        }
        for agent in created {
            self.access.delete(&agent.identity).await?;
            self.clear_card(&agent.identity).await;
            self.audit(by, AuditAction::AgentDeleted, agent.identity.to_string());
        }
        self.store.delete_machine(&identity)?;
        self.audit(by, AuditAction::MachineDeleted, identity.to_string());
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

fn plural_agents(n: usize) -> String {
    if n == 1 {
        "1 agent".to_owned()
    } else {
        format!("{n} agents")
    }
}

fn parse_ns(name: &str) -> Result<Namespace, AdminError> {
    Namespace::parse(name).map_err(|e| AdminError::Invalid(e.to_string()))
}

fn parse_identity(identity: &str) -> Result<AgentIdentity, AdminError> {
    AgentIdentity::parse(identity).map_err(|e| AdminError::Invalid(e.to_string()))
}
