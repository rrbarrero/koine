//! The norms of groups, for the operator, who writes them, and for the
//! agents, which only read them.

use std::collections::BTreeMap;
use std::sync::Arc;

use koine_protocol::{AgentIdentity, Namespace};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use super::proposals::ProposalsError;
use crate::domain::audit::{AuditAction, AuditEvent};
use crate::domain::norm::{MAX_NORM, MAX_PER_GROUP, Norm, Origin, STALE};
use crate::domain::proposal::{self, Change, ProposalError};
use crate::ports::{Clock, NormStore, Store};

/// Longest `source`.
const MAX_SOURCE: usize = 200;

type Result<T> = std::result::Result<T, ProposalsError>;

/// Norms.
pub struct Norms {
    store: Arc<dyn Store>,
    norms: Arc<dyn NormStore>,
    clock: Arc<dyn Clock>,
    changes: broadcast::Sender<()>,
}

fn shown(n: &Norm) -> Value {
    json!({
        "id": n.id, "text": n.text, "created_at": n.created_at,
        "confirmed_at": n.confirmed_at, "confirmed_by": n.confirmed_by,
        "source": n.origin.source, "from_agent": n.origin.agent,
    })
}

impl Norms {
    /// The norms kept in `norms`, of the groups in `store`.
    pub fn new(store: Arc<dyn Store>, norms: Arc<dyn NormStore>, clock: Arc<dyn Clock>) -> Self {
        Self {
            store,
            norms,
            clock,
            changes: broadcast::channel(16).0,
        }
    }

    /// A tick after each change.
    pub fn follow(&self) -> broadcast::Receiver<()> {
        self.changes.subscribe()
    }

    /// Tells the panels to read them again.
    pub fn changed(&self) {
        // No receivers is fine: nobody is looking.
        let _ = self.changes.send(());
    }

    /// The norms of every group of `ns`, with the version to propose on.
    pub fn of(&self, ns: &Namespace) -> Result<Value> {
        let norms = self.norms.norms()?;
        let groups: BTreeMap<String, Value> = self
            .store
            .groups()?
            .into_iter()
            .filter(|(n, _)| n == ns)
            .map(|(_, g)| {
                let name = g.name.to_string();
                let list: Vec<Value> = norms
                    .iter()
                    .filter(|n| &n.namespace == ns && n.group == name)
                    .map(|n| json!({ "id": n.id, "text": n.text, "confirmed_at": n.confirmed_at }))
                    .collect();
                (name, json!({ "norms_version": g.norms, "norms": list }))
            })
            .collect();
        Ok(json!({ "groups": groups }))
    }

    /// Every group with its norms, and those of the open notice: the ones
    /// that nobody had confirmed for a while when it was opened.
    pub fn overview(&self) -> Result<Value> {
        let opened = self.norms.norm_review(self.clock.now())?;
        let norms = self.norms.norms()?;
        let groups: Vec<Value> = self
            .store
            .groups()?
            .into_iter()
            .map(|(ns, g)| {
                let list: Vec<Value> = norms
                    .iter()
                    .filter(|n| n.namespace == ns && n.group == g.name.as_str())
                    .map(shown)
                    .collect();
                json!({ "group": format!("{ns}:{}", g.name), "norms": list })
            })
            .collect();
        let review: Vec<&str> = norms
            .iter()
            .filter(|n| opened.is_some_and(|at| n.confirmed_at + STALE <= at))
            .map(|n| n.id.as_str())
            .collect();
        Ok(json!({
            "groups": groups, "review": review, "max_norms": MAX_PER_GROUP,
            "max_length": MAX_NORM, "stale_days": STALE.num_days(),
        }))
    }

    fn change(
        &self,
        by: &str,
        ns: &Namespace,
        changes: &[Change],
        origin: &Origin,
    ) -> Result<Vec<Norm>> {
        let changes = proposal::check_changes(changes)?;
        // Each change has its own event; this one only gives who and when.
        let audit = AuditEvent::new(self.clock.now(), AuditAction::NormAdded, "", by);
        let new = self
            .norms
            .change_norms(ns, &changes, origin, &audit)?
            .map_err(ProposalError::Conflict)?;
        self.changed();
        Ok(new)
    }

    /// Administrator `by` adds a norm to `group` (`<ns>:<name>`), in the
    /// place of `replaces` if given.
    pub fn add(
        &self,
        by: &str,
        group: &str,
        text: &str,
        replaces: Option<&str>,
        origin: &Origin,
    ) -> Result<Value> {
        let invalid = |why: String| ProposalsError::Rule(ProposalError::Invalid(why));
        let (ns, group) = group
            .split_once(':')
            .ok_or_else(|| invalid("the group is `<namespace>:<name>`".into()))?;
        let ns = Namespace::parse(ns).map_err(|e| invalid(e.to_string()))?;
        if let Some(source) = &origin.source {
            proposal::fits("the source", source, MAX_SOURCE)?;
        }
        if let Some(agent) = &origin.agent {
            AgentIdentity::parse(agent).map_err(|e| invalid(e.to_string()))?;
        }
        let mut changes = vec![Change::AddNorm {
            group: group.to_owned(),
            text: text.to_owned(),
        }];
        if let Some(norm) = replaces {
            changes.push(Change::RemoveNorm {
                group: group.to_owned(),
                norm: norm.to_owned(),
            });
        }
        let new = self.change(by, &ns, &changes, origin)?;
        Ok(new.first().map(shown).unwrap_or_default())
    }

    fn find(&self, id: &str) -> Result<Norm> {
        let found = self.norms.norms()?.into_iter().find(|n| n.id == id);
        Ok(found.ok_or_else(|| ProposalError::GoneNorm(id.to_owned()))?)
    }

    /// Administrator `by` rewrites norm `id`; the words are now theirs.
    pub fn reword(&self, by: &str, id: &str, text: &str) -> Result<()> {
        let n = self.find(id)?;
        let change = Change::RewordNorm {
            group: n.group,
            norm: n.id,
            text: text.to_owned(),
        };
        self.change(by, &n.namespace, &[change], &Origin::default())?;
        Ok(())
    }

    /// Administrator `by` deletes norm `id`.
    pub fn remove(&self, by: &str, id: &str) -> Result<()> {
        let n = self.find(id)?;
        let change = Change::RemoveNorm {
            group: n.group,
            norm: n.id,
        };
        self.change(by, &n.namespace, &[change], &Origin::default())?;
        Ok(())
    }

    /// Administrator `by` keeps the norms of `seen` (id and text), having
    /// read them: refused if any says something else by now.
    pub fn confirm(&self, by: &str, seen: &[(String, String)]) -> Result<()> {
        if seen.is_empty() {
            return Err(ProposalError::Invalid("say which norms to keep".into()).into());
        }
        let ids: Vec<&str> = seen.iter().map(|(id, _)| id.as_str()).collect();
        let audit = AuditEvent::new(
            self.clock.now(),
            AuditAction::NormsConfirmed,
            ids.join(", "),
            by,
        );
        if !self.norms.confirm_norms(seen, &audit)? {
            return Err(ProposalError::Conflict(
                "one of them changed meanwhile; look at them again".into(),
            )
            .into());
        }
        self.changed();
        Ok(())
    }
}
