//! Roles, and what agents propose about roles and working groups. An agent
//! only asks: the operator decides from the panel or the app, seeing the
//! whole text, and until then nothing changes.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use koine_protocol::{AgentIdentity, Group, Namespace};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use super::live::LiveCards;
use super::operator::{GroupChange, Operator};
use crate::domain::audit::{AuditAction, AuditEvent};
use crate::domain::proposal::{
    self, Before, Change, Item, MAX_NOTE, MAX_OPEN, MAX_PER_HOUR, MAX_REASON, MAX_ROLE, Proposal,
    ProposalError, Role, State,
};
use crate::ports::{Clock, ProposalStore, Store, StoreError};

/// Who closes proposals nobody decided, in the audit trail.
const KOINED: &str = "koined";
/// Decided proposals listed with the open ones.
const RECENT: usize = 20;

/// Why an operation failed.
#[derive(Debug, thiserror::Error)]
pub enum ProposalsError {
    /// Refused by the rules (`400`, `404`, `409`, `429`).
    #[error(transparent)]
    Rule(#[from] ProposalError),
    /// Storage failed or refused (`404`, `409`, `500`).
    #[error(transparent)]
    Store(#[from] StoreError),
}

type Result<T> = std::result::Result<T, ProposalsError>;

/// Roles and proposals.
pub struct Proposals {
    store: Arc<dyn Store>,
    proposals: Arc<dyn ProposalStore>,
    clock: Arc<dyn Clock>,
    live: Arc<LiveCards>,
    operator: Arc<Operator>,
    changes: broadcast::Sender<()>,
    /// One proposal at a time, so the limits hold.
    proposing: Mutex<()>,
}

/// An approved proposal, to tell those it concerns once it is published.
pub struct Applied {
    proposal: Proposal,
    changes: Vec<Change>,
    /// The groups as they were.
    groups: Vec<(Namespace, Group)>,
    /// The roles as they were.
    roles: Vec<Role>,
}

fn quoted(text: &str) -> String {
    if text.is_empty() {
        "(empty)".to_owned()
    } else {
        format!("\"\"\"\n{text}\n\"\"\"")
    }
}

/// A change in words, with its text whole.
fn in_words(change: &Change) -> String {
    match change {
        Change::CreateGroup {
            group,
            description,
            members,
        } => format!(
            "New group `{group}`, with members: {}. Description: {}",
            if members.is_empty() {
                "none".to_owned()
            } else {
                members.join(", ")
            },
            quoted(description)
        ),
        Change::RenameGroup { group, shown_name } if shown_name.is_empty() => {
            format!("Group `{group}` is shown by its own name")
        }
        Change::RenameGroup { group, shown_name } => {
            format!("Group `{group}` is shown as \"{shown_name}\"")
        }
        Change::DeleteGroup { group } => format!("Group `{group}` is deleted"),
        Change::DescribeGroup { group, description } => {
            format!("Description of group `{group}`: {}", quoted(description))
        }
        Change::AddMembers { group, members } => {
            format!("Added to group `{group}`: {}", members.join(", "))
        }
        Change::RemoveMembers { group, members } => {
            format!("Removed from group `{group}`: {}", members.join(", "))
        }
        Change::SetRole { agent, role } => format!("Role of `{agent}`: {}", quoted(role)),
        Change::AddNorm { group, text } => format!("New norm of `{group}`: {text}"),
        Change::RewordNorm { group, norm, text } => {
            format!("Norm {norm} of `{group}` now says: {text}")
        }
        Change::RemoveNorm { group, norm } => format!("Norm {norm} of `{group}` is deleted"),
    }
}

impl Proposals {
    /// Roles and proposals kept in `proposals`, told through `operator`.
    pub fn new(
        store: Arc<dyn Store>,
        proposals: Arc<dyn ProposalStore>,
        clock: Arc<dyn Clock>,
        live: Arc<LiveCards>,
        operator: Arc<Operator>,
    ) -> Self {
        Self {
            store,
            proposals,
            clock,
            live,
            operator,
            changes: broadcast::channel(16).0,
            proposing: Mutex::default(),
        }
    }

    /// A tick after each change.
    pub fn follow(&self) -> broadcast::Receiver<()> {
        self.changes.subscribe()
    }

    fn changed(&self) {
        // No receivers is fine: nobody is looking.
        let _ = self.changes.send(());
    }

    fn event(&self, action: AuditAction, subject: String, by: &str) -> AuditEvent {
        AuditEvent::new(self.clock.now(), action, subject, by)
    }

    /// Closes the proposals past their time and those of disabled agents,
    /// which may no longer speak.
    pub fn sweep(&self) -> Result<()> {
        let now = self.clock.now();
        let open: Vec<Proposal> = self
            .proposals
            .proposals()?
            .into_iter()
            .filter(|p| p.state == State::Open)
            .collect();
        if open.is_empty() {
            return Ok(());
        }
        let enabled = self.enabled()?;
        let mut closed = false;
        for p in open {
            let state = if !enabled.contains(&p.agent) {
                State::Withdrawn
            } else if p.expires_at <= now {
                State::Expired
            } else {
                continue;
            };
            let audit = self.event(
                AuditAction::ProposalClosed,
                format!("{} {}", p.id, state.as_str()),
                KOINED,
            );
            closed |= self
                .proposals
                .close_proposal(&p.id, state, None, None, &audit)?
                .is_some();
        }
        if closed {
            self.changed();
        }
        Ok(())
    }

    fn enabled(&self) -> Result<Vec<AgentIdentity>> {
        Ok(self
            .store
            .list_agents()?
            .into_iter()
            .filter(|a| a.enabled)
            .map(|a| a.identity)
            .collect())
    }

    fn all(&self) -> Result<Vec<Proposal>> {
        self.sweep()?;
        Ok(self.proposals.proposals()?)
    }

    /// The proposals that wait for a decision.
    pub fn open(&self) -> Result<Vec<Proposal>> {
        let mut all = self.all()?;
        all.retain(|p| p.state == State::Open);
        Ok(all)
    }

    fn find(&self, id: &str) -> Result<Proposal> {
        self.all()?
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| ProposalError::NotFound(id.to_owned()).into())
    }

    // ----- agents -----

    /// Puts names as `list_agents` and `list_groups` show them (aliases
    /// too) into ids and group names of `ns`.
    fn resolve(&self, ns: &Namespace, changes: &[Change]) -> Result<Vec<Change>> {
        let known: Vec<AgentIdentity> = self
            .store
            .list_agents()?
            .into_iter()
            .map(|a| a.identity)
            .filter(|a| a.namespace() == ns)
            .collect();
        let cards = self.live.snapshot();
        let groups = self.store.groups()?;
        let agent = |name: &str| -> std::result::Result<String, ProposalError> {
            let name = name.trim();
            if known.iter().any(|a| a.agent_id().as_str() == name) {
                return Ok(name.to_owned());
            }
            let named: Vec<String> = cards
                .iter()
                .filter(|c| &c.namespace == ns && c.effective_alias().as_str() == name)
                .filter(|c| known.iter().any(|a| a.agent_id() == &c.id))
                .map(|c| c.id.to_string())
                .collect();
            match named.as_slice() {
                [one] => Ok(one.clone()),
                [] => Err(ProposalError::Invalid(format!(
                    "no agent `{name}` in this namespace; list_agents shows them"
                ))),
                _ => Err(ProposalError::Invalid(format!(
                    "several agents share the alias `{name}`; use the id"
                ))),
            }
        };
        let many = |list: &[String]| {
            list.iter()
                .map(|m| agent(m))
                .collect::<std::result::Result<Vec<String>, ProposalError>>()
        };
        let group = |name: &str| -> String {
            let key = koine_protocol::group::alias_key(name);
            let mine = || groups.iter().filter(|(n, _)| n == ns).map(|(_, g)| g);
            mine()
                .find(|g| g.name.as_str() == key)
                .or_else(|| {
                    mine().find(|g| {
                        g.alias
                            .as_deref()
                            .is_some_and(|a| koine_protocol::group::alias_key(a) == key)
                    })
                })
                .map_or_else(|| name.to_owned(), |g| g.name.to_string())
        };
        changes
            .iter()
            .cloned()
            .map(|mut c| {
                match &mut c {
                    Change::CreateGroup { members, .. } => *members = many(members)?,
                    Change::AddMembers { group: g, members }
                    | Change::RemoveMembers { group: g, members } => {
                        *members = many(members)?;
                        *g = group(g);
                    }
                    Change::RenameGroup { group: g, .. }
                    | Change::DescribeGroup { group: g, .. }
                    | Change::DeleteGroup { group: g }
                    | Change::AddNorm { group: g, .. }
                    | Change::RewordNorm { group: g, .. }
                    | Change::RemoveNorm { group: g, .. } => *g = group(g),
                    Change::SetRole { agent: a, .. } => *a = agent(a)?,
                }
                Ok(c)
            })
            .collect()
    }

    /// Refuses a change to norms by an agent that has not read them as they
    /// are (`read` is the version it did), or that the group cannot take.
    /// The refusal has them.
    fn norms_read(
        &self,
        ns: &Namespace,
        change: &Change,
        before: &Before,
        read: Option<u64>,
    ) -> Result<()> {
        let Some(name) = change.group().filter(|_| change.is_norm()) else {
            return Ok(());
        };
        let groups = self.store.groups()?;
        let Some((_, group)) = groups
            .iter()
            .find(|(n, g)| n == ns && g.name.as_str() == name)
        else {
            return Ok(());
        };
        let why = match &before.problem {
            Some(problem) => problem.clone(),
            None if read == Some(group.norms) => return Ok(()),
            None => format!("read the norms of {name} before you propose about them"),
        };
        let now: String = self
            .proposals
            .norms()?
            .iter()
            .filter(|n| &n.namespace == ns && n.group == name)
            .map(|n| format!("\n- {}: {}", n.id, n.text))
            .collect();
        Err(ProposalError::Conflict(format!(
            "{why}. These are its norms now (norms_version {}):{}",
            group.norms,
            if now.is_empty() { " none" } else { &now }
        ))
        .into())
    }

    /// Agent `by` proposes `changes`, with `reason`; `read` has, for each,
    /// the version of the group's norms it read. Returns the proposal and
    /// the ids of its own that it replaces.
    pub fn propose(
        &self,
        by: &AgentIdentity,
        reason: &str,
        changes: &[Change],
        read: &[Option<u64>],
    ) -> Result<(Proposal, Vec<String>)> {
        let _one = self
            .proposing
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let reason = proposal::text("the reason", reason, MAX_REASON)?;
        if reason.is_empty() {
            return Err(ProposalError::Invalid("say why, in `reason`".into()).into());
        }
        let ns = by.namespace();
        let changes = proposal::check_changes(&self.resolve(ns, changes)?)?;
        let befores = self.proposals.befores(ns, &changes)?;
        for (i, (c, b)) in changes.iter().zip(&befores).enumerate() {
            self.norms_read(ns, c, b, read.get(i).copied().flatten())?;
            if let Some(problem) = &b.problem {
                return Err(ProposalError::Invalid(problem.clone()).into());
            }
            proposal::check_length(c, b)?;
            if b.is_already(c) {
                return Err(ProposalError::Invalid(format!(
                    "{} for {}: it is already so",
                    c.kind(),
                    c.subject()
                ))
                .into());
            }
        }
        let all = self.all()?;
        self.not_rejected(ns, &changes, &befores, &all)?;
        let now = self.clock.now();
        let mine: Vec<&Proposal> = all.iter().filter(|p| &p.agent == by).collect();
        let open = || mine.iter().filter(|p| p.state == State::Open);
        if let Some(same) = open().find(|p| p.changes() == changes) {
            return Err(ProposalError::Conflict(format!(
                "you proposed exactly this already: {} waits for the user",
                same.id
            ))
            .into());
        }
        let replaced: Vec<String> = open()
            .filter(|p| p.overlaps(&changes))
            .map(|p| p.id.clone())
            .collect();
        if open().count() - replaced.len() >= MAX_OPEN {
            return Err(ProposalError::TooMany(format!(
                "you have {MAX_OPEN} proposals waiting for the user; withdraw one or wait"
            ))
            .into());
        }
        let hour = now - chrono::Duration::hours(1);
        if mine.iter().filter(|p| p.created_at > hour).count() >= MAX_PER_HOUR {
            return Err(ProposalError::TooMany(format!(
                "at most {MAX_PER_HOUR} proposals an hour; gather what is left in one, later"
            ))
            .into());
        }
        let items = changes
            .into_iter()
            .zip(befores)
            .map(|(change, before)| Item { change, before })
            .collect();
        let new = Proposal::new(proposal::new_id(), by.clone(), reason, items, now);
        let audit = self.event(AuditAction::ProposalCreated, new.summary(), &by.to_string());
        self.proposals.add_proposal(&new, &replaced, &audit)?;
        self.changed();
        Ok((new, replaced))
    }

    /// Refuses a change the user already rejected while what it would
    /// replace is still the same.
    fn not_rejected(
        &self,
        ns: &Namespace,
        changes: &[Change],
        befores: &[Before],
        all: &[Proposal],
    ) -> Result<()> {
        for (c, b) in changes.iter().zip(befores) {
            let said_no = all.iter().rev().find(|p| {
                p.state == State::Rejected
                    && p.namespace() == ns
                    && p.items.iter().any(|i| &i.change == c && &i.before == b)
            });
            if let Some(p) = said_no {
                return Err(ProposalError::Conflict(format!(
                    "the user rejected {} for {} already ({}): {}. Do not propose it again \
                     unless the user asks for it differently",
                    c.kind(),
                    c.subject(),
                    p.id,
                    p.note.as_deref().unwrap_or("no reason given")
                ))
                .into());
            }
        }
        Ok(())
    }

    /// The proposals of agent `by`, latest first.
    pub fn mine(&self, by: &AgentIdentity) -> Result<Value> {
        let list: Vec<Value> = self
            .all()?
            .iter()
            .rev()
            .filter(|p| &p.agent == by)
            .take(RECENT)
            .map(|p| {
                json!({
                    "id": p.id, "state": p.state, "reason": p.reason, "changes": p.changes(),
                    "created_at": p.created_at, "expires_at": p.expires_at,
                    "decided_at": p.decided_at, "user_said": p.note, "approved_instead": p.edited,
                })
            })
            .collect();
        Ok(json!({ "proposals": list }))
    }

    /// Agent `by` takes back its proposal `id`.
    pub fn withdraw(&self, by: &AgentIdentity, id: &str) -> Result<()> {
        let p = self.find(id)?;
        if &p.agent != by {
            // Another's is as good as none.
            return Err(ProposalError::NotFound(id.to_owned()).into());
        }
        let audit = self.event(
            AuditAction::ProposalClosed,
            format!("{id} withdrawn"),
            &by.to_string(),
        );
        self.proposals
            .close_proposal(id, State::Withdrawn, None, None, &audit)?
            .ok_or_else(|| not_open(id))?;
        self.changed();
        Ok(())
    }

    /// The roles of the enabled agents of `ns`, by agent id.
    pub fn roles_of(&self, ns: &Namespace) -> Result<Value> {
        let enabled = self.enabled()?;
        let roles: BTreeMap<String, Value> = self
            .proposals
            .roles()?
            .into_iter()
            .filter(|r| r.agent.namespace() == ns && enabled.contains(&r.agent))
            .map(|r| {
                (
                    r.agent.agent_id().to_string(),
                    json!({ "text": r.text, "updated_at": r.updated_at }),
                )
            })
            .collect();
        Ok(json!({ "roles": roles }))
    }

    // ----- the operator -----

    /// What waits for the operator with what each change replaces, the
    /// latest decided ones and every role.
    pub fn overview(&self) -> Result<Value> {
        let all = self.all()?;
        let groups = self.store.groups()?;
        let open: Vec<Value> = all
            .iter()
            .filter(|p| p.state == State::Open)
            .map(|p| self.shown(p, &groups))
            .collect::<Result<_>>()?;
        let mut decided: Vec<&Proposal> = all
            .iter()
            .filter(|p| matches!(p.state, State::Approved | State::Rejected))
            .collect();
        decided.sort_by_key(|p| std::cmp::Reverse(p.decided_at));
        let decided: Vec<Value> = decided
            .into_iter()
            .take(RECENT)
            .map(|p| {
                json!({
                    "id": p.id, "agent": p.agent.to_string(), "state": p.state, "reason": p.reason,
                    "items": p.items, "edited": p.edited, "note": p.note,
                    "created_at": p.created_at, "decided_at": p.decided_at,
                    "decided_by": p.decided_by,
                })
            })
            .collect();
        let roles: Vec<Value> = self
            .proposals
            .roles()?
            .iter()
            .map(|r| {
                json!({
                    "agent": r.agent.to_string(), "role": r.text,
                    "updated_at": r.updated_at, "updated_by": r.updated_by,
                })
            })
            .collect();
        Ok(json!({ "open": open, "decided": decided, "roles": roles }))
    }

    fn shown(&self, p: &Proposal, groups: &[(Namespace, Group)]) -> Result<Value> {
        let ns = p.namespace();
        let now = self.proposals.befores(ns, &p.changes())?;
        let me = p.agent.agent_id();
        let member = |group: &str| {
            groups
                .iter()
                .any(|(n, g)| n == ns && g.name.as_str() == group && g.has(me))
        };
        let norms = self.proposals.norms()?;
        let items: Vec<Value> = p
            .items
            .iter()
            .zip(&now)
            .map(|(i, n)| {
                // About another agent, or a group the proposer is not in.
                let others = match &i.change {
                    Change::SetRole { agent, .. } => agent != me.as_str(),
                    Change::CreateGroup { members, .. } => members.iter().any(|m| m != me.as_str()),
                    c => c.group().is_some_and(|g| !member(g)),
                };
                let mut v = json!(i);
                v["now"] = json!(n);
                v["others"] = json!(others);
                if i.change.is_norm() {
                    // The group's, to see one that says the same.
                    let all: Vec<Value> = norms
                        .iter()
                        .filter(|n| {
                            &n.namespace == ns && Some(n.group.as_str()) == i.change.group()
                        })
                        .map(|n| json!({ "id": n.id, "text": n.text }))
                        .collect();
                    v["norms"] = json!(all);
                }
                v["out_of_date"] = json!(i.before != *n || n.problem.is_some());
                v
            })
            .collect();
        Ok(json!({
            "id": p.id, "agent": p.agent.to_string(), "state": p.state, "reason": p.reason,
            "items": items, "created_at": p.created_at, "expires_at": p.expires_at,
            "out_of_date": p.out_of_date(&now), "version": proposal::version(&now),
        }))
    }

    /// Administrator `by` approves `id`, or their own version of it
    /// (`edited`), having seen `version` of what it replaces. What is out
    /// of date only goes through edited: decided on the current text.
    pub fn approve(
        &self,
        by: &str,
        id: &str,
        version: &str,
        edited: Option<&[Change]>,
    ) -> Result<Applied> {
        let p = self.find(id)?;
        if p.state != State::Open {
            return Err(not_open(id));
        }
        let ns = p.namespace();
        let now = self.proposals.befores(ns, &p.changes())?;
        let stale = || {
            ProposalsError::Rule(ProposalError::Conflict(
                "what it changes was edited meanwhile; look at it again".into(),
            ))
        };
        if proposal::version(&now) != version {
            return Err(stale());
        }
        let changes = match edited {
            Some(list) => p.edit(list)?,
            None if p.out_of_date(&now) => {
                return Err(ProposalError::Conflict(
                    "it is out of date: edit it against the current text, or reject it".into(),
                )
                .into());
            }
            None => p.changes(),
        };
        if edited.is_some() {
            let refused = self.proposals.befores(ns, &changes)?;
            let mut refused = refused.into_iter().zip(&changes);
            if let Some(why) = refused.find_map(|(b, c)| b.problem.filter(|_| c.is_norm())) {
                return Err(ProposalError::Conflict(why).into());
            }
        }
        let was_edited = changes != p.changes();
        let audit = self.event(
            AuditAction::ProposalApproved,
            format!(
                "{}{}",
                p.summary(),
                if was_edited { " (edited)" } else { "" }
            ),
            by,
        );
        let groups = self.store.groups()?;
        let roles = self.proposals.roles()?;
        let done = self
            .proposals
            .approve_proposal(&p, &changes, &now, &audit)?
            .map_err(|_| stale())?;
        self.changed();
        Ok(Applied {
            proposal: done,
            changes,
            groups,
            roles,
        })
    }

    /// Tells those an approved proposal concerns, once it is published:
    /// the proposer gets one message with everything, the others what is
    /// theirs. Only connected agents: the rest read it when they start.
    pub async fn tell_approved(&self, by: &str, applied: &Applied) {
        let p = &applied.proposal;
        let ns = p.namespace();
        let me = p.agent.agent_id();
        let now = self.store.groups().unwrap_or_default();
        let find = |list: &[(Namespace, Group)], name: &str| {
            list.iter()
                .find(|(n, g)| n == ns && g.name.as_str() == name)
                .map(|(_, g)| g.clone())
        };
        for change in &applied.changes {
            if let Change::SetRole { agent, role } = change {
                let to = AgentIdentity::parse(&format!("{ns}:{agent}"));
                if let Ok(to) = to
                    && to != p.agent
                    && applied
                        .roles
                        .iter()
                        .find(|r| r.agent == to)
                        .map_or("", |r| r.text.as_str())
                        != role
                {
                    self.tell_role(by, &to, role).await;
                }
                continue;
            }
            let Some(name) = change.group() else { continue };
            let (was, is) = (find(&applied.groups, name), find(&now, name));
            let had = |id: &koine_protocol::AgentId| was.as_ref().is_some_and(|g| g.has(id));
            match change {
                Change::DeleteGroup { .. } => {
                    if let Some(g) = &was {
                        self.operator
                            .notify_group_but(by, ns, g, GroupChange::Deleted, Some(me))
                            .await;
                    }
                }
                Change::DescribeGroup { .. } => {
                    if let Some(g) = &is {
                        self.operator
                            .notify_group_but(by, ns, g, GroupChange::Described, Some(me))
                            .await;
                    }
                }
                Change::CreateGroup { .. } | Change::AddMembers { .. } => {
                    let Some(g) = &is else { continue };
                    for m in g.members.iter().filter(|m| !had(m)) {
                        self.operator
                            .notify_group_but(by, ns, g, GroupChange::Added(m), Some(me))
                            .await;
                    }
                }
                Change::RemoveMembers { .. } => {
                    let (Some(was), Some(is)) = (&was, &is) else {
                        continue;
                    };
                    for m in was.members.iter().filter(|m| !is.has(m)) {
                        self.operator
                            .notify_group_but(by, ns, is, GroupChange::Removed(m), Some(me))
                            .await;
                    }
                }
                // Seen in list_groups: not worth a turn. Bridges tell of
                // norms by themselves, without one.
                Change::RenameGroup { .. }
                | Change::SetRole { .. }
                | Change::AddNorm { .. }
                | Change::RewordNorm { .. }
                | Change::RemoveNorm { .. } => {}
            }
        }
        let what: Vec<String> = applied.changes.iter().map(in_words).collect();
        let how = if p.edited.is_some() {
            "with the user's own changes"
        } else {
            "as you wrote it"
        };
        self.tell(
            by,
            &p.agent,
            format!(
                "Your proposal {} was approved, {how}. It applies now:\n\n- {}",
                p.id,
                what.join("\n- ")
            ),
        )
        .await;
    }

    /// Administrator `by` rejects `id`; its agent is told why.
    pub async fn reject(&self, by: &str, id: &str, note: &str) -> Result<()> {
        let note = proposal::text("the reason", note, MAX_NOTE)?;
        let p = self.find(id)?;
        let audit = self.event(AuditAction::ProposalRejected, p.summary(), by);
        self.proposals
            .close_proposal(id, State::Rejected, Some(by), Some(&note), &audit)?
            .ok_or_else(|| not_open(id))?;
        self.changed();
        let why = if note.is_empty() {
            "No reason given.".to_owned()
        } else {
            format!("The user said: {note}")
        };
        self.tell(
            by,
            &p.agent,
            format!(
                "Your proposal {id} was rejected and nothing changed. {why}\n\nDo not propose the \
                 same again."
            ),
        )
        .await;
        Ok(())
    }

    /// Administrator `by` sets the role of `agent` (`<ns>:<id>`), empty for
    /// none; with `notify` the agent is told, if connected.
    pub async fn set_role(&self, by: &str, agent: &str, role: &str, notify: bool) -> Result<()> {
        let agent =
            AgentIdentity::parse(agent).map_err(|e| ProposalError::Invalid(e.to_string()))?;
        let role = proposal::text("the role", role, MAX_ROLE)?;
        let audit = self.event(AuditAction::RoleChanged, agent.to_string(), by);
        if self.proposals.set_role(&agent, &role, &audit)? {
            self.changed();
            if notify {
                self.tell_role(by, &agent, &role).await;
            }
        }
        Ok(())
    }

    async fn tell_role(&self, by: &str, agent: &AgentIdentity, role: &str) {
        let text = if role.is_empty() {
            "Your role was removed: what it said no longer applies.".to_owned()
        } else {
            format!(
                "Your role changed. It replaces the one before and holds until it changes \
                 again:\n\n{}",
                quoted(role)
            )
        };
        self.tell(by, agent, text).await;
    }

    async fn tell(&self, by: &str, agent: &AgentIdentity, text: String) {
        if !self.live.get(agent).is_some_and(|c| c.online) {
            return;
        }
        if let Err(e) = self
            .operator
            .send(by, &agent.to_string(), text, Vec::new())
            .await
        {
            tracing::warn!(%agent, "could not tell the agent: {e}");
        }
    }
}

fn not_open(id: &str) -> ProposalsError {
    ProposalError::Conflict(format!("{id} no longer waits for a decision")).into()
}
