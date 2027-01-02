//! Use-case tests: SQLite in memory behind the store port, doubles for
//! the clock, randomness and the broker.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use chrono::Duration;
use koine_protocol::{AgentId, AgentIdentity, AttachmentKey, GroupName, Namespace, ProbeClientId};

use super::enroll::{Enrolled, Enrollment};
use super::mqtt_access::{AccessControl, DEFAULT_AUTH_FAILURES, InternalAccount};
use super::revoke::Revocation;
use crate::adapters::outbound::sqlite::SqliteStore;
use crate::domain::agent::Agent;
use crate::domain::attachment::StoredAttachment;
use crate::domain::audit::AuditEvent;
use crate::domain::credentials::{AgentToken, InviteToken};
use crate::domain::invite::Invite;
use crate::domain::janitor::Observation;
use crate::domain::machine::Machine;
use crate::domain::totp::TotpSecret;
use crate::ports::{Clock, NamespaceInfo, Store, StoreError};
use crate::testing::{CountingRandom, FakeBroker, FakeClock};

/// Store that counts token lookups (each one is a credential verification)
/// and main-session writes, and can refuse the latter.
pub(crate) struct CountingStore {
    pub(crate) inner: SqliteStore,
    pub(crate) lookups: AtomicUsize,
    pub(crate) remembers: AtomicUsize,
    /// Makes `remember_mqtt_main` answer `Ok(false)`, as if the credential
    /// had changed in storage behind koined's back.
    pub(crate) refuse_remember: AtomicBool,
}

