//! Broker authentication and ACL decisions (the mosquitto-go-auth HTTP
//! backend calls them on every CONNECT and every topic access).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use koine_protocol::{AgentIdentity, Topic};
use tokio::sync::Mutex;

use crate::app::telemetry::BrokerEvents;
use crate::domain::acl::{self, Access, Role};
use crate::domain::credentials::{AgentToken, digest_eq, sha256_hex};
use crate::domain::flood::{
    CutPair, Destination, FloodGuard, FloodPolicy, LimitedSender, Pair, Refusal,
};
use crate::domain::rate::{Limiter, Rate};
use crate::domain::sessions::{SessionRegistry, classify};
use crate::domain::telemetry::{Publish, Recipient};
use crate::ports::{BrokerControl, Clock, Store, StoreError};

/// Prefix of client ids the internal account may always use.
pub const INTERNAL_CLIENT_PREFIX: &str = "koined:";

/// Default limit of failed CONNECTs per identity.
pub const DEFAULT_AUTH_FAILURES: Rate = Rate {
    per_minute: 20.0,
    burst: 10.0,
};

/// The account koined itself uses on the broker (kicks, janitor). Its name
/// has no `:`, so it can never collide with an agent identity.
#[derive(Clone)]
pub struct InternalAccount {
    /// Username.
    pub username: String,
    /// SHA-256 of its password.
    pub password_hash: String,
}

impl InternalAccount {
    /// Account `username` with `password`.
    pub fn new(username: &str, password: &str) -> Self {
        Self {
            username: username.to_owned(),
            password_hash: sha256_hex(password.as_bytes()),
        }
    }
}

/// Mutable state guarded by one lock: authentication, ACL checks and
/// revocation all decide under it, so a revocation cannot interleave with
/// an authentication.
#[derive(Default)]
pub(crate) struct AccessState {
    pub(crate) sessions: SessionRegistry,
    /// Current credential generation per identity, mirrored from storage.
    pub(crate) generations: HashMap<AgentIdentity, u64>,
    /// Client ids the internal account may use while it kicks them.
    pub(crate) pending_kicks: HashSet<String>,
}

/// Authentication and authorization of broker sessions.
pub struct AccessControl {
    pub(crate) store: Arc<dyn Store>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) broker: Arc<dyn BrokerControl>,
    internal: InternalAccount,
    pub(crate) state: Arc<Mutex<AccessState>>,
    failures: std::sync::Mutex<Limiter>,
    flood: std::sync::Mutex<FloodGuard>,
    auth_requests: AtomicU64,
    acl_denied: AtomicU64,
    flood_denied: AtomicU64,
    pair_cuts: AtomicU64,
    events: BrokerEvents,
}

impl AccessControl {
    /// Access control over `store`, restoring authorized main MQTT sessions.
    pub fn new(
        store: Arc<dyn Store>,
        clock: Arc<dyn Clock>,
        broker: Arc<dyn BrokerControl>,
        internal: InternalAccount,
        failures: Rate,
        flood: FloodPolicy,
    ) -> Result<Self, StoreError> {
        let mut state = AccessState::default();
        for (identity, generation) in store.mqtt_main_sessions()? {
            state
                .sessions
                .register_main(&identity, &identity.to_string(), generation);
            state.generations.insert(identity, generation);
        }
        Ok(Self {
            store,
            clock,
            broker,
            internal,
            state: Arc::new(Mutex::new(state)),
            failures: std::sync::Mutex::new(Limiter::new(failures)),
            flood: std::sync::Mutex::new(FloodGuard::new(flood)),
            auth_requests: AtomicU64::new(0),
            acl_denied: AtomicU64::new(0),
            flood_denied: AtomicU64::new(0),
            pair_cuts: AtomicU64::new(0),
            events: BrokerEvents::disabled(),
        })
    }

    /// Records every agent publish to an inbox or the broadcast topic in
    /// `events` (sender, destination, verdict; never the payload).
    #[must_use]
    pub fn with_events(mut self, events: BrokerEvents) -> Self {
        self.events = events;
        self
    }

    /// Value of `koined_mqtt_auth_requests_total`.
    pub fn auth_requests(&self) -> u64 {
        self.auth_requests.load(Ordering::Relaxed)
    }

    /// Value of `koined_mqtt_acl_denied_total`.
    pub fn acl_denied(&self) -> u64 {
        self.acl_denied.load(Ordering::Relaxed)
    }

