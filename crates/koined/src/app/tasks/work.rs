//! Work between agents: where each owner's worktree is, the work handed
//! over as git bundles in the group's attachments, and the integration
//! push. The bridges run git; koined checks what they report against its
//! own records (the attachment's digest, who uploaded it, the branches).

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex as SyncMutex;
use std::time::{Duration as StdDuration, Instant};

use chrono::Duration;
use koine_protocol::{AgentIdentity, AttachmentKey, MessageId};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{Result, Tasks, TasksError, World, forbidden};
use crate::app::attachments::DEFAULT_TTL;
use crate::app::telemetry::Window;
use crate::domain::audit::AuditAction;
use crate::domain::task::{
    self, Bundle, BundleInput, Task, TaskError, TaskState, Workspace, WorkspaceInput,
};

/// Bundles that expire sooner than this are renewed while their task is
/// open.
pub const RENEW_BEFORE: Duration = Duration::days(2);

/// How long the accounts read from telemetry are reused.
const ACCOUNTS_TTL: StdDuration = StdDuration::from_secs(60);

/// The client account each agent last reported (an HMAC, never the
/// account), for telling the coordinator which members share quota.
pub trait Accounts: Send + Sync {
    /// The account key of each agent that reported one lately.
    fn accounts(&self) -> HashMap<AgentIdentity, String>;
}

impl Accounts for crate::app::telemetry::Telemetry {
    fn accounts(&self) -> HashMap<AgentIdentity, String> {
        self.latest_accounts(Window::Day).unwrap_or_else(|e| {
            tracing::warn!("cannot read client accounts: {e}");
            HashMap::new()
        })
    }
}

/// [`Accounts`] read at most once a minute.
pub struct CachedAccounts {
    source: std::sync::Arc<dyn Accounts>,
    cache: SyncMutex<Option<(Instant, HashMap<AgentIdentity, String>)>>,
}

impl CachedAccounts {
    /// Reads `source` at most once a minute.
    pub fn new(source: std::sync::Arc<dyn Accounts>) -> Self {
        Self {
            source,
            cache: SyncMutex::new(None),
        }
    }

    pub(super) fn get(&self) -> HashMap<AgentIdentity, String> {
        let mut cache = self.cache.lock().expect("accounts cache");
        if let Some((at, accounts)) = cache.as_ref()
            && at.elapsed() < ACCOUNTS_TTL
        {
            return accounts.clone();
        }
        let accounts = self.source.accounts();
        *cache = Some((Instant::now(), accounts.clone()));
        accounts
    }
}

/// Names the accounts of `members` for task `task`: "account A", "account
/// B", … in an order that depends on the task, so the names say nothing
/// across tasks.
pub fn account_aliases<'a>(
    task: &str,
    accounts: impl IntoIterator<Item = &'a String>,
) -> BTreeMap<String, String> {
    let mut keyed: Vec<([u8; 32], &String)> = accounts
        .into_iter()
        .map(|a| {
            let mut h = Sha256::new();
            h.update(task.as_bytes());
            h.update([0]);
            h.update(a.as_bytes());
            (h.finalize().into(), a)
        })
        .collect();
    keyed.sort();
    keyed.dedup_by(|x, y| x.1 == y.1);
    keyed
        .into_iter()
        .enumerate()
        .map(|(i, (_, a))| (a.clone(), format!("account {}", letters(i))))
        .collect()
}

/// A, B, …, Z, AA, AB, …
fn letters(mut i: usize) -> String {
    let mut out = Vec::new();
    loop {
        out.push(b'A' + (i % 26) as u8);
        if i < 26 {
            break;
        }
        i = i / 26 - 1;
    }
    out.reverse();
    String::from_utf8(out).expect("ascii")
}