impl crate::ports::NormStore for CountingStore {
    fn norms(&self) -> Result<Vec<crate::domain::norm::Norm>, StoreError> {
        self.inner.norms()
    }
    fn change_norms(
        &self,
        ns: &Namespace,
        changes: &[crate::domain::proposal::Change],
        origin: &crate::domain::norm::Origin,
        audit: &AuditEvent,
    ) -> Result<Result<Vec<crate::domain::norm::Norm>, String>, StoreError> {
        self.inner.change_norms(ns, changes, origin, audit)
    }
    fn confirm_norms(
        &self,
        seen: &[(String, String)],
        audit: &AuditEvent,
    ) -> Result<bool, StoreError> {
        self.inner.confirm_norms(seen, audit)
    }
    fn norm_review(
        &self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<Option<chrono::DateTime<chrono::Utc>>, StoreError> {
        self.inner.norm_review(now)
    }
}

impl crate::ports::ProposalStore for CountingStore {
    fn befores(
        &self,
        ns: &Namespace,
        changes: &[crate::domain::proposal::Change],
    ) -> Result<Vec<crate::domain::proposal::Before>, StoreError> {
        self.inner.befores(ns, changes)
    }
    fn proposals(&self) -> Result<Vec<crate::domain::proposal::Proposal>, StoreError> {
        self.inner.proposals()
    }
    fn add_proposal(
        &self,
        new: &crate::domain::proposal::Proposal,
        replaced: &[String],
        audit: &crate::domain::audit::AuditEvent,
    ) -> Result<(), StoreError> {
        self.inner.add_proposal(new, replaced, audit)
    }
    fn close_proposal(
        &self,
        id: &str,
        state: crate::domain::proposal::State,
        by: Option<&str>,
        note: Option<&str>,
        audit: &crate::domain::audit::AuditEvent,
    ) -> Result<Option<crate::domain::proposal::Proposal>, StoreError> {
        self.inner.close_proposal(id, state, by, note, audit)
    }
    fn approve_proposal(
        &self,
        proposal: &crate::domain::proposal::Proposal,
        changes: &[crate::domain::proposal::Change],
        seen: &[crate::domain::proposal::Before],
        audit: &crate::domain::audit::AuditEvent,
    ) -> Result<
        Result<crate::domain::proposal::Proposal, Vec<crate::domain::proposal::Before>>,
        StoreError,
    > {
        self.inner.approve_proposal(proposal, changes, seen, audit)
    }
    fn roles(&self) -> Result<Vec<crate::domain::proposal::Role>, StoreError> {
        self.inner.roles()
    }
    fn set_role(
        &self,
        agent: &AgentIdentity,
        text: &str,
        audit: &crate::domain::audit::AuditEvent,
    ) -> Result<bool, StoreError> {
        self.inner.set_role(agent, text, audit)
    }
}

impl Store for CountingStore {
    fn record_session_launch(
        &self,
        launch: &crate::ports::SessionLaunch,
        keep_after: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), StoreError> {
        self.inner.record_session_launch(launch, keep_after)
    }
    fn session_launches(
        &self,
        since: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<crate::ports::SessionLaunch>, StoreError> {
        self.inner.session_launches(since)
    }
    fn session_spots(&self) -> Result<Vec<crate::ports::SessionSpot>, StoreError> {
        self.inner.session_spots()
    }
    fn save_session_spot(&self, spot: &crate::ports::SessionSpot) -> Result<(), StoreError> {
        self.inner.save_session_spot(spot)
    }
    fn create_namespace(
        &self,
        ns: &Namespace,
        d: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), StoreError> {
        self.inner.create_namespace(ns, d, now)
    }
    fn namespace_exists(&self, ns: &Namespace) -> Result<bool, StoreError> {
        self.inner.namespace_exists(ns)
    }
    fn list_namespaces(&self) -> Result<Vec<NamespaceInfo>, StoreError> {
        self.inner.list_namespaces()
    }
    fn delete_namespace(&self, ns: &Namespace) -> Result<(), StoreError> {
        self.inner.delete_namespace(ns)
    }
    fn delete_invite(&self, id: &str) -> Result<Invite, StoreError> {
        self.inner.delete_invite(id)
    }
    fn record_event(&self, e: &AuditEvent) -> Result<(), StoreError> {
        self.inner.record_event(e)
    }
    fn recent_events(&self, limit: u32) -> Result<Vec<AuditEvent>, StoreError> {
        self.inner.recent_events(limit)
    }
    fn approval_management(
        &self,
        agent: &AgentIdentity,
    ) -> Result<koine_protocol::approval::ApprovalManagement, StoreError> {
        self.inner.approval_management(agent)
    }
    fn set_approval_management(
        &self,
        agent: &AgentIdentity,
        conversation: Option<&str>,
        managed: bool,
        audit: &AuditEvent,
    ) -> Result<(), StoreError> {
        self.inner
            .set_approval_management(agent, conversation, managed, audit)
    }
    fn begin_approval(
        &self,
        request: &koine_protocol::approval::ApprovalRequest,
        audit: &AuditEvent,
    ) -> Result<bool, StoreError> {
        self.inner.begin_approval(request, audit)
    }
    fn approval_status(
        &self,
        agent: &AgentIdentity,
        id: &koine_protocol::MessageId,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<crate::domain::approval::ApprovalStatus, StoreError> {
        self.inner.approval_status(agent, id, now)
    }
    fn pending_approvals(
        &self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<koine_protocol::approval::ApprovalRequest>, StoreError> {
        self.inner.pending_approvals(now)
    }
    fn pending_approval(
        &self,
        id: &koine_protocol::MessageId,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<Option<koine_protocol::approval::ApprovalRequest>, StoreError> {
        self.inner.pending_approval(id, now)
    }
    fn decide_approval(
        &self,
        id: &koine_protocol::MessageId,
        decision: &koine_protocol::approval::SignedApproval,
        audit: &AuditEvent,
    ) -> Result<bool, StoreError> {
        self.inner.decide_approval(id, decision, audit)
    }
    fn take_approval(
        &self,
        agent: &koine_protocol::AgentIdentity,
        id: &koine_protocol::MessageId,
    ) -> Result<
        Option<(
            koine_protocol::approval::ApprovalRequest,
            koine_protocol::approval::SignedApproval,
        )>,
        StoreError,
    > {
        self.inner.take_approval(agent, id)
    }
    fn cancel_approval(
        &self,
        agent: &koine_protocol::AgentIdentity,
        id: &koine_protocol::MessageId,
        audit: &AuditEvent,
    ) -> Result<bool, StoreError> {
        self.inner.cancel_approval(agent, id, audit)
    }
    fn settle_approvals(&self, now: chrono::DateTime<chrono::Utc>) -> Result<(), StoreError> {
        self.inner.settle_approvals(now)
    }
    fn operator_key(&self, fresh: &[u8; 32]) -> Result<[u8; 32], StoreError> {
        self.inner.operator_key(fresh)
    }
    fn record_message(
        &self,
        m: &crate::domain::operator::OperatorMessage,
    ) -> Result<bool, StoreError> {
        self.inner.record_message(m)
    }
    fn conversation(
        &self,
        peer: &AgentIdentity,
        limit: u32,
    ) -> Result<Vec<crate::domain::operator::ChatEntry>, StoreError> {
        self.inner.conversation(peer, limit)
    }
    fn star_message(
        &self,
        message: &crate::domain::starred::MessageRef,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<Option<crate::domain::starred::StarChange>, StoreError> {
        self.inner.star_message(message, now)
    }
    fn unstar_message(
        &self,
        message: &crate::domain::starred::MessageRef,
    ) -> Result<Option<crate::domain::starred::StarChange>, StoreError> {
        self.inner.unstar_message(message)
    }
    fn starred_messages(
        &self,
        chat: Option<&crate::domain::favorite::Favorite>,
    ) -> Result<Vec<crate::domain::operator::ChatEntry>, StoreError> {
        self.inner.starred_messages(chat)
    }
    fn message_context(
        &self,
        message: &crate::domain::starred::MessageRef,
        each: u32,
    ) -> Result<crate::domain::starred::MessageContext, StoreError> {
        self.inner.message_context(message, each)
    }
    fn activity(
        &self,
    ) -> Result<
        (
            Vec<crate::domain::operator::ChatActivity>,
            Vec<crate::domain::operator::GroupActivity>,
        ),
        StoreError,
    > {
        self.inner.activity()
    }
    fn answer_questions(
        &self,
        peer: &AgentIdentity,
        group: Option<&GroupName>,
    ) -> Result<bool, StoreError> {
        self.inner.answer_questions(peer, group)
    }
    fn put_question_away(
        &self,
        message: &crate::domain::starred::MessageRef,
    ) -> Result<bool, StoreError> {
        self.inner.put_question_away(message)
    }
    fn mark_read(&self, peer: &AgentIdentity) -> Result<(), StoreError> {
        self.inner.mark_read(peer)
    }
    fn mark_group_read(&self, namespace: &Namespace, group: &GroupName) -> Result<(), StoreError> {
        self.inner.mark_group_read(namespace, group)
    }
    fn sent_group(
        &self,
        peer: &AgentIdentity,
        message_id: &str,
    ) -> Result<Option<koine_protocol::GroupName>, StoreError> {
        self.inner.sent_group(peer, message_id)
    }
    fn group_conversation(
        &self,
        ns: &Namespace,
        group: &koine_protocol::GroupName,
        limit: u32,
    ) -> Result<Vec<crate::domain::operator::ChatEntry>, StoreError> {
        self.inner.group_conversation(ns, group, limit)
    }
    fn create_invite(&self, i: &Invite) -> Result<(), StoreError> {
        self.inner.create_invite(i)
    }
    fn list_invites(&self) -> Result<Vec<Invite>, StoreError> {
        self.inner.list_invites()
    }
    fn enroll_machine(
        &self,
        h: &str,
        r: Option<AgentId>,
        now: chrono::DateTime<chrono::Utc>,
        make: &mut dyn FnMut(Namespace, AgentId) -> Machine,
    ) -> Result<(Machine, String), StoreError> {
        self.inner.enroll_machine(h, r, now, make)
    }
    fn machine(&self, id: &AgentIdentity) -> Result<Option<Machine>, StoreError> {
        self.inner.machine(id)
    }
    fn machine_by_token_id(&self, t: &str) -> Result<Option<Machine>, StoreError> {
        self.inner.machine_by_token_id(t)
    }
    fn save_machine(&self, m: &Machine) -> Result<(), StoreError> {
        self.inner.save_machine(m)
    }
    fn list_machines(&self) -> Result<Vec<Machine>, StoreError> {
        self.inner.list_machines()
    }
    fn delete_machine(&self, id: &AgentIdentity) -> Result<(), StoreError> {
        self.inner.delete_machine(id)
    }
    fn insert_agent(&self, a: &Agent) -> Result<(), StoreError> {
        self.inner.insert_agent(a)
    }
    fn agent(&self, id: &AgentIdentity) -> Result<Option<Agent>, StoreError> {
        self.inner.agent(id)
    }
    fn agent_by_token_id(&self, t: &str) -> Result<Option<Agent>, StoreError> {
        self.lookups.fetch_add(1, Ordering::SeqCst);
        self.inner.agent_by_token_id(t)
    }
    fn save_agent(&self, a: &Agent) -> Result<(), StoreError> {
        self.inner.save_agent(a)
    }
    fn delete_agent(&self, id: &AgentIdentity) -> Result<(), StoreError> {
        self.inner.delete_agent(id)
    }
    fn remember_mqtt_main(&self, a: &Agent) -> Result<bool, StoreError> {
        self.remembers.fetch_add(1, Ordering::SeqCst);
        if self.refuse_remember.load(Ordering::SeqCst) {
            return Ok(false);
        }
        self.inner.remember_mqtt_main(a)
    }
    fn mqtt_main_sessions(&self) -> Result<Vec<(AgentIdentity, u64)>, StoreError> {
        self.inner.mqtt_main_sessions()
    }
    fn list_agents(&self) -> Result<Vec<Agent>, StoreError> {
        self.inner.list_agents()
    }
    fn admin_password_hash(&self, u: &str) -> Result<Option<String>, StoreError> {
        self.inner.admin_password_hash(u)
    }
    fn create_admin(
        &self,
        u: &str,
        h: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), StoreError> {
        self.inner.create_admin(u, h, now)
    }
    fn admin_count(&self) -> Result<u64, StoreError> {
        self.inner.admin_count()
    }
    fn admin_totp(&self, u: &str) -> Result<Option<TotpSecret>, StoreError> {
        self.inner.admin_totp(u)
    }
    fn enable_totp(
        &self,
        u: &str,
        s: &TotpSecret,
        step: u64,
        h: &[String],
    ) -> Result<(), StoreError> {
        self.inner.enable_totp(u, s, step, h)
    }
    fn use_totp_step(&self, u: &str, step: u64) -> Result<bool, StoreError> {
        self.inner.use_totp_step(u, step)
    }
    fn use_recovery_code(&self, u: &str, h: &str) -> Result<Option<u64>, StoreError> {
        self.inner.use_recovery_code(u, h)
    }
    fn reset_totp(&self, u: &str) -> Result<bool, StoreError> {
        self.inner.reset_totp(u)
    }
    fn create_group(
        &self,
        ns: &Namespace,
        n: &GroupName,
        d: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), StoreError> {
        self.inner.create_group(ns, n, d, now)
    }
    fn update_group(&self, ns: &Namespace, n: &GroupName, d: &str) -> Result<(), StoreError> {
        self.inner.update_group(ns, n, d)
    }
    fn set_group_alias(
        &self,
        ns: &Namespace,
        n: &GroupName,
        a: Option<&str>,
    ) -> Result<(), StoreError> {
        self.inner.set_group_alias(ns, n, a)
    }
    fn set_group_mode(
        &self,
        ns: &Namespace,
        n: &GroupName,
        m: koine_protocol::GroupMode,
    ) -> Result<(), StoreError> {
        self.inner.set_group_mode(ns, n, m)
    }
    fn delete_group(&self, ns: &Namespace, n: &GroupName) -> Result<(), StoreError> {
        self.inner.delete_group(ns, n)
    }
    fn add_group_member(
        &self,
        ns: &Namespace,
        n: &GroupName,
        a: &AgentId,
    ) -> Result<bool, StoreError> {
        self.inner.add_group_member(ns, n, a)
    }
    fn remove_group_member(
        &self,
        ns: &Namespace,
        n: &GroupName,
        a: &AgentId,
    ) -> Result<bool, StoreError> {
        self.inner.remove_group_member(ns, n, a)
    }
    fn groups(&self) -> Result<Vec<(Namespace, koine_protocol::Group)>, StoreError> {
        self.inner.groups()
    }
    fn host_labels(&self) -> Result<Vec<crate::domain::host_label::HostLabel>, StoreError> {
        self.inner.host_labels()
    }
    fn set_host_label(
        &self,
        host: &str,
        label: Option<&str>,
        now: chrono::DateTime<chrono::Utc>,
        audit: &AuditEvent,
    ) -> Result<bool, StoreError> {
        self.inner.set_host_label(host, label, now, audit)
    }
    fn favorites(&self) -> Result<Vec<crate::domain::favorite::Favorite>, StoreError> {
        self.inner.favorites()
    }
    fn add_favorite(
        &self,
        chat: &crate::domain::favorite::Favorite,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<bool, StoreError> {
        self.inner.add_favorite(chat, now)
    }
    fn remove_favorite(
        &self,
        chat: &crate::domain::favorite::Favorite,
    ) -> Result<bool, StoreError> {
        self.inner.remove_favorite(chat)
    }
    fn allow_rules(&self) -> Result<Vec<crate::domain::allow_rule::AllowRule>, StoreError> {
        self.inner.allow_rules()
    }
    fn add_allow_rule(
        &self,
        agent: &koine_protocol::AgentIdentity,
        cover: &crate::domain::allow_rule::Cover,
        audit: &crate::domain::audit::AuditEvent,
    ) -> Result<(), StoreError> {
        self.inner.add_allow_rule(agent, cover, audit)
    }
    fn remove_allow_rule(
        &self,
        id: i64,
        audit: &crate::domain::audit::AuditEvent,
    ) -> Result<bool, StoreError> {
        self.inner.remove_allow_rule(id, audit)
    }
    fn allow_rule_used(
        &self,
        id: i64,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), StoreError> {
        self.inner.allow_rule_used(id, now)
    }
    fn pictures(&self) -> Result<Vec<crate::domain::picture::Picture>, StoreError> {
        self.inner.pictures()
    }
    fn set_picture(
        &self,
        agent: &koine_protocol::AgentIdentity,
        emoji: Option<&str>,
        now: chrono::DateTime<chrono::Utc>,
        audit: &crate::domain::audit::AuditEvent,
    ) -> Result<(), StoreError> {
        self.inner.set_picture(agent, emoji, now, audit)
    }
    fn insert_attachment(&self, a: &StoredAttachment) -> Result<(), StoreError> {
        self.inner.insert_attachment(a)
    }
    fn attachment(&self, k: &AttachmentKey) -> Result<Option<StoredAttachment>, StoreError> {
        self.inner.attachment(k)
    }
    fn attachments(
        &self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<StoredAttachment>, StoreError> {
        self.inner.attachments(now)
    }
    fn expired_attachments(
        &self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<AttachmentKey>, StoreError> {
        self.inner.expired_attachments(now)
    }
    fn renew_attachment(
        &self,
        k: &AttachmentKey,
        until: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), StoreError> {
        self.inner.renew_attachment(k, until)
    }
    fn delete_attachment(&self, k: &AttachmentKey) -> Result<(), StoreError> {
        self.inner.delete_attachment(k)
    }
    fn observations(&self) -> Result<Vec<Observation>, StoreError> {
        self.inner.observations()
    }
    fn replace_observations(&self, o: &[Observation]) -> Result<(), StoreError> {
        self.inner.replace_observations(o)
    }
}

pub(crate) struct World {
    pub store: Arc<CountingStore>,
    pub clock: Arc<FakeClock>,
    pub broker: Arc<FakeBroker>,
    pub access: Arc<AccessControl>,
    pub enrollment: Enrollment,
    random: Arc<CountingRandom>,
}

pub(crate) const INTERNAL_PASSWORD: &str = "internal-secret";

impl World {
    pub fn new() -> Self {
        Self::with_store(SqliteStore::in_memory().unwrap())
    }

    fn with_store(inner: SqliteStore) -> Self {
        Self::with_store_and_events(inner, super::telemetry::BrokerEvents::disabled())
    }

    /// A world whose broker checks record publishes in `events`.
    pub fn with_events(events: super::telemetry::BrokerEvents) -> Self {
        Self::with_store_and_events(SqliteStore::in_memory().unwrap(), events)
    }

    fn with_store_and_events(inner: SqliteStore, events: super::telemetry::BrokerEvents) -> Self {
        let store = Arc::new(CountingStore {
            inner,
            lookups: AtomicUsize::new(0),
            remembers: AtomicUsize::new(0),
            refuse_remember: AtomicBool::new(false),
        });
        let clock = Arc::new(FakeClock::new());
        for ns in ["ns", "other"] {
            store
                .create_namespace(&Namespace::parse(ns).unwrap(), "", clock.now())
                .unwrap();
        }
        let broker = Arc::new(FakeBroker::default());
        let random = Arc::new(CountingRandom::default());
        let access = Arc::new(
            AccessControl::new(
                store.clone(),
                clock.clone(),
                broker.clone(),
                InternalAccount::new("koined", INTERNAL_PASSWORD),
                DEFAULT_AUTH_FAILURES,
                crate::domain::flood::FloodPolicy::default(),
            )
            .unwrap()
            .with_events(events),
        );
        let enrollment = Enrollment::new(
            access.clone(),
            clock.clone(),
            random.clone(),
            "mqtts://bus.example.com".into(),
            "https://bus.example.com".into(),
        );
        Self {
            store,
            clock,
            broker,
            access,
            enrollment,
            random,
        }
    }

    pub fn invite(&self, ns: &str) -> String {
        let mut bytes = [0u8; 32];
        crate::ports::Random::fill(&*self.random, &mut bytes);
        let token = InviteToken::from_random(bytes);
        let invite = Invite::new(
            hex::encode(&bytes[..8]),
            &token,
            Namespace::parse(ns).unwrap(),
            None,
            Duration::minutes(15),
            self.clock.now(),
        )
        .unwrap();
        self.store.create_invite(&invite).unwrap();
        token.reveal()
    }

    /// Stores the agent `ns:id` (as if a machine had created it, without
    /// the id prefix rule) and returns its token.
    pub async fn agent(&self, ns: &str, id: &str) -> Enrolled {
        let identity = AgentIdentity::parse(&format!("{ns}:{id}")).unwrap();
        let token = super::enroll::new_agent_token(&*self.random);
        self.store
            .insert_agent(&Agent::enroll(
                identity.clone(),
                &token,
                None,
                self.clock.now(),
            ))
            .unwrap();
        Enrolled {
            agent_id: identity.agent_id().clone(),
            namespace: identity.namespace().clone(),
            username: identity.to_string(),
            client_id: identity.to_string(),
            token: token.reveal(),
            broker_url: "mqtts://bus.example.com".into(),
            api_url: "https://bus.example.com".into(),
        }
    }

    pub fn kicked(&self) -> Vec<String> {
        self.broker.kicked.lock().unwrap().clone()
    }
}

fn probe_id(identity: &str, n: u32) -> String {
    ProbeClientId::new(AgentIdentity::parse(identity).unwrap(), n).to_string()
}

const INBOX_A: &str = "koine/v1/ns/agents/a/inbox";

#[tokio::test]
async fn a_single_use_machine_invitation_lets_the_machine_create_agents() {
    let w = World::new();
    let invite = w.invite("ns");
    let m = w
        .enrollment
        .enroll_machine(&invite, Some("m"))
        .await
        .unwrap();
    assert!(
        w.enrollment
            .enroll_machine(&invite, Some("x"))
            .await
            .is_err(),
        "second use"
    );
    let key = koine_protocol::SigningKey::from_bytes(&[1; 32])
        .public_key()
        .to_string();
    let e = w.enrollment.provision(&m.token, "m-a", &key).await.unwrap();
    assert_eq!(
        (e.username.as_str(), e.client_id.as_str()),
        ("ns:m-a", "ns:m-a")
    );
    let token = AgentToken::parse(&e.token).unwrap();
    let stored = w
        .store
        .agent_by_token_id(token.token_id())
        .unwrap()
        .unwrap();
    assert_eq!(stored.token_hash, token.secret_hash());
    assert!(!stored.token_hash.contains(&e.token[21..]));
    assert_eq!(stored.machine.as_ref().map(AgentId::as_str), Some("m"));
    assert!(w.access.authenticate("ns:m-a", &e.token, "ns:m-a").await);
    let expired = w.invite("ns");
    w.clock.advance(Duration::minutes(16));
    assert!(
        w.enrollment
            .enroll_machine(&expired, Some("n"))
            .await
            .is_err(),
        "expired"
    );
}

#[tokio::test]
async fn connect_binds_the_client_id_to_the_username() {
    let w = World::new();
    let a = w.agent("ns", "a").await;
    w.agent("ns", "b").await;
    let acc = &w.access;
    assert!(acc.authenticate("ns:a", &a.token, "ns:a").await);
    assert!(
        acc.authenticate("ns:a", &a.token, &probe_id("ns:a", 1))
            .await
    );
    for stolen in ["ns:b", "ns:b:probe:deadbeef", "other:a", "koined:x"] {
        assert!(
            !acc.authenticate("ns:a", &a.token, stolen).await,
            "{stolen}"
        );
    }
    // An agent id that merely contains `-probe-` is a normal agent.
    let tricky = w.agent("ns", "x-probe-deadbeef").await;
    assert!(
        acc.authenticate("ns:x-probe-deadbeef", &tricky.token, "ns:x-probe-deadbeef")
            .await
    );
    assert!(
        !acc.authenticate("ns:x", &tricky.token, "ns:x-probe-deadbeef")
            .await
    );
    // Token of another agent, or garbage.
    assert!(!acc.authenticate("ns:b", &a.token, "ns:b").await);
    assert!(!acc.authenticate("ns:a", "koi_garbage", "ns:a").await);
}

#[tokio::test]
async fn the_storm_guard_cuts_a_ping_pong_but_not_reads_or_other_pairs() {
    let w = World::new();
    let a = w.agent("ns", "a").await;
    let b = w.agent("ns", "b").await;
    let acc = &w.access;
    assert!(acc.authenticate("ns:a", &a.token, "ns:a").await);
    assert!(acc.authenticate("ns:b", &b.token, "ns:b").await);
    const INBOX_B: &str = "koine/v1/ns/agents/b/inbox";
    let pair_max = crate::domain::flood::FloodPolicy::default().pair_max;
    for i in 0..pair_max {
        let ok = if i % 2 == 0 {
            acc.acl("ns:a", "ns:a", INBOX_B, 2).await
        } else {
            acc.acl("ns:b", "ns:b", INBOX_A, 2).await
        };
        assert!(ok, "message {i} is within the pair limit");
    }
    assert!(
        !acc.acl("ns:a", "ns:a", INBOX_B, 2).await,
        "the pair is cut"
    );
    assert!(
        !acc.acl("ns:b", "ns:b", INBOX_A, 2).await,
        "in both directions"
    );
    assert!(
        acc.acl("ns:a", "ns:a", "koine/v1/ns/agents/c/inbox", 2)
            .await,
        "other pairs keep working"
    );
    assert!(
        acc.acl("ns:a", "ns:a", "koine/v1/ns/agents/operator/inbox", 2)
            .await,
        "replies to the operator are not a pair"
    );
    assert!(
        acc.acl("ns:b", "ns:b", INBOX_B, 1).await,
        "reads are not limited"
    );
    assert_eq!(acc.pair_cuts(), 1);
    assert_eq!(acc.flood_denied(), 2);
    let cut = acc.cut_pairs();
    assert_eq!(cut.len(), 1);
    assert!(acc.restore_pair(&cut[0].pair));
    assert!(
        acc.acl("ns:a", "ns:a", INBOX_B, 2).await,
        "restored by the admin"
    );
}

#[tokio::test]
async fn acl_enforces_sessions_and_topics() {
    let w = World::new();
    let a = w.agent("ns", "a").await;
    let acc = &w.access;
    assert!(!acc.acl("ns:a", "ns:a", INBOX_A, 4).await, "no session yet");
    assert!(acc.authenticate("ns:a", &a.token, "ns:a").await);
    assert!(acc.acl("ns:a", "ns:a", INBOX_A, 4).await);
    assert!(
        acc.acl("ns:a", "ns:a", "koine/v1/ns/agents/b/inbox", 2)
            .await
    );
    assert!(
        !acc.acl("ns:a", "ns:a", "koine/v1/ns/agents/b/inbox", 4)
            .await,
        "other inbox"
    );
    assert!(
        !acc.acl("ns:a", "ns:a", "koine/v1/ns/agents/b/card", 2)
            .await,
        "other card"
    );
    assert!(
        !acc.acl("ns:a", "ns:a", "koine/v1/other/broadcast", 2).await,
        "other namespace"
    );
    assert!(!acc.acl("ns:a", "ns:a", "#", 4).await);
    let probe = probe_id("ns:a", 7);
    assert!(acc.authenticate("ns:a", &a.token, &probe).await);
    assert!(
        acc.acl("ns:a", &probe, "koine/v1/ns/agents/+/card", 4)
            .await
    );
    assert!(
        !acc.acl("ns:a", &probe, INBOX_A, 4).await,
        "probe reads no inbox"
    );
    assert!(
        !acc.acl("ns:a", &probe, "koine/v1/ns/broadcast", 2).await,
        "probe cannot broadcast"
    );
    assert!(
        !acc.acl("ns:a", &probe, "koine/v1/ns/agents/a/card", 2)
            .await,
        "probe cannot publish cards"
    );
}

#[tokio::test]
async fn internal_account_uses_foreign_client_ids_only_while_kicking() {
    let w = World::new();
    let acc = &w.access;
    assert!(acc.superuser("koined"));
    assert!(!acc.superuser("ns:a"));
    assert!(
        acc.authenticate("koined", INTERNAL_PASSWORD, "koined:janitor")
            .await
    );
    assert!(!acc.authenticate("koined", "wrong", "koined:janitor").await);
    assert!(!acc.authenticate("koined", INTERNAL_PASSWORD, "ns:a").await);
    acc.state.lock().await.pending_kicks.insert("ns:a".into());
    assert!(acc.authenticate("koined", INTERNAL_PASSWORD, "ns:a").await);
}

#[tokio::test]
async fn failure_burst_blocks_an_identity_without_checking_tokens() {
    let w = World::new();
    let a = w.agent("ns", "a").await;
    let b = w.agent("ns", "b").await;
    let wrong = AgentToken::from_random([0; 8], [0; 32]).reveal();
    let burst = DEFAULT_AUTH_FAILURES.burst as usize;
    for _ in 0..burst {
        assert!(!w.access.authenticate("ns:a", &wrong, "ns:a").await);
    }
    let lookups = w.store.lookups.load(Ordering::SeqCst);
    // Blocked: even the right token is refused, and no token is looked up.
    for _ in 0..5 {
        assert!(!w.access.authenticate("ns:a", &a.token, "ns:a").await);
    }
    assert_eq!(w.store.lookups.load(Ordering::SeqCst), lookups);
    // Another identity is unaffected.
    assert!(w.access.authenticate("ns:b", &b.token, "ns:b").await);
    // The window passes and the legitimate client recovers.
    w.clock.advance(Duration::seconds(60));
    assert!(w.access.authenticate("ns:a", &a.token, "ns:a").await);
}

#[tokio::test]
async fn sequential_probes_succeed_and_concurrent_ones_are_capped() {
    let w = World::new();
    let a = w.agent("ns", "a").await;
    for n in 0..6 {
        assert!(
            w.access
                .authenticate("ns:a", &a.token, &probe_id("ns:a", n))
                .await,
            "{n}"
        );
        w.clock.advance(Duration::seconds(31));
    }
    let base = 100;
    for n in base..base + 4 {
        assert!(
            w.access
                .authenticate("ns:a", &a.token, &probe_id("ns:a", n))
                .await
        );
    }
    assert!(
        w.access
            .authenticate("ns:a", &a.token, &probe_id("ns:a", base + 4))
            .await
    );
    tokio::task::yield_now().await;
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    let oldest = probe_id("ns:a", base);
    assert!(w.kicked().contains(&oldest), "{:?}", w.kicked());
    assert!(
        !w.access
            .acl("ns:a", &oldest, "koine/v1/ns/agents/+/card", 4)
            .await
    );
    assert!(
        w.access
            .acl(
                "ns:a",
                &probe_id("ns:a", base + 4),
                "koine/v1/ns/agents/+/card",
                4
            )
            .await
    );
    let st = w.access.state.lock().await;
    assert_eq!(
        st.sessions
            .probe_count(&AgentIdentity::parse("ns:a").unwrap()),
        4
    );
}

#[tokio::test]
async fn expired_probes_lose_access_and_are_swept() {
    let w = World::new();
    let a = w.agent("ns", "a").await;
    let probe = probe_id("ns:a", 42);
    assert!(w.access.authenticate("ns:a", &a.token, &probe).await);
    w.clock.advance(Duration::seconds(30));
    assert!(
        !w.access
            .acl("ns:a", &probe, "koine/v1/ns/agents/+/card", 4)
            .await,
        "403 at once"
    );
    w.access.sweep_probes().await;
    assert_eq!(w.kicked(), vec![probe.clone()]);
    assert!(w.access.state.lock().await.pending_kicks.is_empty());
}

#[tokio::test]
async fn revocation_kicks_main_and_probe_sessions() {
    let w = World::new();
    let a = w.agent("ns", "a").await;
    let identity = AgentIdentity::parse("ns:a").unwrap();
    let probe = probe_id("ns:a", 5);
    assert!(w.access.authenticate("ns:a", &a.token, "ns:a").await);
    assert!(w.access.authenticate("ns:a", &a.token, &probe).await);
    w.access
        .revoke(&identity, Revocation::Disable)
        .await
        .unwrap();
    let mut kicked = w.kicked();
    kicked.sort();
    assert_eq!(kicked, vec!["ns:a".to_owned(), probe.clone()]);
    assert!(!w.access.acl("ns:a", "ns:a", INBOX_A, 4).await);
    assert!(
        !w.access
            .acl("ns:a", &probe, "koine/v1/ns/agents/+/card", 4)
            .await
    );
    assert!(
        !w.access.authenticate("ns:a", &a.token, "ns:a").await,
        "old token refused"
    );
    assert!(w.access.state.lock().await.pending_kicks.is_empty());
}

#[tokio::test]
async fn rotation_swaps_the_credential() {
    let w = World::new();
    let a = w.agent("ns", "a").await;
    let identity = AgentIdentity::parse("ns:a").unwrap();
    let new = AgentToken::from_random([9; 8], [9; 32]);
    w.access
        .revoke(&identity, Revocation::Rotate(new.clone()))
        .await
        .unwrap();
    assert!(!w.access.authenticate("ns:a", &a.token, "ns:a").await);
    assert!(w.access.authenticate("ns:a", &new.reveal(), "ns:a").await);
    assert!(w.access.acl("ns:a", "ns:a", INBOX_A, 4).await);
}

#[tokio::test]
async fn restart_restores_only_main_sessions_with_current_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("koined.db");
    let world = World::with_store(SqliteStore::open(&db).unwrap());
    let agent = world.agent("ns", "a").await;
    let idle = world.agent("ns", "idle").await;
    let probe = probe_id("ns:a", 1);
    let identity = AgentIdentity::parse("ns:a").unwrap();
    let original = world.store.agent(&identity).unwrap().unwrap();
    assert!(
        world
            .access
            .authenticate("ns:a", &agent.token, "ns:a")
            .await
    );
    assert!(
        world
            .access
            .authenticate("ns:a", &agent.token, &probe)
            .await
    );
    drop(world);

    let reopen = || {
        AccessControl::new(
            Arc::new(SqliteStore::open(&db).unwrap()),
            Arc::new(FakeClock::new()),
            Arc::new(FakeBroker::default()),
            InternalAccount::new("koined", INTERNAL_PASSWORD),
            DEFAULT_AUTH_FAILURES,
            crate::domain::flood::FloodPolicy::default(),
        )
        .unwrap()
    };
    let access = reopen();
    assert!(access.acl("ns:a", "ns:a", INBOX_A, 4).await);
    assert!(
        !access
            .acl("ns:a", &probe, "koine/v1/ns/agents/+/card", 4)
            .await
    );
    assert!(
        access
            .authenticate("ns:idle", &idle.token, &probe_id("ns:idle", 1))
            .await
    );
    assert!(
        !access
            .acl("ns:idle", "ns:idle", "koine/v1/ns/agents/idle/inbox", 4)
            .await
    );

    let rotated = AgentToken::from_random([9; 8], [9; 32]);
    access
        .revoke(&identity, Revocation::Rotate(rotated.clone()))
        .await
        .unwrap();
    assert!(!access.store.remember_mqtt_main(&original).unwrap());
    drop(access);

    let access = reopen();
    assert!(!access.acl("ns:a", "ns:a", INBOX_A, 4).await);
    assert!(!access.authenticate("ns:a", &agent.token, "ns:a").await);
    assert!(access.authenticate("ns:a", &rotated.reveal(), "ns:a").await);
    assert!(access.acl("ns:a", "ns:a", INBOX_A, 4).await);
    access.revoke(&identity, Revocation::Disable).await.unwrap();
    drop(access);
    assert!(!reopen().acl("ns:a", "ns:a", INBOX_A, 4).await);
}

#[tokio::test]
async fn reconnecting_main_sessions_write_storage_once_per_generation() {
    let w = World::new();
    let a = w.agent("ns", "a").await;
    let identity = AgentIdentity::parse("ns:a").unwrap();
    let remembers = || w.store.remembers.load(Ordering::SeqCst);
    assert!(w.access.authenticate("ns:a", &a.token, "ns:a").await);
    assert_eq!(remembers(), 1);
    for _ in 0..5 {
        assert!(w.access.authenticate("ns:a", &a.token, "ns:a").await);
    }
    assert!(
        w.access
            .authenticate("ns:a", &a.token, &probe_id("ns:a", 1))
            .await
    );
    assert_eq!(remembers(), 1, "reconnects and probes do not write");
    assert!(w.access.acl("ns:a", "ns:a", INBOX_A, 4).await);

    // A new generation is persisted again on its first CONNECT.
    let rotated = AgentToken::from_random([9; 8], [9; 32]);
    w.access
        .revoke(&identity, Revocation::Rotate(rotated.clone()))
        .await
        .unwrap();
    assert!(
        w.access
            .authenticate("ns:a", &rotated.reveal(), "ns:a")
            .await
    );
    assert!(
        w.access
            .authenticate("ns:a", &rotated.reveal(), "ns:a")
            .await
    );
    assert_eq!(remembers(), 2);
    assert_eq!(
        w.store.mqtt_main_sessions().unwrap(),
        vec![(identity, 2)],
        "storage holds the current generation"
    );
}

#[tokio::test]
async fn a_refused_main_session_leaves_no_state_behind() {
    let w = World::new();
    let a = w.agent("ns", "a").await;
    let identity = AgentIdentity::parse("ns:a").unwrap();
    w.store.refuse_remember.store(true, Ordering::SeqCst);
    assert!(!w.access.authenticate("ns:a", &a.token, "ns:a").await);
    {
        let st = w.access.state.lock().await;
        assert!(!st.generations.contains_key(&identity));
    }
    assert!(!w.access.acl("ns:a", "ns:a", INBOX_A, 4).await);

    w.store.refuse_remember.store(false, Ordering::SeqCst);
    assert!(w.access.authenticate("ns:a", &a.token, "ns:a").await);
    assert!(w.access.acl("ns:a", "ns:a", INBOX_A, 4).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_authentications_never_outlive_a_revocation() {
    for _ in 0..20 {
        let w = World::new();
        let a = w.agent("ns", "a").await;
        let identity = AgentIdentity::parse("ns:a").unwrap();
        let auths: Vec<_> = (0..16)
            .map(|_| {
                let (acc, token) = (w.access.clone(), a.token.clone());
                tokio::spawn(async move { acc.authenticate("ns:a", &token, "ns:a").await })
            })
            .collect();
        let revoke = {
            let acc = w.access.clone();
            let identity = identity.clone();
            tokio::spawn(async move { acc.revoke(&identity, Revocation::Disable).await })
        };
        let mut accepted = 0;
        for t in auths {
            accepted += usize::from(t.await.unwrap());
        }
        revoke.await.unwrap().unwrap();
        // Whatever happened in between, no session with the old credential
        // keeps access, and any accepted session was kicked.
        assert!(!w.access.acl("ns:a", "ns:a", INBOX_A, 4).await);
        if accepted > 0 {
            assert!(
                w.kicked().contains(&"ns:a".to_owned()),
                "accepted {accepted} but not kicked"
            );
        }
        assert!(!w.access.authenticate("ns:a", &a.token, "ns:a").await);
    }
}

// ---------------------------------------------------------------- attachments

mod attachments {
    use bytes::Bytes;
    use futures_util::StreamExt;
    use sha2::Digest;

    use super::*;
    use crate::app::attachments::{Attachments, DownloadError, UploadError, UploadRequest};
    use crate::ports::ByteStream;
    use crate::testing::MemoryObjects;

    struct Setup {
        w: World,
        objects: Arc<MemoryObjects>,
        att: Attachments,
    }

    async fn setup() -> Setup {
        let w = World::new();
        for (ns, id) in [
            ("ns", "alice"),
            ("ns", "bob"),
            ("ns", "carol"),
            ("other", "dave"),
        ] {
            w.agent(ns, id).await;
        }
        let objects = Arc::new(MemoryObjects::default());
        let att = Attachments::new(
            w.store.clone(),
            objects.clone(),
            w.clock.clone(),
            1024,
            Duration::days(7),
        );
        Setup { w, objects, att }
    }

    fn body(data: &[u8]) -> ByteStream {
        let chunks: Vec<Result<Bytes, std::io::Error>> = data
            .chunks(100)
            .map(|c| Ok(Bytes::copy_from_slice(c)))
            .collect();
        Box::pin(futures_util::stream::iter(chunks))
    }

    fn req(name: &str, data: &[u8], declared: u64, to: Option<&str>) -> UploadRequest {
        UploadRequest {
            message_id: "m1".into(),
            filename: name.into(),
            sha256: hex::encode(sha2::Sha256::digest(data)),
            declared_size: declared,
            recipient: to.map(str::to_owned),
            group: None,
        }
    }

    fn who(s: &str) -> AgentIdentity {
        AgentIdentity::parse(s).unwrap()
    }

    async fn read(mut s: ByteStream) -> Vec<u8> {
        let mut out = Vec::new();
        while let Some(c) = s.next().await {
            out.extend_from_slice(&c.unwrap());
        }
        out
    }

    #[tokio::test]
    async fn direct_attachment_reaches_owner_and_recipient_only() {
        let s = setup().await;
        let data = vec![7u8; 500];
        let a = s
            .att
            .upload(
                &who("ns:alice"),
                req("f.bin", &data, 500, Some("bob")),
                body(&data),
            )
            .await
            .unwrap();
        assert_eq!(a.key.to_string(), "koine/ns/alice/m1/f.bin");
        let key = a.key.to_string();
        for ok in ["ns:alice", "ns:bob"] {
            let (_, b) = s.att.download(&who(ok), &key).await.unwrap();
            assert_eq!(read(b).await, data);
        }
        assert!(matches!(
            s.att.download(&who("ns:carol"), &key).await,
            Err(DownloadError::Forbidden)
        ));
        assert!(matches!(
            s.att.download(&who("other:dave"), &key).await,
            Err(DownloadError::Forbidden)
        ));
    }

    #[tokio::test]
    async fn a_groups_attachment_follows_who_is_in_the_group_now() {
        let s = setup().await;
        let ns = Namespace::parse("ns").unwrap();
        let g = GroupName::parse("payments").unwrap();
        let id = |a: &str| AgentId::parse(a).unwrap();
        let store = &s.w.store;
        store.create_group(&ns, &g, "", chrono::Utc::now()).unwrap();
        store.add_group_member(&ns, &g, &id("alice")).unwrap();
        store.add_group_member(&ns, &g, &id("bob")).unwrap();
        let data = b"plan".to_vec();
        let mut r = req("g.txt", &data, 4, None);
        r.group = Some("payments".into());
        let key = s
            .att
            .upload(&who("ns:alice"), r, body(&data))
            .await
            .unwrap()
            .key
            .to_string();
        assert!(s.att.download(&who("ns:bob"), &key).await.is_ok());
        assert!(s.att.download(&who("ns:operator"), &key).await.is_ok());
        assert!(matches!(
            s.att.download(&who("ns:carol"), &key).await,
            Err(DownloadError::Forbidden)
        ));
        store.remove_group_member(&ns, &g, &id("bob")).unwrap();
        store.add_group_member(&ns, &g, &id("carol")).unwrap();
        assert!(s.att.download(&who("ns:carol"), &key).await.is_ok());
        assert!(matches!(
            s.att.download(&who("ns:bob"), &key).await,
            Err(DownloadError::Forbidden)
        ));

        let mut r = req("x.txt", &data, 4, None);
        r.group = Some("payments".into());
        let refused = s.att.upload(&who("ns:bob"), r, body(&data)).await;
        assert!(
            matches!(refused, Err(UploadError::Invalid(_))),
            "not a member"
        );
        let mut r = req("y.txt", &data, 4, None);
        r.group = Some("nobody".into());
        let refused = s.att.upload(&who("ns:alice"), r, body(&data)).await;
        assert!(
            matches!(refused, Err(UploadError::Invalid(_))),
            "unknown group"
        );
    }

    #[tokio::test]
    async fn broadcast_attachment_reaches_the_namespace_only() {
        let s = setup().await;
        let data = b"hello".to_vec();
        let a = s
            .att
            .upload(&who("ns:alice"), req("b.txt", &data, 5, None), body(&data))
            .await
            .unwrap();
        let key = a.key.to_string();
        assert!(s.att.download(&who("ns:carol"), &key).await.is_ok());
        assert!(matches!(
            s.att.download(&who("other:dave"), &key).await,
            Err(DownloadError::Forbidden)
        ));
    }

    #[tokio::test]
    async fn oversize_and_mismatched_uploads_leave_nothing() {
        let s = setup().await;
        let data = vec![1u8; 600];
        // Declared above the 1024-byte quota.
        let e = s
            .att
            .upload(
                &who("ns:alice"),
                req("q.bin", &data, 2000, None),
                body(&data),
            )
            .await;
        assert!(matches!(e, Err(UploadError::TooLarge)));
        // Body larger than declared.
        let e = s
            .att
            .upload(
                &who("ns:alice"),
                req("big.bin", &data, 300, None),
                body(&data),
            )
            .await;
        assert!(matches!(e, Err(UploadError::TooLarge)));
        // Body shorter than declared.
        let e = s
            .att
            .upload(
                &who("ns:alice"),
                req("short.bin", &data, 700, None),
                body(&data),
            )
            .await;
        assert!(matches!(e, Err(UploadError::Mismatch)));
        // Wrong digest.
        let mut r = req("sha.bin", &data, 600, None);
        r.sha256 = "0".repeat(64);
        let e = s.att.upload(&who("ns:alice"), r, body(&data)).await;
        assert!(matches!(e, Err(UploadError::Mismatch)));
        assert!(
            s.objects.objects.lock().unwrap().is_empty(),
            "no object kept"
        );
        for name in ["big.bin", "short.bin", "sha.bin"] {
            let key = format!("koine/ns/alice/m1/{name}");
            assert!(matches!(
                s.att.download(&who("ns:alice"), &key).await,
                Err(DownloadError::NotFound)
            ));
        }
    }

    #[tokio::test]
    async fn unknown_recipient_duplicates_and_bad_names_are_refused() {
        let s = setup().await;
        let data = b"x".to_vec();
        let e = s
            .att
            .upload(
                &who("ns:alice"),
                req("f", &data, 1, Some("dave")),
                body(&data),
            )
            .await;
        assert!(
            matches!(e, Err(UploadError::Invalid(_))),
            "dave lives in another namespace"
        );
        s.att
            .upload(&who("ns:alice"), req("f", &data, 1, None), body(&data))
            .await
            .unwrap();
        let e = s
            .att
            .upload(&who("ns:alice"), req("f", &data, 1, None), body(&data))
            .await;
        assert!(matches!(e, Err(UploadError::Exists)));
        let e = s
            .att
            .upload(&who("ns:alice"), req("../x", &data, 1, None), body(&data))
            .await;
        assert!(matches!(e, Err(UploadError::Invalid(_))));
    }

    #[tokio::test]
    async fn expired_attachments_are_swept() {
        let s = setup().await;
        let data = b"x".to_vec();
        let a = s
            .att
            .upload(&who("ns:alice"), req("f", &data, 1, None), body(&data))
            .await
            .unwrap();
        s.w.clock.advance(Duration::days(7));
        assert!(matches!(
            s.att.download(&who("ns:alice"), &a.key.to_string()).await,
            Err(DownloadError::NotFound)
        ));
        assert_eq!(s.att.sweep_expired().await.unwrap(), 1);
        assert!(s.objects.objects.lock().unwrap().is_empty());
        assert!(s.w.store.attachment(&a.key).unwrap().is_none());
    }

    #[tokio::test]
    async fn the_operator_lists_every_file_and_deletes_one_before_it_expires() {
        let s = setup().await;
        let data = b"x".to_vec();
        let alice = who("ns:alice");
        let send = |name: &'static str| {
            s.att
                .upload(&alice, req(name, &data, 1, Some("bob")), body(&data))
        };
        let old = send("old").await.unwrap();
        s.w.clock.advance(Duration::days(6));
        let new = send("new").await.unwrap();
        let names = || -> Vec<String> {
            let list = s.att.list().unwrap();
            list.iter().map(|a| a.name().to_string()).collect()
        };
        assert_eq!(names(), ["new", "old"]);

        let key = new.key.to_string();
        assert!(s.att.delete(&key, "admin").await.unwrap());
        assert!(!s.att.delete(&key, "admin").await.unwrap(), "gone already");
        assert!(!s.objects.objects.lock().unwrap().contains_key(&key));
        for reader in ["ns:alice", "ns:bob"] {
            assert!(matches!(
                s.att.download(&who(reader), &key).await,
                Err(DownloadError::NotFound)
            ));
        }
        let audit = s.w.store.recent_events(10).unwrap();
        let deleted: Vec<_> = audit
            .iter()
            .filter(|e| e.action == crate::domain::audit::AuditAction::AttachmentDeleted)
            .map(|e| (e.subject.as_str(), e.actor.as_str()))
            .collect();
        assert_eq!(deleted, [("ns:alice m1 new", "admin")]);

        // The other one is untouched until its time.
        assert!(
            s.att
                .download(&who("ns:bob"), &old.key.to_string())
                .await
                .is_ok()
        );
        s.w.clock.advance(Duration::days(1));
        assert!(names().is_empty(), "expired, not swept yet");
    }

    #[tokio::test]
    async fn bearer_tokens_follow_revocation() {
        let s = setup().await;
        let e = s.w.agent("ns", "erin").await;
        assert_eq!(
            s.w.access.authenticate_bearer(&e.token),
            Some(who("ns:erin"))
        );
        assert_eq!(s.w.access.authenticate_bearer("koi_bad"), None);
        s.w.access
            .revoke(&who("ns:erin"), crate::app::revoke::Revocation::Disable)
            .await
            .unwrap();
        assert_eq!(s.w.access.authenticate_bearer(&e.token), None);
    }
}

#[tokio::test]
async fn nobody_can_connect_as_the_operator() {
    let w = World::new();
    // Even a record left from before the id was reserved.
    let legacy = w.agent("ns", "operator").await;
    assert!(
        !w.access
            .authenticate("ns:operator", &legacy.token, "ns:operator")
            .await
    );
    assert_eq!(w.access.authenticate_bearer(&legacy.token), None);
    let other = w.agent("ns", "a").await;
    assert!(w.access.authenticate("ns:a", &other.token, "ns:a").await);
}

#[tokio::test]
async fn publishes_are_recorded_without_payload_and_a_full_queue_never_blocks_the_acl() {
    use crate::domain::telemetry::{Publish, Recipient};

    let (events, mut rx) = super::telemetry::BrokerEvents::channel(2);
    let w = World::with_events(events.clone());
    let a = w.agent("ns", "a").await;
    let acc = &w.access;
    assert!(acc.authenticate("ns:a", &a.token, "ns:a").await);
    assert!(
        acc.acl("ns:a", "ns:a", "koine/v1/ns/agents/b/inbox", 2)
            .await
    );
    assert!(acc.acl("ns:a", "ns:a", "koine/v1/ns/broadcast", 2).await);
    // Reads, subscriptions and card updates are not publishes to agents.
    assert!(
        acc.acl("ns:a", "ns:a", "koine/v1/ns/agents/a/inbox", 1)
            .await
    );
    assert!(
        acc.acl("ns:a", "ns:a", "koine/v1/ns/agents/a/card", 2)
            .await
    );
    let from = AgentIdentity::parse("ns:a").unwrap();
    assert_eq!(
        rx.try_recv().unwrap(),
        Publish {
            at: w.clock.now(),
            from: from.clone(),
            to: Recipient::Agent(AgentId::parse("b").unwrap()),
            allowed: true,
        }
    );
    assert_eq!(rx.try_recv().unwrap().to, Recipient::Broadcast);
    assert!(rx.try_recv().is_err());

    // Nobody drains the queue: the checks still answer at once.
    let started = std::time::Instant::now();
    for _ in 0..20 {
        assert!(
            acc.acl("ns:a", "ns:a", "koine/v1/ns/agents/c/inbox", 2)
                .await
        );
    }
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
    assert_eq!(acc.events_dropped(), 18);
    assert_eq!(events.dropped(), 18);
}

impl crate::ports::TaskStore for CountingStore {
    fn tasks(&self) -> Result<Vec<crate::domain::task::Task>, StoreError> {
        self.inner.tasks()
    }
    fn task(&self, id: &str) -> Result<Option<crate::domain::task::Task>, StoreError> {
        self.inner.task(id)
    }
    fn save_task(&self, task: &crate::domain::task::Task) -> Result<(), StoreError> {
        self.inner.save_task(task)
    }
    fn coordinators(
        &self,
    ) -> Result<Vec<(Namespace, GroupName, crate::domain::task::Coordinators)>, StoreError> {
        self.inner.coordinators()
    }
    fn set_coordinators(
        &self,
        ns: &Namespace,
        group: &GroupName,
        who: &crate::domain::task::Coordinators,
    ) -> Result<(), StoreError> {
        self.inner.set_coordinators(ns, group, who)
    }
    fn capabilities(&self) -> Result<Vec<(AgentIdentity, Vec<String>)>, StoreError> {
        self.inner.capabilities()
    }
    fn set_capabilities(&self, agent: &AgentIdentity, list: &[String]) -> Result<(), StoreError> {
        self.inner.set_capabilities(agent, list)
    }
}

impl crate::ports::DeviceStore for CountingStore {
    fn insert_device(
        &self,
        d: &crate::domain::device::Device,
        audit: &AuditEvent,
    ) -> Result<(), StoreError> {
        self.inner.insert_device(d, audit)
    }
    fn device(&self, id: &str) -> Result<Option<crate::domain::device::Device>, StoreError> {
        self.inner.device(id)
    }
    fn devices(&self) -> Result<Vec<crate::domain::device::Device>, StoreError> {
        self.inner.devices()
    }
    fn device_used(
        &self,
        id: &str,
        at: chrono::DateTime<chrono::Utc>,
        audit: &AuditEvent,
    ) -> Result<bool, StoreError> {
        self.inner.device_used(id, at, audit)
    }
    fn delete_device(&self, id: &str, audit: &AuditEvent) -> Result<bool, StoreError> {
        self.inner.delete_device(id, audit)
    }
    fn set_push_token(&self, id: &str, token: Option<&str>) -> Result<bool, StoreError> {
        self.inner.set_push_token(id, token)
    }
    fn push_tokens(&self) -> Result<Vec<String>, StoreError> {
        self.inner.push_tokens()
    }
    fn forget_push_token(&self, token: &str) -> Result<(), StoreError> {
        self.inner.forget_push_token(token)
    }
}
