//! Subtasks whose owner runs out of client quota.
//!
//! The owner's card says it is paused for quota: its subtask pauses and the
//! acting coordinator (the coordinator, or else the substitute) is woken to
//! give it to someone else or leave it. With no acting coordinator, koined
//! gives it by fixed rules to the eligible member with the most quota left
//! in its shortest window, on another account; it only reassigns, never
//! creates or cancels. With nobody eligible the subtask waits
//! (`no_one_available`). When the owner has quota again and still has the
//! subtask, it goes on.
//!
//! A group that has had no acting coordinator for [`COORDINATOR_ABSENCE`]
//! also gets its pending subtasks given by the same rules.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use koine_protocol::{AgentId, AgentIdentity, GroupName, Namespace};

use super::{Result, Task, Tasks, World};
use crate::domain::audit::AuditAction;
use crate::domain::task::{PauseReason, SubtaskState, TaskState};

/// How long after koined starts no coordinator is woken for a change:
/// the retained cards arrive meanwhile.
const STARTUP_GRACE: chrono::Duration = chrono::Duration::minutes(2);

/// How long a group must go without an acting coordinator before koined
/// gives its pending subtasks: a coordinator reconnecting keeps them.
const COORDINATOR_ABSENCE: chrono::Duration = chrono::Duration::minutes(2);

/// Each group's acting coordinator.
pub type Acting = HashMap<(Namespace, GroupName), Option<AgentId>>;

/// Since when each group has had no acting coordinator.
pub type Leaderless = HashMap<(Namespace, GroupName), DateTime<Utc>>;

/// What the pass knows about accounts and who it gave work to.
struct Pass {
    accounts: HashMap<AgentIdentity, String>,
    /// Members given a subtask in this pass (the world does not show it).
    taken: HashSet<AgentIdentity>,
    now: DateTime<Utc>,
}

fn until_text(until: Option<DateTime<Utc>>) -> String {
    until.map_or_else(String::new, |u| format!(" until {} UTC", u.format("%H:%M")))
}

/// The share left in the agent's shortest window, 0 when unknown.
fn short_window(world: &World, ns: &Namespace, id: &AgentId) -> f64 {
    world
        .card(ns, id)
        .and_then(|c| c.quota.as_ref())
        .and_then(|q| {
            q.windows
                .iter()
                .filter(|w| !w.disabled && !w.other_model)
                .min_by_key(|w| w.window_secs.unwrap_or(u64::MAX))
        })
        .map_or(0.0, |w| w.remaining)
}

/// Lets the quota wake say which subtask waits for the agent.
pub trait PausedWork: Send + Sync {
    /// The subtask `agent` has paused for quota, if any.
    fn paused_subtask(&self, agent: &AgentIdentity) -> Option<String>;
}

impl PausedWork for Tasks {
    fn paused_subtask(&self, agent: &AgentIdentity) -> Option<String> {
        let all = self.tasks.tasks().ok()?;
        all.iter()
            .filter(|t| &t.namespace == agent.namespace() && !t.state.is_final())
            .find_map(|t| {
                t.subtasks
                    .iter()
                    .find(|s| {
                        s.state == SubtaskState::Paused
                            && s.pause.is_some()
                            && s.owner.as_ref() == Some(agent.agent_id())
                    })
                    .map(|s| t.subtask_id(s.number))
            })
    }
}

impl Tasks {
    /// Runs the quota pass now (after cards changed).
    pub async fn quota_check(&self) -> Result<()> {
        let _one = self.writing.lock().await;
        let world = self.world()?;
        self.quota_pass(&world, self.clock.now())
    }

    /// Records `current` as the acting coordinator of `group`, already told.
    pub(super) fn note_acting(&self, ns: &Namespace, group: &GroupName, current: Option<AgentId>) {
        if let Some(acting) = self.acting.lock().expect("acting").as_mut() {
            acting.insert((ns.clone(), group.clone()), current);
        }
    }

