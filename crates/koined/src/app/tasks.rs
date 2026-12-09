//! Group tasks: the operator writes a task for a working group, the group's
//! coordinator splits it into subtasks and gives them to members, and each
//! owner reports and finishes its own. koined keeps the rules (who may do
//! what, limits) and wakes whoever has something to do.
//!
//! The messages that wake agents come from the operator, so they only carry
//! what koined and the operator wrote: ids, states and the task's title.
//! What a coordinator or an owner wrote is read with the tools, marked with
//! its author.

use std::collections::BTreeMap;
use std::sync::Arc;

use koine_protocol::{AgentCard, AgentId, AgentIdentity, Group, GroupName, Namespace};
use serde_json::{Value, json};
use tokio::sync::{Mutex, broadcast, mpsc};

use super::audit::record;
use super::groups::parse_id;
use super::live::LiveCards;
use crate::domain::audit::{AuditAction, AuditEvent};
use crate::domain::task::{
    self, CAPABILITIES, Candidate, Coordinators, NewSubtask, NewTask, NoteKind, OperatorAction,
    Subtask, SubtaskState, Task, TaskError, TaskLimits, TaskState,
};
use crate::ports::{Clock, Store, StoreError, TaskStore};

pub mod notify;
pub mod quota;
pub mod work;

pub use notify::Notice;
pub use work::{Accounts, CachedAccounts};