impl Tasks {
    /// The worktree `caller` reports for subtask `number` of `task`:
    /// valid, on a branch of the task, on the host of its card, and not a
    /// worktree another subtask or another agent uses.
    fn workspace(
        &self,
        world: &World,
        task: &Task,
        number: u32,
        caller: &AgentIdentity,
        input: &WorkspaceInput,
    ) -> Result<Workspace> {
        let host = world
            .card(caller.namespace(), caller.agent_id())
            .map(|c| c.host.clone())
            .unwrap_or_default();
        let ws = input.check(&task.id, &host, self.clock.now())?;
        let taken = world.all.iter().filter(|t| !t.state.is_final()).any(|t| {
            t.subtasks.iter().any(|s| {
                !(t.id == task.id && s.number == number)
                    && s.state.is_active()
                    && s.workspace
                        .as_ref()
                        .is_some_and(|w| w.host == ws.host && w.path == ws.path)
            })
        });
        if taken {
            return Err(conflict(format!(
                "{} on {} is the worktree of another subtask: use a worktree of your own",
                ws.path, ws.host
            )));
        }
        let someone_elses = world.cards.iter().any(|(who, c)| {
            who != caller
                && c.host == ws.host
                && c.cwd.trim_end_matches('/') == ws.path.trim_end_matches('/')
        });
        if someone_elses {
            return Err(conflict(format!(
                "{} on {} is where another agent works: use a worktree of your own",
                ws.path, ws.host
            )));
        }
        Ok(ws)
    }

    /// The bundle `caller` uploaded for `task`, checked against koined's
    /// attachment record: uploaded by `caller` to the task's group, not
    /// expired. Its digest and size come from that record.
    fn bundle(&self, task: &Task, caller: &AgentIdentity, input: &BundleInput) -> Result<Bundle> {
        input.check(&task.id)?;
        let bad = || {
            TasksError::Task(TaskError::Invalid(format!(
                "attachment {} is not a bundle you sent to group {}",
                input.key, task.group
            )))
        };
        let key = AttachmentKey::parse(&input.key).map_err(|_| bad())?;
        let stored = self.store.attachment(&key)?.ok_or_else(bad)?;
        let now = self.clock.now();
        if key.namespace() != caller.namespace()
            || key.owner() != caller.agent_id()
            || stored.recipient.is_some()
            || stored.group.as_ref() != Some(&task.group)
            || stored.expires_at <= now
        {
            return Err(bad());
        }
        Ok(Bundle {
            key: input.key.clone(),
            sha256: stored.sha256.as_str().to_owned(),
            size: stored.size,
            branch: input.branch.clone(),
            base: input.base.clone(),
            head: input.head.clone(),
            by: caller.agent_id().clone(),
            at: now,
        })
    }

    /// The owner of subtask `id` reports progress, and where its work is.
    pub async fn progress(
        &self,
        caller: &AgentIdentity,
        id: &str,
        note: &str,
        workspace: Option<&WorkspaceInput>,
    ) -> Result<()> {
        let (task_id, number) = task::split_subtask_id(id)?;
        let _one = self.writing.lock().await;
        let world = self.world()?;
        let mut task = self.member_task(&world, caller, task_id)?;
        let ws = workspace
            .map(|w| self.workspace(&world, &task, number, caller, w))
            .transpose()?;
        task.progress(number, caller.agent_id(), note, ws, self.clock.now())?;
        self.save(&task)
    }

    /// The owner of subtask `id` finishes it, with its work as a bundle.
    pub async fn complete(
        &self,
        caller: &AgentIdentity,
        id: &str,
        summary: &str,
        workspace: Option<&WorkspaceInput>,
        bundle: Option<&BundleInput>,
    ) -> Result<()> {
        let (task_id, number) = task::split_subtask_id(id)?;
        let _one = self.writing.lock().await;
        let world = self.world()?;
        let mut task = self.member_task(&world, caller, task_id)?;
        let ws = workspace
            .map(|w| self.workspace(&world, &task, number, caller, w))
            .transpose()?;
        let bundle = bundle.map(|b| self.bundle(&task, caller, b)).transpose()?;
        let all_over = task.complete(
            number,
            caller.agent_id(),
            summary,
            ws,
            bundle,
            self.clock.now(),
        )?;
        self.save(&task)?;
        self.audit(
            &caller.to_string(),
            AuditAction::SubtaskCompleted,
            id.to_owned(),
        );
        let mut line = format!("Subtask {id} is done.");
        if all_over && task.state == TaskState::Open {
            line.push_str(&format!(
                " Every subtask of task {} is over: check the work and call submit_task, or add \
                 what is missing.",
                task.id
            ));
        }
        self.tell_coordinator(&world, &task, line);
        Ok(())
    }