    /// Value of `koined_mqtt_flood_denied_total`: publishes refused by the
    /// storm guard (also counted in `acl_denied`).
    pub fn flood_denied(&self) -> u64 {
        self.flood_denied.load(Ordering::Relaxed)
    }

    /// Value of `koined_mqtt_pair_cuts_total`.
    pub fn pair_cuts(&self) -> u64 {
        self.pair_cuts.load(Ordering::Relaxed)
    }

    /// Value of `koined_telemetry_broker_dropped_total`: publish events
    /// dropped because their queue was full.
    pub fn events_dropped(&self) -> u64 {
        self.events.dropped()
    }

    /// Pairs of agents cut by the storm guard right now.
    pub fn cut_pairs(&self) -> Vec<CutPair> {
        self.flood
            .lock()
            .expect("flood guard")
            .cut_pairs(self.clock.now())
    }

    /// Agents refused for their sending rate in the last minutes.
    pub fn limited_senders(&self) -> Vec<LimitedSender> {
        self.flood
            .lock()
            .expect("flood guard")
            .limited_senders(self.clock.now())
    }

    /// Lifts the cut of a pair. Returns whether it was cut.
    pub fn restore_pair(&self, pair: &Pair) -> bool {
        self.flood
            .lock()
            .expect("flood guard")
            .restore(pair, self.clock.now())
    }

    /// Decides a CONNECT. True only for a valid credential whose client id
    /// belongs to the username, under the current generation.
    pub async fn authenticate(&self, username: &str, password: &str, client_id: &str) -> bool {
        self.auth_requests.fetch_add(1, Ordering::Relaxed);
        if username == self.internal.username {
            return self.authenticate_internal(password, client_id).await;
        }
        let Ok(identity) = AgentIdentity::parse(username) else {
            return false;
        };
        // Only koined speaks as the operator.
        if identity.agent_id().is_operator() {
            return false;
        }
        // A client id that is not this identity's would let one agent kick
        // another: refuse before anything else.
        let Some(role) = classify(&identity, client_id) else {
            return false;
        };
        let now = self.clock.now();
        if self
            .failures
            .lock()
            .expect("limiter")
            .check(username, now)
            .is_err()
        {
            return false;
        }
        let verified = AgentToken::parse(password).ok().and_then(|token| {
            let agent = self.store.agent_by_token_id(token.token_id()).ok()??;
            (agent.identity == identity && agent.accepts(&token)).then_some(agent)
        });
        let Some(agent) = verified else {
            self.failures.lock().expect("limiter").record(username, now);
            return false;
        };
        let evicted = {
            let mut st = self.state.lock().await;
            // Only check here; the generation is recorded once the session
            // is accepted, so a refusal leaves no trace in memory.
            if st
                .generations
                .get(&identity)
                .is_some_and(|&current| current != agent.generation)
            {
                return false;
            }
            match role {
                Role::Main => {
                    // A reconnect of the main session already registered
                    // under this generation is already persisted: revocation
                    // clears storage and the registry under this same lock.
                    // Skip the write so a reconnect storm does not hold the
                    // ACL lock on SQLite.
                    let known = st
                        .sessions
                        .is_active(&identity, client_id, agent.generation, now);
                    if !known {
                        match self.store.remember_mqtt_main(&agent) {
                            Ok(true) => {}
                            Ok(false) => return false,
                            Err(error) => {
                                tracing::error!(%identity, %error, "could not persist MQTT authorization");
                                return false;
                            }
                        }
                    }
                    st.generations.insert(identity.clone(), agent.generation);
                    st.sessions
                        .register_main(&identity, client_id, agent.generation);
                    Vec::new()
                }
                Role::Probe => {
                    st.generations.insert(identity.clone(), agent.generation);
                    let evicted =
                        st.sessions
                            .register_probe(&identity, client_id, agent.generation, now);
                    st.pending_kicks.extend(evicted.iter().cloned());
                    evicted
                }
            }
        };
        if !evicted.is_empty() {
            self.spawn_kicks(evicted);
        }
        true
    }

    /// The agent a bearer token belongs to, if it is its current, enabled
    /// credential. Revocation writes storage first, so a rotated or
    /// disabled token fails here at once.
    pub fn authenticate_bearer(&self, token: &str) -> Option<AgentIdentity> {
        let token = AgentToken::parse(token).ok()?;
        let agent = self.store.agent_by_token_id(token.token_id()).ok()??;
        (agent.accepts(&token) && !agent.identity.agent_id().is_operator())
            .then_some(agent.identity)
    }