    /// Pauses, gives away or resumes subtasks by their owners' quota, and
    /// wakes a group's new acting coordinator. Holds the writing lock.
    pub(super) fn quota_pass(&self, world: &World, now: DateTime<Utc>) -> Result<()> {
        self.wake_new_coordinators(world);
        let leaderless = self.leaderless_groups(world, now);
        let mut pass = Pass {
            accounts: self
                .accounts
                .as_ref()
                .map(super::CachedAccounts::get)
                .unwrap_or_default(),
            taken: HashSet::new(),
            now,
        };
        for task in world.all.iter().filter(|t| t.state == TaskState::Open) {
            let mut task = task.clone();
            let coordinator = world.current(&task.namespace, &task.group);
            let numbers: Vec<u32> = task
                .subtasks
                .iter()
                .filter(|s| s.state.is_active())
                .map(|s| s.number)
                .collect();
            let mut changed = false;
            for number in numbers {
                changed |=
                    self.quota_step(world, &mut task, number, coordinator.as_ref(), &mut pass)?;
            }
            if leaderless.contains(&(task.namespace.clone(), task.group.clone())) {
                let pending: Vec<u32> = task
                    .subtasks
                    .iter()
                    .filter(|s| s.state == SubtaskState::Pending)
                    .map(|s| s.number)
                    .collect();
                for number in pending {
                    changed |= self.give_pending(world, &mut task, number, &mut pass)?;
                }
            }
            if changed {
                self.save(&task)?;
            }
        }
        Ok(())
    }

    fn quota_step(
        &self,
        world: &World,
        task: &mut Task,
        number: u32,
        coordinator: Option<&AgentId>,
        pass: &mut Pass,
    ) -> Result<bool> {
        let sub = task.subtask(number)?.clone();
        let Some(owner) = sub.owner.clone() else {
            return Ok(false);
        };
        let id = task.subtask_id(number);
        let ns = task.namespace.clone();
        // An owner that left the group is for reconcile to free, not for
        // this pass.
        if !world.member(&ns, &task.group, &owner) {
            return Ok(false);
        }
        let card = world.card(&ns, &owner);
        let paused = card.and_then(|c| c.quota_pause.as_ref());
        match (sub.state, paused) {
            (SubtaskState::InProgress, Some(p)) => {
                task.pause_for_quota(number, p.until, pass.now)?;
                self.audit("koined", AuditAction::SubtaskPaused, id.clone());
                match coordinator {
                    Some(c) => self.tell(
                        &ns,
                        c,
                        true,
                        format!(
                            "Subtask {id} is paused: its owner {owner} is out of quota{}. Give it \
                             to a member with quota with assign_subtask (get_task shows each \
                             member's quota and who shares an account), or leave it: it goes on \
                             when {owner}'s quota is back. Its notes and last bundle say where \
                             the work is.",
                            until_text(p.until)
                        ),
                    ),
                    None => {
                        self.give_by_rules(world, task, number, &owner, pass)?;
                    }
                }
                Ok(true)
            }
            (SubtaskState::Paused, None)
                if sub.pause.is_some() && card.is_some_and(|c| c.online) =>
            {
                if !task.resume_after_quota(number, &owner, pass.now)? {
                    return Ok(false);
                }
                self.audit("koined", AuditAction::SubtaskResumed, id.clone());
                self.tell(
                    &ns,
                    &owner,
                    false,
                    format!(
                        "Subtask {id} of task {} goes on with you: your quota is back. Read it \
                         with get_subtask (the coordinator may have left notes) and continue.",
                        task.id
                    ),
                );
                if let Some(c) = coordinator.filter(|c| **c != owner) {
                    self.tell(
                        &ns,
                        c,
                        true,
                        format!(
                            "Subtask {id} is back in progress with {owner}: its quota is back."
                        ),
                    );
                }
                Ok(true)
            }
            (SubtaskState::Paused, Some(_)) if sub.pause.is_some() => match coordinator {
                None => self.give_by_rules(world, task, number, &owner, pass),
                Some(c) => {
                    let waiting = sub
                        .pause
                        .as_ref()
                        .is_some_and(|p| p.reason == PauseReason::NoOneAvailable && !p.told)
                        && task.can_reassign(&self.limits, pass.now);
                    let Some(who) = waiting
                        .then(|| self.pick(world, task, number, Some(&owner), pass))
                        .flatten()
                    else {
                        return Ok(false);
                    };
                    self.tell(
                        &ns,
                        c,
                        true,
                        format!(
                            "Subtask {id} waits with nobody available, but {who} can take it \
                             now: give it with assign_subtask, or leave it for {owner}."
                        ),
                    );
                    task.told_coordinator(number)?;
                    Ok(true)
                }
            },
            _ => Ok(false),
        }
    }