    /// The owner of subtask `id` gives it back to the coordinator, with
    /// its work so far as a bundle.
    pub async fn hand_off(
        &self,
        caller: &AgentIdentity,
        id: &str,
        note: &str,
        bundle: Option<&BundleInput>,
    ) -> Result<()> {
        let (task_id, number) = task::split_subtask_id(id)?;
        let _one = self.writing.lock().await;
        let world = self.world()?;
        let mut task = self.member_task(&world, caller, task_id)?;
        let bundle = bundle.map(|b| self.bundle(&task, caller, b)).transpose()?;
        task.hand_off(number, caller.agent_id(), note, bundle, self.clock.now())?;
        self.save(&task)?;
        self.audit(
            &caller.to_string(),
            AuditAction::SubtaskHandedOff,
            id.to_owned(),
        );
        self.tell_coordinator(
            &world,
            &task,
            format!(
                "Subtask {id} was handed back by its owner: read its notes with get_subtask and \
                 give it to someone else."
            ),
        );
        Ok(())
    }

    /// Where `caller`, owner of task `id`'s integration subtask, pushes:
    /// the task's repository and its integration branch.
    pub fn integration_for(&self, caller: &AgentIdentity, id: &str) -> Result<Value> {
        let world = self.world()?;
        let task = self.member_task(&world, caller, id)?;
        if task.state != TaskState::Open {
            return Err(conflict(format!(
                "task {} is {}; nothing is pushed",
                task.id,
                task::state_name(task.state)
            )));
        }
        let sub = task.integration_of(caller.agent_id()).ok_or_else(|| {
            forbidden(format!(
                "only the owner of task {}'s integration subtask pushes",
                task.id
            ))
        })?;
        if task.repo.is_empty() {
            return Err(conflict(format!(
                "task {} names no repository: the operator must set one",
                task.id
            )));
        }
        Ok(json!({
            "task": task.id,
            "title": task.title,
            "subtask": task.subtask_id(sub.number),
            "repo": task.repo,
            "branch": task::integration_branch(&task.id),
        }))
    }

    /// Records the push of `commit` by the owner of integration subtask
    /// `id`, approved by the operator in request `approval`.
    pub async fn pushed(
        &self,
        caller: &AgentIdentity,
        id: &str,
        commit: &str,
        approval: &str,
    ) -> Result<()> {
        let (task_id, number) = task::split_subtask_id(id)?;
        let approval = MessageId::parse(approval.to_owned())
            .map_err(|e| TasksError::Task(TaskError::Invalid(e.to_string())))?;
        task::commit("commit", commit)?;
        let _one = self.writing.lock().await;
        let world = self.world()?;
        let mut task = self.member_task(&world, caller, task_id)?;
        if task.integration_of(caller.agent_id()).map(|s| s.number) != Some(number) {
            return Err(forbidden(format!(
                "only the owner of task {}'s integration subtask pushes",
                task.id
            )));
        }
        // The approval is used up here, whatever it says.
        let expected = koine_protocol::approval::push_summary(
            &task.id,
            &task.title,
            commit,
            &task.repo,
            &task::integration_branch(&task.id),
        );
        // The kept request has them covered.
        let expected = koine_protocol::approval::cover_credentials(&expected);
        let approved =
            self.store
                .take_approval(caller, &approval)?
                .is_some_and(|(request, signed)| {
                    request.tool == koine_protocol::approval::PUSH_TOOL
                        && &request.agent == caller
                        && koine_protocol::approval::cover_credentials(&request.summary) == expected
                        && matches!(
                            &signed.message,
                            koine_protocol::approval::ApprovalMessage::Decision(d)
                                if d.approved && &d.agent == caller && d.id == approval
                        )
                });
        if !approved {
            return Err(forbidden(format!(
                "request {approval} is not an unused approval of yours to push {commit} to {} {}",
                task.repo,
                task::integration_branch(&task.id)
            )));
        }
        task.record_push(number, caller.agent_id(), commit, self.clock.now())?;
        self.save(&task)?;
        self.audit(
            &caller.to_string(),
            AuditAction::IntegrationPushed,
            format!("{id} {commit} {approval}"),
        );
        self.tell_coordinator(
            &world,
            &task,
            format!(
                "The integration of task {} was pushed to {}.",
                task.id,
                task::integration_branch(&task.id)
            ),
        );
        Ok(())
    }