    async fn authenticate_internal(&self, password: &str, client_id: &str) -> bool {
        if !digest_eq(
            &sha256_hex(password.as_bytes()),
            &self.internal.password_hash,
        ) {
            return false;
        }
        client_id.starts_with(INTERNAL_CLIENT_PREFIX)
            || self.state.lock().await.pending_kicks.contains(client_id)
    }

    /// Only the internal account is a superuser.
    pub fn superuser(&self, username: &str) -> bool {
        username == self.internal.username
    }

    /// Decides a topic access for a live session.
    pub async fn acl(&self, username: &str, client_id: &str, topic: &str, acc: i64) -> bool {
        let allowed = self.decide_acl(username, client_id, topic, acc).await;
        if !allowed {
            self.acl_denied.fetch_add(1, Ordering::Relaxed);
        }
        allowed
    }

    async fn decide_acl(&self, username: &str, client_id: &str, topic: &str, acc: i64) -> bool {
        let (Ok(identity), Some(access)) = (AgentIdentity::parse(username), Access::from_acc(acc))
        else {
            return false;
        };
        let Some(role) = classify(&identity, client_id) else {
            return false;
        };
        let now = self.clock.now();
        let st = self.state.lock().await;
        let Some(&generation) = st.generations.get(&identity) else {
            return false;
        };
        if !(st.sessions.is_active(&identity, client_id, generation, now)
            && acl::allowed(&identity, role, topic, access))
        {
            return false;
        }
        if access != Access::Write || role != Role::Main {
            return true;
        }
        let Some((ns, topic)) = Topic::parse(topic) else {
            return true;
        };
        let recipient = match &topic {
            Topic::Inbox(to) => Recipient::Agent(to.clone()),
            _ => Recipient::Broadcast,
        };
        let destination = match &topic {
            Topic::Inbox(to) => Destination::Agent(to),
            Topic::Broadcast => Destination::Broadcast {
                recipients: st
                    .generations
                    .keys()
                    .filter(|other| other.namespace() == &ns && *other != &identity)
                    .count(),
            },
            _ => return true,
        };
        drop(st);
        let verdict = self
            .flood
            .lock()
            .expect("flood guard")
            .check(&identity, destination, now);
        self.events.record(Publish {
            at: now,
            from: identity.clone(),
            to: recipient,
            allowed: verdict.is_ok(),
        });
        match verdict {
            Ok(()) => true,
            Err(refusal) => {
                self.flood_denied.fetch_add(1, Ordering::Relaxed);
                match refusal {
                    Refusal::Sender { retry_after, first } if first => tracing::warn!(
                        %identity, retry_after, "storm guard: sender over its rate, dropping its messages"
                    ),
                    Refusal::Pair { until, tripped } if tripped => {
                        self.pair_cuts.fetch_add(1, Ordering::Relaxed);
                        tracing::warn!(%identity, ?topic, %until, "storm guard: pair cut after too many messages");
                    }
                    _ => {}
                }
                false
            }
        }
    }

    /// Removes expired probe sessions and disconnects them.
    pub async fn sweep_probes(&self) {
        let expired = {
            let mut st = self.state.lock().await;
            let expired = st.sessions.sweep(self.clock.now());
            st.pending_kicks.extend(expired.iter().cloned());
            expired
        };
        if !expired.is_empty() {
            self.kick_all(expired).await;
        }
    }

    fn spawn_kicks(&self, client_ids: Vec<String>) {
        let broker = self.broker.clone();
        let state = self.state.clone();
        tokio::spawn(async move {
            for id in &client_ids {
                if let Err(e) = broker.kick(id).await {
                    tracing::warn!(client_id = %id, "kick failed: {e:#}");
                }
            }
            let mut st = state.lock().await;
            for id in &client_ids {
                st.pending_kicks.remove(id);
            }
        });
    }

    /// Disconnects `client_ids` (already in `pending_kicks`) and then stops
    /// allowing the internal account to use them.
    pub(crate) async fn kick_all(&self, client_ids: Vec<String>) {
        for id in &client_ids {
            if let Err(e) = self.broker.kick(id).await {
                tracing::warn!(client_id = %id, "kick failed: {e:#}");
            }
        }
        let mut st = self.state.lock().await;
        for id in &client_ids {
            st.pending_kicks.remove(id);
        }
    }
}