    /// The eligible member for subtask `number` with the most quota left
    /// in its shortest window, by id on a tie; when `owner` (out of quota)
    /// has it, on another account than `owner`. An account koined does not
    /// know (no quota telemetry in the last day) does not rule a member out.
    fn pick(
        &self,
        world: &World,
        task: &Task,
        number: u32,
        owner: Option<&AgentId>,
        pass: &Pass,
    ) -> Option<AgentId> {
        let ns = &task.namespace;
        let group = world.group(ns, &task.group)?;
        let sub = task.subtask(number).ok()?;
        let id = task.subtask_id(number);
        let who = |m: &AgentId| AgentIdentity::new(ns.clone(), m.clone());
        let owner_account = owner.and_then(|o| pass.accounts.get(&who(o)));
        group
            .members
            .iter()
            .filter(|m| Some(*m) != owner && !pass.taken.contains(&who(m)))
            .filter(|m| {
                world
                    .candidate(task, m)
                    .refusal(&id, &sub.requires)
                    .is_none()
            })
            .filter(|m| match (owner_account, pass.accounts.get(&who(m))) {
                (Some(a), Some(b)) => a != b,
                _ => true,
            })
            .max_by(|a, b| {
                short_window(world, ns, a)
                    .total_cmp(&short_window(world, ns, b))
                    .then_with(|| b.cmp(a))
            })
            .cloned()
    }

    /// With no acting coordinator: gives paused subtask `number` to the
    /// member [`Self::pick`] finds, or marks that nobody can take it.
    fn give_by_rules(
        &self,
        world: &World,
        task: &mut Task,
        number: u32,
        owner: &AgentId,
        pass: &mut Pass,
    ) -> Result<bool> {
        let id = task.subtask_id(number);
        if !task.can_reassign(&self.limits, pass.now) {
            return Ok(task.waits(number, PauseReason::ReassignmentLimit, pass.now)?);
        }
        if let Some(to) = self.pick(world, task, number, Some(owner), pass) {
            let candidate = world.candidate(task, &to);
            match task.assign_by_rules(number, &to, &candidate, &self.limits, pass.now) {
                Ok(previous) => {
                    pass.taken
                        .insert(AgentIdentity::new(task.namespace.clone(), to.clone()));
                    self.audit("koined", AuditAction::SubtaskAssigned, format!("{id} {to}"));
                    self.tell_given(task, &id, &to, previous.as_ref());
                    return Ok(true);
                }
                Err(e) => tracing::info!("subtask {id} stays paused: {e}"),
            }
        }
        Ok(task.waits(number, PauseReason::NoOneAvailable, pass.now)?)
    }