    /// The keys of the bundles of tasks not yet over.
    pub fn bundles_in_use(&self) -> Result<std::collections::HashSet<String>> {
        let world = self.world()?;
        let open = world.all.iter().filter(|t| !t.state.is_final());
        Ok(open
            .flat_map(|t| &t.subtasks)
            .filter_map(|s| s.bundle.as_ref())
            .map(|b| b.key.clone())
            .collect())
    }

    /// Keeps the bundles of tasks not yet over from expiring.
    pub(super) fn renew_bundles(&self, world: &World) {
        let now = self.clock.now();
        for t in world.all.iter().filter(|t| !t.state.is_final()) {
            for b in t.subtasks.iter().filter_map(|s| s.bundle.as_ref()) {
                let Ok(key) = AttachmentKey::parse(&b.key) else {
                    continue;
                };
                match self.store.attachment(&key) {
                    Ok(Some(a)) if a.expires_at > now && a.expires_at - now < RENEW_BEFORE => {
                        if let Err(e) = self.store.renew_attachment(&key, now + DEFAULT_TTL) {
                            tracing::warn!(%key, "cannot renew a task's bundle: {e}");
                        }
                    }
                    Ok(_) => {}
                    Err(e) => tracing::warn!(%key, "cannot read a task's bundle: {e}"),
                }
            }
        }
    }

    /// The account names of task `task`'s members, by agent.
    pub(super) fn member_accounts(
        &self,
        task: &Task,
        members: &[koine_protocol::AgentId],
    ) -> HashMap<koine_protocol::AgentId, String> {
        let Some(source) = &self.accounts else {
            return HashMap::new();
        };
        let all = source.get();
        let of: Vec<(koine_protocol::AgentId, &String)> = members
            .iter()
            .filter_map(|id| {
                all.get(&AgentIdentity::new(task.namespace.clone(), id.clone()))
                    .map(|a| (id.clone(), a))
            })
            .collect();
        let names = account_aliases(&task.id, of.iter().map(|(_, a)| *a));
        of.into_iter()
            .map(|(id, a)| (id, names[a].clone()))
            .collect()
    }

    /// The subtask's work, for its next owner or the integration.
    pub(super) fn work_json(task: &Task, s: &task::Subtask) -> Value {
        json!({
            "integration": s.integration,
            "workspace": s.workspace,
            "bundle": s.bundle.as_ref().map(|b| json!({
                "key": b.key,
                "sha256": b.sha256,
                "size": b.size,
                "branch": b.branch,
                "base": b.base,
                "head": b.head,
                "by": b.by,
                "at": b.at,
            })),
            "branch_prefix": task::branch_prefix(&task.id),
        })
    }
}

fn conflict(m: String) -> TasksError {
    TasksError::Task(TaskError::Conflict(m))
}