/// Why a task operation failed.
#[derive(Debug, thiserror::Error)]
pub enum TasksError {
    /// Refused by the rules (`400`, `403`, `404`, `409`).
    #[error(transparent)]
    Task(#[from] TaskError),
    /// Storage failed (`404`, `409`, `500`).
    #[error(transparent)]
    Store(#[from] StoreError),
}

type Result<T> = std::result::Result<T, TasksError>;

fn not_found(what: String) -> TasksError {
    TasksError::Task(TaskError::NotFound(what))
}

fn forbidden(what: String) -> TasksError {
    TasksError::Task(TaskError::Forbidden(what))
}

/// Tasks of every group.
pub struct Tasks {
    store: Arc<dyn Store>,
    tasks: Arc<dyn TaskStore>,
    clock: Arc<dyn Clock>,
    live: Arc<LiveCards>,
    limits: TaskLimits,
    notices: mpsc::UnboundedSender<Notice>,
    changes: broadcast::Sender<()>,
    /// One change at a time: each reads a task, changes it and saves it.
    writing: Mutex<()>,
    /// Which members share a client account, for the coordinator.
    accounts: Option<CachedAccounts>,
    /// Each group's acting coordinator at the last pass, to wake a new one;
    /// `None` until the first pass.
    acting: std::sync::Mutex<Option<quota::Acting>>,
    /// Since when each group has had no acting coordinator, as the passes
    /// saw it.
    leaderless: std::sync::Mutex<quota::Leaderless>,
    /// When this koined started.
    started: chrono::DateTime<chrono::Utc>,
}

/// Everything about the groups and agents a decision needs, read once.
struct World {
    groups: Vec<(Namespace, Group)>,
    coordinators: Vec<(Namespace, GroupName, Coordinators)>,
    capabilities: BTreeMap<AgentIdentity, Vec<String>>,
    enabled: Vec<AgentIdentity>,
    cards: BTreeMap<AgentIdentity, AgentCard>,
    all: Vec<Task>,
}

impl World {
    fn group(&self, ns: &Namespace, name: &GroupName) -> Option<&Group> {
        self.groups
            .iter()
            .find(|(n, g)| n == ns && &g.name == name)
            .map(|(_, g)| g)
    }

    fn coordinators(&self, ns: &Namespace, name: &GroupName) -> Coordinators {
        self.coordinators
            .iter()
            .find(|(n, g, _)| n == ns && g == name)
            .map(|(_, _, c)| c.clone())
            .unwrap_or_default()
    }

    /// Enabled and in the group.
    fn member(&self, ns: &Namespace, group: &GroupName, id: &AgentId) -> bool {
        self.group(ns, group).is_some_and(|g| g.has(id))
            && self
                .enabled
                .contains(&AgentIdentity::new(ns.clone(), id.clone()))
    }

    fn card(&self, ns: &Namespace, id: &AgentId) -> Option<&AgentCard> {
        self.cards.get(&AgentIdentity::new(ns.clone(), id.clone()))
    }

    /// Connected and not paused for quota.
    fn available(&self, ns: &Namespace, id: &AgentId) -> bool {
        self.card(ns, id)
            .is_some_and(|c| c.online && c.quota_pause.is_none())
    }

    /// The group's coordinator now: the coordinator, or else the substitute,
    /// that is an enabled member, connected and not paused.
    fn current(&self, ns: &Namespace, group: &GroupName) -> Option<AgentId> {
        self.coordinators(ns, group)
            .current(|id| self.member(ns, group, id) && self.available(ns, id))
            .cloned()
    }

    fn capabilities(&self, ns: &Namespace, id: &AgentId) -> Vec<String> {
        self.capabilities
            .get(&AgentIdentity::new(ns.clone(), id.clone()))
            .cloned()
            .unwrap_or_default()
    }

    /// The subtask `id` is on, in any task of its namespace.
    fn active(&self, ns: &Namespace, id: &AgentId) -> Option<String> {
        self.all
            .iter()
            .filter(|t| &t.namespace == ns && !t.state.is_final())
            .find_map(|t| t.active_of(id).map(|s| t.subtask_id(s.number)))
    }

    fn candidate(&self, task: &Task, id: &AgentId) -> Candidate {
        let card = self.card(&task.namespace, id);
        Candidate {
            id: Some(id.clone()),
            member: self.member(&task.namespace, &task.group, id),
            online: card.is_some_and(|c| c.online),
            paused: card.is_some_and(|c| c.quota_pause.is_some()),
            capabilities: self.capabilities(&task.namespace, id),
            active: self.active(&task.namespace, id),
        }
    }

    /// An agent of `ns` by id or alias, as `list_agents` shows them.
    fn resolve(&self, ns: &Namespace, name: &str) -> Result<AgentId> {
        let name = name.trim();
        if let Ok(id) = AgentId::parse(name)
            && self
                .enabled
                .contains(&AgentIdentity::new(ns.clone(), id.clone()))
        {
            return Ok(id);
        }
        let named: Vec<&AgentCard> = self
            .cards
            .values()
            .filter(|c| &c.namespace == ns && c.alias.as_ref().is_some_and(|a| a.as_str() == name))
            .collect();
        match named.as_slice() {
            [one] => Ok(one.id.clone()),
            [] => Err(not_found(format!("no agent `{name}` in namespace {ns}"))),
            _ => Err(TasksError::Task(TaskError::Invalid(format!(
                "several agents share the alias `{name}`; use the id"
            )))),
        }
    }
}

impl Tasks {
    /// Tasks in `tasks`, groups and agents from `store` and `live`, wakes
    /// sent to `notices` (see [`notify::deliver`]).
    pub fn new(
        store: Arc<dyn Store>,
        tasks: Arc<dyn TaskStore>,
        clock: Arc<dyn Clock>,
        live: Arc<LiveCards>,
        limits: TaskLimits,
        notices: mpsc::UnboundedSender<Notice>,
    ) -> Self {
        let started = clock.now();
        Self {
            started,
            store,
            tasks,
            clock,
            live,
            limits,
            notices,
            changes: broadcast::channel(16).0,
            writing: Mutex::default(),
            accounts: None,
            acting: std::sync::Mutex::default(),
            leaderless: std::sync::Mutex::default(),
        }
    }

    /// Tells the coordinator which members share a client account, as
    /// `accounts` reports them.
    #[must_use]
    pub fn with_accounts(mut self, accounts: Arc<dyn Accounts>) -> Self {
        self.accounts = Some(CachedAccounts::new(accounts));
        self
    }

    /// A tick after each change, for the panel.
    pub fn follow(&self) -> broadcast::Receiver<()> {
        self.changes.subscribe()
    }

    fn world(&self) -> Result<World> {
        let enabled = self
            .store
            .list_agents()?
            .into_iter()
            .filter(|a| a.enabled)
            .map(|a| a.identity)
            .collect();
        Ok(World {
            groups: self.store.groups()?,
            coordinators: self.tasks.coordinators()?,
            capabilities: self.tasks.capabilities()?.into_iter().collect(),
            enabled,
            cards: self
                .live
                .snapshot()
                .into_iter()
                .map(|c| (AgentIdentity::new(c.namespace.clone(), c.id.clone()), c))
                .collect(),
            all: self.tasks.tasks()?,
        })
    }

    fn audit(&self, by: &str, action: AuditAction, subject: String) {
        record(
            &*self.store,
            &AuditEvent::new(self.clock.now(), action, subject, by),
        );
    }

    fn save(&self, task: &Task) -> Result<()> {
        self.tasks.save_task(task)?;
        // No receivers is fine: nobody has the panel open.
        let _ = self.changes.send(());
        Ok(())
    }

    fn tell(&self, ns: &Namespace, to: &AgentId, coordinator: bool, line: String) {
        // The receiver lives as long as koined.
        let _ = self.notices.send(Notice {
            to: AgentIdentity::new(ns.clone(), to.clone()),
            coordinator,
            line,
        });
    }

    fn tell_coordinator(&self, world: &World, task: &Task, line: String) {
        if let Some(c) = world.current(&task.namespace, &task.group) {
            self.tell(&task.namespace, &c, true, line);
        }
    }

    fn load(&self, id: &str) -> Result<Task> {
        self.tasks
            .task(id)?
            .ok_or_else(|| not_found(format!("no task {id}")))
    }

    // ----- the operator -----

    /// Administrator `by` writes a task for group `<ns>:<group>`.
    pub async fn create(&self, by: &str, group: &str, input: &NewTask) -> Result<Task> {
        let (ns, name) = parse_id(group).map_err(|e| TaskError::Invalid(e.to_string()))?;
        let _one = self.writing.lock().await;
        let world = self.world()?;
        if world.group(&ns, &name).is_none() {
            return Err(not_found(format!("no group {ns}:{name}")));
        }
        let task = Task::new(task::new_id(), ns, name, input, by, self.clock.now())?;
        self.save(&task)?;
        self.audit(
            by,
            AuditAction::TaskCreated,
            format!("{} {}:{}", task.id, task.namespace, task.group),
        );
        self.tell_coordinator(
            &world,
            &task,
            format!(
                "New task {} for group `{}`: \"{}\". Read it with get_task, split it into subtasks \
                 (create_subtask) and give them to members (assign_subtask).",
                task.id, task.group, task.title
            ),
        );
        Ok(task)
    }

    /// Administrator `by` pauses, resumes, closes, reopens or cancels task `id`.
    pub async fn act(
        &self,
        by: &str,
        id: &str,
        action: OperatorAction,
        note: &str,
    ) -> Result<Task> {
        let _one = self.writing.lock().await;
        let mut task = self.load(id)?;
        let world = self.world()?;
        let stopped = task.operator(action, by, note, self.clock.now())?;
        self.save(&task)?;
        let name = serde_json::to_value(action)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        self.audit(by, AuditAction::TaskChanged, format!("{} {name}", task.id));
        for owner in stopped {
            self.tell(
                &task.namespace,
                &owner,
                false,
                format!(
                    "Task {} was cancelled by the operator: stop working on your subtask of it.",
                    task.id
                ),
            );
        }
        let to_owners = match action {
            OperatorAction::Pause => Some((
                "was paused by the operator: stop working on subtask",
                "; record where you are with report_progress and wait until it is resumed",
            )),
            OperatorAction::Resume => Some(("was resumed by the operator: go on with subtask", "")),
            _ => None,
        };
        if let Some((before, after)) = to_owners {
            for (owner, sub) in task.working() {
                self.tell(
                    &task.namespace,
                    &owner,
                    false,
                    format!("Task {} {before} {sub}{after}.", task.id),
                );
            }
        }
        let line = match action {
            OperatorAction::Pause => {
                Some("was paused by the operator: assign nothing until it is resumed")
            }
            OperatorAction::Resume => Some("was resumed by the operator"),
            OperatorAction::Reopen => {
                Some("was reopened by the operator: read its notes with get_task and finish it")
            }
            OperatorAction::Cancel => Some("was cancelled by the operator"),
            OperatorAction::Close => None,
        };
        if let Some(line) = line {
            self.tell_coordinator(&world, &task, format!("Task {} {line}.", task.id));
        }
        Ok(task)
    }

    /// Administrator `by` cancels subtask `id`.
    pub async fn cancel_subtask_as_operator(&self, by: &str, id: &str, reason: &str) -> Result<()> {
        let (task_id, number) = task::split_subtask_id(id)?;
        let _one = self.writing.lock().await;
        let mut task = self.load(task_id)?;
        let world = self.world()?;
        let owner = task.cancel_subtask(
            number,
            &format!("admin:{by}"),
            NoteKind::Operator,
            reason,
            self.clock.now(),
        )?;
        self.save(&task)?;
        self.audit(by, AuditAction::SubtaskCancelled, id.to_owned());
        if let Some(owner) = owner {
            self.tell(
                &task.namespace,
                &owner,
                false,
                format!("Subtask {id} was cancelled by the operator: stop working on it."),
            );
        }
        self.tell_coordinator(
            &world,
            &task,
            format!("Subtask {id} was cancelled by the operator."),
        );
        Ok(())
    }

    /// Administrator `by` names who coordinates group `<ns>:<group>`.
    pub async fn set_coordinators(&self, by: &str, group: &str, who: &Coordinators) -> Result<()> {
        let (ns, name) = parse_id(group).map_err(|e| TaskError::Invalid(e.to_string()))?;
        let _one = self.writing.lock().await;
        let world = self.world()?;
        if world.group(&ns, &name).is_none() {
            return Err(not_found(format!("no group {ns}:{name}")));
        }
        for id in [&who.coordinator, &who.substitute].into_iter().flatten() {
            if !world.member(&ns, &name, id) {
                return Err(TasksError::Task(TaskError::Invalid(format!(
                    "{id} is not an enabled member of {ns}:{name}"
                ))));
            }
        }
        if who.coordinator.is_some() && who.coordinator == who.substitute {
            return Err(TasksError::Task(TaskError::Invalid(
                "the substitute must be another member".into(),
            )));
        }
        if who.coordinator.is_none() && who.substitute.is_some() {
            return Err(TasksError::Task(TaskError::Invalid(
                "name a coordinator before a substitute".into(),
            )));
        }
        let before = world.current(&ns, &name);
        self.tasks.set_coordinators(&ns, &name, who)?;
        let show = |id: &Option<AgentId>| id.as_ref().map_or("-".to_owned(), ToString::to_string);
        self.audit(
            by,
            AuditAction::CoordinatorsChanged,
            format!(
                "{ns}:{name} {} {}",
                show(&who.coordinator),
                show(&who.substitute)
            ),
        );
        let _ = self.changes.send(());
        let world = self.world()?;
        if let Some(now) = world
            .current(&ns, &name)
            .filter(|c| Some(c) != before.as_ref())
        {
            let open: Vec<&str> = world
                .all
                .iter()
                .filter(|t| t.namespace == ns && t.group == name && t.state == TaskState::Open)
                .map(|t| t.id.as_str())
                .collect();
            if !open.is_empty() {
                self.tell(
                    &ns,
                    &now,
                    true,
                    format!(
                        "You coordinate the tasks of group `{name}` now. Open: {}. Read them with get_task.",
                        open.join(", ")
                    ),
                );
            }
        }
        // Told here: the quota pass does not tell again.
        self.note_acting(&ns, &name, world.current(&ns, &name));
        Ok(())
    }

    /// Administrator `by` sets what agent `<ns>:<id>` may do.
    pub fn set_capabilities(&self, by: &str, agent: &str, list: &[String]) -> Result<Vec<String>> {
        let agent = AgentIdentity::parse(agent).map_err(|e| TaskError::Invalid(e.to_string()))?;
        let list = task::capabilities(list)?;
        self.tasks.set_capabilities(&agent, &list)?;
        self.audit(
            by,
            AuditAction::CapabilitiesChanged,
            format!(
                "{agent} {}",
                if list.is_empty() {
                    "-".to_owned()
                } else {
                    list.join(",")
                }
            ),
        );
        let _ = self.changes.send(());
        Ok(list)
    }

    /// Everything the panel shows.
    pub fn overview(&self) -> Result<Value> {
        let world = self.world()?;
        let tasks: Vec<Value> = world
            .all
            .iter()
            .map(|t| {
                let mut v = task_json(t, true);
                v["coordinator"] = json!(world.current(&t.namespace, &t.group));
                v
            })
            .collect();
        let coordinators: Vec<Value> = world
            .groups
            .iter()
            .map(|(ns, g)| {
                let c = world.coordinators(ns, &g.name);
                let current = world.current(ns, &g.name);
                // With nobody coordinating: the first of the two quota resets.
                let until = current.is_none().then(|| {
                    [&c.coordinator, &c.substitute]
                        .into_iter()
                        .flatten()
                        .filter_map(|id| world.card(ns, id)?.quota_pause.as_ref()?.until)
                        .min()
                });
                json!({
                    "group": format!("{ns}:{}", g.name),
                    "coordinator": c.coordinator,
                    "substitute": c.substitute,
                    "current": current,
                    "none_until": until.flatten(),
                })
            })
            .collect();
        let capabilities: BTreeMap<String, &Vec<String>> = world
            .capabilities
            .iter()
            .map(|(a, c)| (a.to_string(), c))
            .collect();
        Ok(json!({
            "tasks": tasks,
            "coordinators": coordinators,
            "capabilities": capabilities,
            "capability_names": CAPABILITIES,
            "limits": self.limits,
        }))
    }

    // ----- the agents -----

    fn member_task(&self, world: &World, caller: &AgentIdentity, id: &str) -> Result<Task> {
        let task = world
            .all
            .iter()
            .find(|t| t.id == id && &t.namespace == caller.namespace())
            .cloned()
            .ok_or_else(|| not_found(format!("no task {id}")))?;
        if !world.member(&task.namespace, &task.group, caller.agent_id()) {
            return Err(forbidden(format!(
                "you are not a member of group `{}`",
                task.group
            )));
        }
        Ok(task)
    }

    fn coordinated_task(&self, world: &World, caller: &AgentIdentity, id: &str) -> Result<Task> {
        let task = self.member_task(world, caller, id)?;
        if world.current(&task.namespace, &task.group).as_ref() != Some(caller.agent_id()) {
            return Err(forbidden(format!(
                "only the coordinator of group `{}` can do this",
                task.group
            )));
        }
        Ok(task)
    }

    /// The tasks of the caller's groups that are not over.
    pub fn list_for(&self, caller: &AgentIdentity) -> Result<Value> {
        let world = self.world()?;
        let me = caller.agent_id();
        let tasks: Vec<Value> = world
            .all
            .iter()
            .filter(|t| {
                &t.namespace == caller.namespace()
                    && !t.state.is_final()
                    && world.member(&t.namespace, &t.group, me)
            })
            .map(|t| {
                let current = world.current(&t.namespace, &t.group);
                let mine = t.active_of(me).map(|s| t.subtask_id(s.number));
                let count =
                    |state: SubtaskState| t.subtasks.iter().filter(|s| s.state == state).count();
                json!({
                    "id": t.id,
                    "group": t.group,
                    "title": t.title,
                    "state": t.state,
                    "coordinator": current,
                    "you_coordinate": current.as_ref() == Some(me),
                    "your_subtask": mine,
                    "subtasks": {
                        "pending": count(SubtaskState::Pending),
                        "in_progress": count(SubtaskState::InProgress),
                        "paused": count(SubtaskState::Paused),
                        "done": count(SubtaskState::Done),
                        "cancelled": count(SubtaskState::Cancelled),
                    },
                })
            })
            .collect();
        Ok(json!({ "tasks": tasks }))
    }

    /// Task `id` as a member sees it; its coordinator also gets the
    /// members it can give subtasks to.
    pub fn get_for(&self, caller: &AgentIdentity, id: &str) -> Result<Value> {
        let world = self.world()?;
        let task = self.member_task(&world, caller, id)?;
        let current = world.current(&task.namespace, &task.group);
        let mut v = task_json(&task, false);
        v["coordinator"] = json!(current);
        let coordinating = current.as_ref() == Some(caller.agent_id());
        v["you_coordinate"] = json!(coordinating);
        if coordinating {
            let group = world.group(&task.namespace, &task.group);
            let ids: Vec<AgentId> = group
                .map(|g| g.members.as_slice())
                .unwrap_or_default()
                .iter()
                .filter(|id| world.member(&task.namespace, &task.group, id))
                .cloned()
                .collect();
            let accounts = self.member_accounts(&task, &ids);
            let members: Vec<Value> = ids
                .iter()
                .map(|id| {
                    let mut m = member_json(&world, &task, id);
                    m["account"] = json!(accounts.get(id));
                    m
                })
                .collect();
            v["members"] = json!(members);
            v["limits"] = json!(self.limits);
        }
        Ok(v)
    }

    /// Subtask `id`, for a member of its group.
    pub fn subtask_for(&self, caller: &AgentIdentity, id: &str) -> Result<Value> {
        let (task_id, number) = task::split_subtask_id(id)?;
        let world = self.world()?;
        let task = self.member_task(&world, caller, task_id)?;
        let sub = task.subtask(number)?;
        Ok(json!({
            "id": id,
            "task": {
                "id": task.id,
                "group": task.group,
                "state": task.state,
                "title": task.title,
                "description": task.description,
                "repo": task.repo,
                "base": task.base,
                "written_by": "operator",
            },
            "subtask": {
                "title": sub.title,
                "description": sub.description,
                "requires": sub.requires,
                "written_by": sub.written_by,
            },
            "state": sub.state,
            "pause": pause_json(sub),
            "owner": sub.owner,
            "yours": sub.owner.as_ref() == Some(caller.agent_id()),
            "notes": sub.notes,
            "work": Self::work_json(&task, sub),
        }))
    }

    // ----- the coordinator -----

    /// The coordinator adds a subtask to task `id`. Returns its id.
    pub async fn create_subtask(
        &self,
        caller: &AgentIdentity,
        id: &str,
        input: &NewSubtask,
    ) -> Result<String> {
        let _one = self.writing.lock().await;
        let world = self.world()?;
        let mut task = self.coordinated_task(&world, caller, id)?;
        let number = task.add_subtask(caller.agent_id(), input, &self.limits, self.clock.now())?;
        self.save(&task)?;
        let sub = task.subtask_id(number);
        self.audit(
            &caller.to_string(),
            AuditAction::SubtaskCreated,
            sub.clone(),
        );
        Ok(sub)
    }

    /// The coordinator gives subtask `id` to `to` (an id or alias of its
    /// namespace), taking it from whoever had it.
    pub async fn assign(&self, caller: &AgentIdentity, id: &str, to: &str) -> Result<AgentId> {
        let (task_id, number) = task::split_subtask_id(id)?;
        let _one = self.writing.lock().await;
        let world = self.world()?;
        let mut task = self.coordinated_task(&world, caller, task_id)?;
        let to = world.resolve(&task.namespace, to)?;
        let candidate = world.candidate(&task, &to);
        let previous = task.assign(number, &to, &candidate, &self.limits, self.clock.now())?;
        self.save(&task)?;
        self.audit(
            &caller.to_string(),
            AuditAction::SubtaskAssigned,
            format!("{id} {to}"),
        );
        self.tell_given(&task, id, &to, previous.as_ref());
        Ok(to)
    }

    /// Tells `to` it has subtask `id` now, and `previous` that it lost it.
    fn tell_given(&self, task: &Task, id: &str, to: &AgentId, previous: Option<&AgentId>) {
        self.tell(
            &task.namespace,
            to,
            false,
            format!(
                "You were given subtask {id} of task {} (group `{}`). Read it with get_subtask; \
                 if it carries work handed over, take it in with receive_subtask_work. Report \
                 with report_progress and finish it with complete_subtask.",
                task.id, task.group
            ),
        );
        if let Some(previous) = previous {
            self.tell(
                &task.namespace,
                previous,
                false,
                format!("Subtask {id} was given to someone else: stop working on it."),
            );
        }
    }

    /// The coordinator cancels subtask `id`.
    pub async fn cancel_subtask(
        &self,
        caller: &AgentIdentity,
        id: &str,
        reason: &str,
    ) -> Result<()> {
        let (task_id, number) = task::split_subtask_id(id)?;
        let _one = self.writing.lock().await;
        let world = self.world()?;
        let mut task = self.coordinated_task(&world, caller, task_id)?;
        let owner = task.cancel_subtask(
            number,
            &caller.to_string(),
            NoteKind::Coordinator,
            reason,
            self.clock.now(),
        )?;
        self.save(&task)?;
        self.audit(
            &caller.to_string(),
            AuditAction::SubtaskCancelled,
            id.to_owned(),
        );
        if let Some(owner) = owner.filter(|o| o != caller.agent_id()) {
            self.tell(
                &task.namespace,
                &owner,
                false,
                format!("Subtask {id} was cancelled by the coordinator: stop working on it."),
            );
        }
        Ok(())
    }

    /// The coordinator says task `id` is finished; the operator reviews it.
    pub async fn submit(&self, caller: &AgentIdentity, id: &str, summary: &str) -> Result<()> {
        let _one = self.writing.lock().await;
        let world = self.world()?;
        let mut task = self.coordinated_task(&world, caller, id)?;
        task.submit(caller.agent_id(), summary, self.clock.now())?;
        self.save(&task)?;
        self.audit(&caller.to_string(), AuditAction::TaskSubmitted, task.id);
        Ok(())
    }

    // ----- upkeep -----

    /// Cancels the tasks of deleted groups and gives back the subtasks of
    /// owners that are no longer enabled members. Run periodically.
    ///
    /// Known gap: tasks are tied to the group by name, so a group deleted
    /// and created again with the same name between two passes keeps its
    /// tasks (and its coordinators, if the new group has the same members).
    pub async fn reconcile(&self) -> Result<()> {
        let _one = self.writing.lock().await;
        let world = self.world()?;
        let now = self.clock.now();
        self.renew_bundles(&world);
        self.quota_pass(&world, now)?;
        // The pass may have changed tasks.
        let world = self.world()?;
        for mut task in world.all.iter().filter(|t| !t.state.is_final()).cloned() {
            if world.group(&task.namespace, &task.group).is_none() {
                let stopped = task.operator(
                    OperatorAction::Cancel,
                    "koined",
                    "its group was deleted",
                    now,
                )?;
                self.save(&task)?;
                self.audit(
                    "koined",
                    AuditAction::TaskChanged,
                    format!("{} cancel", task.id),
                );
                for owner in stopped {
                    self.tell(
                        &task.namespace,
                        &owner,
                        false,
                        format!(
                            "Task {} was cancelled: its group was deleted. Stop working on it.",
                            task.id
                        ),
                    );
                }
                continue;
            }
            let (ns, group) = (task.namespace.clone(), task.group.clone());
            let freed = task.free_owners(|id| world.member(&ns, &group, id), now);
            if freed.is_empty() {
                continue;
            }
            self.save(&task)?;
            for number in freed {
                let sub = task.subtask_id(number);
                self.audit("koined", AuditAction::SubtaskFreed, sub.clone());
                self.tell_coordinator(
                    &world,
                    &task,
                    format!("Subtask {sub} has no owner again: its owner left the group or was disabled."),
                );
            }
        }
        Ok(())
    }
}

/// Runs [`Tasks::reconcile`] every `every`.
pub async fn keep_reconciled(tasks: Arc<Tasks>, every: std::time::Duration) {
    let mut tick = tokio::time::interval(every);
    loop {
        tick.tick().await;
        if let Err(e) = tasks.reconcile().await {
            tracing::warn!("could not check the tasks' groups: {e}");
        }
    }
}

fn note_json(n: &task::Note) -> Value {
    json!({ "at": n.at, "author": n.author, "kind": n.kind, "text": n.text })
}

fn subtask_json(task: &Task, s: &Subtask, notes: bool) -> Value {
    let mut v = json!({
        "id": task.subtask_id(s.number),
        "title": s.title,
        "state": s.state,
        "owner": s.owner,
        "requires": s.requires,
        "written_by": s.written_by,
        "updated_at": s.updated_at,
        "integration": s.integration,
        "pause": pause_json(s),
    });
    if notes {
        v["work"] = Tasks::work_json(task, s);
        v["description"] = json!(s.description);
        v["notes"] = s.notes.iter().map(note_json).collect();
    }
    v
}

/// Why a paused subtask waits and until when; `null` otherwise.
fn pause_json(s: &Subtask) -> Value {
    match (&s.pause, s.state) {
        (Some(p), SubtaskState::Paused) => {
            json!({ "reason": p.reason, "until": p.until, "since": p.since })
        }
        _ => Value::Null,
    }
}

/// A task: the panel gets every note; agents read notes per subtask.
fn task_json(task: &Task, panel: bool) -> Value {
    json!({
        "id": task.id,
        "namespace": task.namespace,
        "group": task.group,
        "group_id": format!("{}:{}", task.namespace, task.group),
        "state": task.state,
        "title": task.title,
        "description": task.description,
        "repo": task.repo,
        "base": task.base,
        "created_by": task.created_by,
        "created_at": task.created_at,
        "updated_at": task.updated_at,
        "summary": task.summary.as_ref().map(note_json),
        "notes": task.notes.iter().map(note_json).collect::<Vec<_>>(),
        "subtasks": task.subtasks.iter().map(|s| subtask_json(task, s, panel)).collect::<Vec<_>>(),
    })
}

/// A member as its coordinator sees it.
fn member_json(world: &World, task: &Task, id: &AgentId) -> Value {
    let card = world.card(&task.namespace, id);
    let quota: Vec<Value> = card
        .and_then(|c| c.quota.as_ref())
        .map(|q| {
            q.windows
                .iter()
                .map(|w| json!({ "window": w.label.as_deref().unwrap_or(&w.id), "remaining": w.remaining, "resets_at": w.resets_at }))
                .collect()
        })
        .unwrap_or_default();
    json!({
        "id": id,
        "alias": card.and_then(|c| c.alias.clone()),
        "online": card.is_some_and(|c| c.online),
        "paused_until": card.and_then(|c| c.quota_pause.as_ref()).map(|p| p.until),
        "capabilities": world.capabilities(&task.namespace, id),
        "active_subtask": world.active(&task.namespace, id),
        "quota": quota,
    })
}

#[cfg(test)]
mod tests;