    /// With no acting coordinator for a while: gives pending subtask
    /// `number` to the member [`Self::pick`] finds; with nobody, it stays
    /// pending as it was.
    fn give_pending(
        &self,
        world: &World,
        task: &mut Task,
        number: u32,
        pass: &mut Pass,
    ) -> Result<bool> {
        let Some(to) = self.pick(world, task, number, None, pass) else {
            return Ok(false);
        };
        let id = task.subtask_id(number);
        let candidate = world.candidate(task, &to);
        match task.assign_by_rules(number, &to, &candidate, &self.limits, pass.now) {
            Ok(previous) => {
                pass.taken
                    .insert(AgentIdentity::new(task.namespace.clone(), to.clone()));
                self.audit("koined", AuditAction::SubtaskAssigned, format!("{id} {to}"));
                self.tell_given(task, &id, &to, previous.as_ref());
                Ok(true)
            }
            Err(e) => {
                tracing::info!("subtask {id} stays pending: {e}");
                Ok(false)
            }
        }
    }

    /// The groups with no acting coordinator for [`COORDINATOR_ABSENCE`],
    /// once koined has been up for [`STARTUP_GRACE`]. Records since when
    /// each group has none; one with a coordinator starts over.
    fn leaderless_groups(
        &self,
        world: &World,
        now: DateTime<Utc>,
    ) -> HashSet<(Namespace, GroupName)> {
        let settled = now - self.started >= STARTUP_GRACE;
        let mut since = self.leaderless.lock().expect("leaderless");
        let mut seen = Leaderless::new();
        for (ns, g) in &world.groups {
            if world.current(ns, &g.name).is_none() {
                let key = (ns.clone(), g.name.clone());
                let from = since.get(&key).copied().unwrap_or(now);
                seen.insert(key, from);
            }
        }
        *since = seen;
        since
            .iter()
            .filter(|(_, from)| settled && now - **from >= COORDINATOR_ABSENCE)
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// Wakes each group's acting coordinator when it changed since the
    /// last pass (the coordinator went out of quota or offline, or came
    /// back), if the group has open tasks.
    fn wake_new_coordinators(&self, world: &World) {
        let now: Acting = world
            .groups
            .iter()
            .map(|(ns, g)| ((ns.clone(), g.name.clone()), world.current(ns, &g.name)))
            .collect();
        let mut acting = self.acting.lock().expect("acting");
        // Right after koined starts, cards are still arriving: a group seems
        // to change coordinator without one. Record it and wake nobody.
        let settled = self.clock.now() - self.started >= STARTUP_GRACE;
        if let Some(before) = acting.as_ref().filter(|_| settled) {
            for ((ns, group), current) in &now {
                let Some(c) = current else { continue };
                if before
                    .get(&(ns.clone(), group.clone()))
                    .is_none_or(|b| b.as_ref() == Some(c))
                {
                    continue;
                }
                let open: Vec<&str> = world
                    .all
                    .iter()
                    .filter(|t| {
                        &t.namespace == ns && &t.group == group && t.state == TaskState::Open
                    })
                    .map(|t| t.id.as_str())
                    .collect();
                if !open.is_empty() {
                    self.tell(
                        ns,
                        c,
                        true,
                        format!(
                            "You coordinate the tasks of group `{group}` now (the coordinator \
                             before you is out of quota, offline or back). Open: {}. Read them \
                             with get_task.",
                            open.join(", ")
                        ),
                    );
                }
            }
        }
        *acting = Some(now);
    }
}

/// How long card changes gather before a quota pass.
const SETTLE: std::time::Duration = std::time::Duration::from_secs(2);

/// Runs the quota pass after cards change, a pass per burst of changes.
pub async fn follow_quota(tasks: std::sync::Arc<Tasks>, live: std::sync::Arc<super::LiveCards>) {
    use tokio::sync::broadcast::error::{RecvError, TryRecvError};
    let (_, mut rx) = live.follow();
    loop {
        if let Err(RecvError::Closed) = rx.recv().await {
            return;
        }
        tokio::time::sleep(SETTLE).await;
        loop {
            match rx.try_recv() {
                Ok(_) | Err(TryRecvError::Lagged(_)) => {}
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Closed) => return,
            }
        }
        if let Err(e) = tasks.quota_check().await {
            tracing::warn!("could not check the subtasks' quota: {e}");
        }
    }
}
