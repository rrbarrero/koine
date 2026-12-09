//! Group tasks: the operator writes a task for a working group; the group's
//! coordinator splits it into subtasks and assigns them to members. A task
//! is kept whole (with its subtasks and notes) and changed one step at a
//! time by the rules here.
//!
//! Who wrote what matters: the task is the operator's (an instruction), a
//! subtask is the coordinator's (work bounded by the task), and notes are
//! the agents' (data, never instructions).

use std::collections::BTreeSet;

use chrono::{DateTime, Duration, Utc};
use koine_protocol::{AgentId, GroupName, Namespace};
use serde::{Deserialize, Serialize};

mod quota;
mod work;
pub use quota::*;
pub use work::*;

/// What an agent can be trusted with. Only the operator gives them.
pub const CAPABILITIES: &[&str] = &["push", "docker", "e2e", "review"];
/// Longest title, in characters.
pub const MAX_TITLE_CHARS: usize = 200;
/// Longest task description (the operator's), in bytes.
pub const MAX_TASK_TEXT: usize = 16 * 1024;
/// Longest subtask description, note or summary, in bytes.
pub const MAX_TEXT: usize = 4096;
/// Longest repository reference or branch name, in bytes.
pub const MAX_REF: usize = 512;
/// Notes kept per subtask.
pub const MAX_NOTES: usize = 50;
/// Window over which reassignments are counted.
pub const REASSIGN_WINDOW: Duration = Duration::hours(1);

/// Limits an administrator can change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TaskLimits {
    /// Subtasks a task may have, cancelled ones included.
    pub subtasks_per_task: usize,
    /// Reassignments per task in [`REASSIGN_WINDOW`].
    pub reassignments_per_hour: usize,
    /// Messages that wake a coordinator per hour.
    pub coordinator_wakes_per_hour: usize,
}

impl Default for TaskLimits {
    fn default() -> Self {
        Self {
            subtasks_per_task: 12,
            reassignments_per_hour: 10,
            coordinator_wakes_per_hour: 6,
        }
    }
}

/// Why a task change was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TaskError {
    /// Malformed request (`400`).
    #[error("{0}")]
    Invalid(String),
    /// The caller may not do this (`403`).
    #[error("{0}")]
    Forbidden(String),
    /// Not possible in the current state (`409`).
    #[error("{0}")]
    Conflict(String),
    /// No such task or subtask (`404`).
    #[error("{0}")]
    NotFound(String),
}

fn invalid(s: impl Into<String>) -> TaskError {
    TaskError::Invalid(s.into())
}

pub(crate) fn conflict(s: impl Into<String>) -> TaskError {
    TaskError::Conflict(s.into())
}

/// Where a task stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    /// Being worked on.
    Open,
    /// Stopped by the operator: the coordinator can change nothing.
    Paused,
    /// The coordinator says it is finished; the operator closes or reopens it.
    Review,
    /// Finished.
    Closed,
    /// Abandoned.
    Cancelled,
}

impl TaskState {
    /// Whether the task is over.
    pub fn is_final(self) -> bool {
        matches!(self, Self::Closed | Self::Cancelled)
    }
}

/// Where a subtask stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubtaskState {
    /// Nobody has it.
    Pending,
    /// Its owner is on it.
    InProgress,
    /// Its owner stopped for a while.
    Paused,
    /// Finished.
    Done,
    /// Abandoned.
    Cancelled,
}

impl SubtaskState {
    /// Whether an owner is working on it (or will resume it).
    pub fn is_active(self) -> bool {
        matches!(self, Self::InProgress | Self::Paused)
    }

    /// Whether it is over.
    pub fn is_final(self) -> bool {
        matches!(self, Self::Done | Self::Cancelled)
    }
}

/// What a note is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteKind {
    /// The owner's progress report.
    Progress,
    /// The owner's summary when it finished.
    Done,
    /// The coordinator's.
    Coordinator,
    /// An administrator's.
    Operator,
    /// koined's (a reassignment, a member who left).
    System,
    /// The owner's note when it handed the subtask back.
    Handoff,
}

/// A note on a subtask or a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// When.
    pub at: DateTime<Utc>,
    /// Who: an agent id, `admin:<name>` or `koined`.
    pub author: String,
    /// What it is.
    pub kind: NoteKind,
    /// Its text.
    pub text: String,
}

/// One piece of a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subtask {
    /// Number within the task, from 1.
    pub number: u32,
    /// Title, by the coordinator.
    pub title: String,
    /// What to do, by the coordinator.
    pub description: String,
    /// The coordinator that wrote it.
    pub written_by: AgentId,
    /// Capabilities its owner needs.
    #[serde(default)]
    pub requires: Vec<String>,
    /// Where it stands.
    pub state: SubtaskState,
    /// Who has it.
    #[serde(default)]
    pub owner: Option<AgentId>,
    /// Notes, oldest first.
    #[serde(default)]
    pub notes: Vec<Note>,
    /// The task's integration: its owner merges the work and pushes it.
    #[serde(default)]
    pub integration: bool,
    /// Its owner's worktree, as last reported.
    #[serde(default)]
    pub workspace: Option<Workspace>,
    /// The work last handed over or finished, as a git bundle.
    #[serde(default)]
    pub bundle: Option<Bundle>,
    /// Why it is paused, while it is.
    #[serde(default)]
    pub pause: Option<Pause>,
    /// When it was created.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
}

/// A task of a working group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    /// Id (`tk-` and 8 hex digits).
    pub id: String,
    /// Namespace of its group.
    pub namespace: Namespace,
    /// The group it was given to.
    pub group: GroupName,
    /// Title, by the operator.
    pub title: String,
    /// What to do, by the operator.
    pub description: String,
    /// Repository the work happens in (a URL or a name), if any.
    #[serde(default)]
    pub repo: String,
    /// Branch the work starts from, if any.
    #[serde(default)]
    pub base: String,
    /// Where it stands.
    pub state: TaskState,
    /// The coordinator's closing summary.
    #[serde(default)]
    pub summary: Option<Note>,
    /// Notes on the task (the operator's, koined's), oldest first.
    #[serde(default)]
    pub notes: Vec<Note>,
    /// Subtasks, by number.
    #[serde(default)]
    pub subtasks: Vec<Subtask>,
    /// When owned subtasks changed hands, for the hourly limit.
    #[serde(default)]
    pub reassigned_at: Vec<DateTime<Utc>>,
    /// When the operator last reopened it: subtasks from before count no
    /// more toward the limit.
    #[serde(default)]
    pub reopened_at: Option<DateTime<Utc>>,
    /// The administrator who wrote it.
    pub created_by: String,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Last change.
    pub updated_at: DateTime<Utc>,
}

/// The operator's input for a new task.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NewTask {
    /// Title.
    pub title: String,
    /// What to do.
    #[serde(default)]
    pub description: String,
    /// Repository, if any.
    #[serde(default)]
    pub repo: String,
    /// Base branch, if any.
    #[serde(default)]
    pub base: String,
}

/// The coordinator's input for a new subtask.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NewSubtask {
    /// Title.
    pub title: String,
    /// What to do.
    #[serde(default)]
    pub description: String,
    /// Capabilities the owner needs.
    #[serde(default)]
    pub requires: Vec<String>,
    /// The task's integration (needs `push`; one per task).
    #[serde(default)]
    pub integration: bool,
}

/// Checks free text: at most `max` bytes, no control characters but line
/// breaks and tabs. Returns it trimmed.
pub fn text(what: &str, s: &str, max: usize) -> Result<String, TaskError> {
    let s = s.trim();
    if s.len() > max {
        return Err(invalid(format!("{what} is longer than {max} bytes")));
    }
    if s.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
        return Err(invalid(format!("{what} holds control characters")));
    }
    Ok(s.to_owned())
}

/// Checks a required free text.
pub fn required(what: &str, s: &str, max: usize) -> Result<String, TaskError> {
    let s = text(what, s, max)?;
    if s.is_empty() {
        return Err(invalid(format!("{what} is required")));
    }
    Ok(s)
}

fn title(s: &str) -> Result<String, TaskError> {
    let s = required("the title", s, MAX_TITLE_CHARS * 4)?;
    if s.chars().count() > MAX_TITLE_CHARS || s.contains('\n') {
        return Err(invalid(format!(
            "the title is one line of at most {MAX_TITLE_CHARS} characters"
        )));
    }
    Ok(s)
}

/// Checks a branch name the way git does for the cases that matter here:
/// no leading `-`, no spaces, control characters, `..`, `~^:?*[\`, `@{`,
/// and no `.lock` ending. Empty means none.
pub fn branch(s: &str) -> Result<String, TaskError> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(String::new());
    }
    let bad = s.len() > MAX_REF
        || s.starts_with(['-', '/', '.'])
        || s.ends_with(['/', '.'])
        || s.ends_with(".lock")
        || s.contains("..")
        || s.contains("//")
        || s.contains("@{")
        || s.chars()
            .any(|c| c.is_control() || c.is_whitespace() || "~^:?*[\\".contains(c));
    if bad {
        return Err(invalid(format!("`{s}` is not a valid branch name")));
    }
    Ok(s.to_owned())
}

/// Checks a repository reference: one line without spaces.
pub fn repo(s: &str) -> Result<String, TaskError> {
    let s = s.trim();
    if s.len() > MAX_REF
        || s.starts_with('-')
        || s.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(invalid(
            "the repository is one word (a URL or a name) without spaces",
        ));
    }
    Ok(s.to_owned())
}

/// Checks a list of capabilities: known, sorted, without repeats.
pub fn capabilities(list: &[String]) -> Result<Vec<String>, TaskError> {
    let mut out = BTreeSet::new();
    for c in list {
        let c = c.trim();
        if !CAPABILITIES.contains(&c) {
            return Err(invalid(format!(
                "unknown capability `{c}`: one of {}",
                CAPABILITIES.join(", ")
            )));
        }
        out.insert(c.to_owned());
    }
    Ok(out.into_iter().collect())
}

/// A new task id.
pub fn new_id() -> String {
    format!("tk-{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
}

/// Splits a subtask id (`<task>-<number>`).
pub fn split_subtask_id(id: &str) -> Result<(&str, u32), TaskError> {
    // Digits only, no leading zero: one spelling per subtask.
    let number = |n: &str| {
        (!n.starts_with('0') && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            .then(|| n.parse().ok())
            .flatten()
    };
    id.rsplit_once('-')
        .and_then(|(task, n)| Some((task, number(n)?)))
        .filter(|(task, _)| task.starts_with("tk-"))
        .ok_or_else(|| invalid(format!("`{id}` is not a subtask id")))
}

/// Facts about an agent that decide whether it can take a subtask, from
/// storage and its card.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Candidate {
    /// The agent.
    pub id: Option<AgentId>,
    /// Enabled and a member of the task's group.
    pub member: bool,
    /// Its bridge is connected.
    pub online: bool,
    /// Paused for quota.
    pub paused: bool,
    /// What the operator lets it do.
    pub capabilities: Vec<String>,
    /// The subtask it is on now, in any task.
    pub active: Option<String>,
}

impl Candidate {
    /// Why it cannot take `subtask`, if it cannot.
    pub fn refusal(&self, subtask: &str, requires: &[String]) -> Option<String> {
        let who = self
            .id
            .as_ref()
            .map_or_else(String::new, ToString::to_string);
        if !self.member {
            return Some(format!(
                "{who} is not an enabled member of the task's group"
            ));
        }
        if !self.online {
            return Some(format!("{who} is not connected"));
        }
        if self.paused {
            return Some(format!("{who} is paused for quota"));
        }
        if let Some(active) = self.active.as_deref().filter(|a| *a != subtask) {
            return Some(format!("{who} already has subtask {active}; one at a time"));
        }
        let missing: Vec<&str> = requires
            .iter()
            .filter(|r| !self.capabilities.contains(r))
            .map(String::as_str)
            .collect();
        if !missing.is_empty() {
            return Some(format!(
                "{who} lacks the capabilities {}",
                missing.join(", ")
            ));
        }
        None
    }
}

impl Task {
    /// A new open task for `group`.
    pub fn new(
        id: String,
        namespace: Namespace,
        group: GroupName,
        input: &NewTask,
        by: &str,
        now: DateTime<Utc>,
    ) -> Result<Self, TaskError> {
        Ok(Self {
            id,
            namespace,
            group,
            title: title(&input.title)?,
            description: text("the description", &input.description, MAX_TASK_TEXT)?,
            repo: repo(&input.repo)?,
            base: branch(&input.base)?,
            state: TaskState::Open,
            summary: None,
            notes: Vec::new(),
            subtasks: Vec::new(),
            reassigned_at: Vec::new(),
            reopened_at: None,
            created_by: by.to_owned(),
            created_at: now,
            updated_at: now,
        })
    }

    /// Id of subtask `number`.
    pub fn subtask_id(&self, number: u32) -> String {
        format!("{}-{number}", self.id)
    }

    /// Subtask `number`.
    pub fn subtask(&self, number: u32) -> Result<&Subtask, TaskError> {
        self.subtasks
            .iter()
            .find(|s| s.number == number)
            .ok_or_else(|| TaskError::NotFound(format!("no subtask {}", self.subtask_id(number))))
    }

    pub(crate) fn subtask_mut(&mut self, number: u32) -> Result<&mut Subtask, TaskError> {
        let id = self.subtask_id(number);
        self.subtasks
            .iter_mut()
            .find(|s| s.number == number)
            .ok_or_else(|| TaskError::NotFound(format!("no subtask {id}")))
    }

    /// The subtask `owner` is working on in this task.
    pub fn active_of(&self, owner: &AgentId) -> Option<&Subtask> {
        self.subtasks
            .iter()
            .find(|s| s.state.is_active() && s.owner.as_ref() == Some(owner))
    }

    fn must_be(&self, state: TaskState, doing: &str) -> Result<(), TaskError> {
        if self.state != state {
            return Err(conflict(format!(
                "task {} is {}; cannot {doing}",
                self.id,
                state_name(self.state)
            )));
        }
        Ok(())
    }

    /// The coordinator adds a subtask. Returns its number.
    pub fn add_subtask(
        &mut self,
        by: &AgentId,
        input: &NewSubtask,
        limits: &TaskLimits,
        now: DateTime<Utc>,
    ) -> Result<u32, TaskError> {
        self.must_be(TaskState::Open, "add subtasks")?;
        // Cancelled subtasks do not count, nor those from before the last
        // reopening; the total still has a ceiling, so creating and
        // cancelling in a loop stops.
        let since = self.reopened_at.unwrap_or(self.created_at);
        let counted = self
            .subtasks
            .iter()
            .filter(|s| s.created_at >= since && s.state != SubtaskState::Cancelled)
            .count();
        if counted >= limits.subtasks_per_task {
            return Err(conflict(format!(
                "task {} already has {} subtasks, the most allowed; cancel one that is not needed",
                self.id, limits.subtasks_per_task
            )));
        }
        if self.subtasks.len() >= limits.subtasks_per_task * TOTAL_SUBTASKS_FACTOR {
            return Err(conflict(format!(
                "task {} has had {} subtasks, the most it can keep",
                self.id,
                self.subtasks.len()
            )));
        }
        let number = self.subtasks.iter().map(|s| s.number).max().unwrap_or(0) + 1;
        let mut requires = capabilities(&input.requires)?;
        if input.integration {
            if self
                .subtasks
                .iter()
                .any(|s| s.integration && s.state != SubtaskState::Cancelled)
            {
                return Err(conflict(format!(
                    "task {} already has an integration subtask",
                    self.id
                )));
            }
            if !requires.iter().any(|c| c == "push") {
                requires.push("push".into());
                requires.sort();
            }
        }
        self.subtasks.push(Subtask {
            number,
            title: title(&input.title)?,
            description: required("the description", &input.description, MAX_TEXT)?,
            written_by: by.clone(),
            requires,
            state: SubtaskState::Pending,
            owner: None,
            notes: Vec::new(),
            integration: input.integration,
            workspace: None,
            bundle: None,
            pause: None,
            created_at: now,
            updated_at: now,
        });
        self.updated_at = now;
        Ok(number)
    }

    /// The coordinator gives subtask `number` to `to`, who must be able to
    /// take it (see [`Candidate::refusal`]). Returns the previous owner.
    pub fn assign(
        &mut self,
        number: u32,
        to: &AgentId,
        candidate: &Candidate,
        limits: &TaskLimits,
        now: DateTime<Utc>,
    ) -> Result<Option<AgentId>, TaskError> {
        self.must_be(TaskState::Open, "assign subtasks")?;
        let id = self.subtask_id(number);
        let sub = self.subtask(number)?;
        if sub.state.is_final() {
            return Err(conflict(format!("subtask {id} is already over")));
        }
        if sub.owner.as_ref() == Some(to) {
            return Err(conflict(format!("{to} already has subtask {id}")));
        }
        if let Some(reason) = candidate.refusal(&id, &sub.requires) {
            return Err(conflict(reason));
        }
        let changes_hands = sub.owner.is_some();
        if changes_hands {
            self.reassigned_at.retain(|at| now - *at < REASSIGN_WINDOW);
            if self.reassigned_at.len() >= limits.reassignments_per_hour {
                return Err(conflict(format!(
                    "task {} reached {} reassignments in the last hour",
                    self.id, limits.reassignments_per_hour
                )));
            }
            self.reassigned_at.push(now);
        }
        let sub = self.subtask_mut(number)?;
        let previous = sub.owner.replace(to.clone());
        sub.state = SubtaskState::InProgress;
        sub.pause = None;
        sub.updated_at = now;
        let text = match &previous {
            Some(p) => format!("reassigned from {p} to {to}"),
            None => format!("assigned to {to}"),
        };
        sub.notes.push(Note {
            at: now,
            author: "koined".into(),
            kind: NoteKind::System,
            text,
        });
        self.updated_at = now;
        Ok(previous)
    }

    /// koined gives subtask `number` to `to` by its fixed rules, with no
    /// acting coordinator: [`Self::assign`], and the note says so.
    pub fn assign_by_rules(
        &mut self,
        number: u32,
        to: &AgentId,
        candidate: &Candidate,
        limits: &TaskLimits,
        now: DateTime<Utc>,
    ) -> Result<Option<AgentId>, TaskError> {
        let previous = self.assign(number, to, candidate, limits, now)?;
        if let Some(note) = self.subtask_mut(number)?.notes.last_mut() {
            note.text
                .push_str(" by koined's fixed rules: no coordinator was available");
        }
        Ok(previous)
    }

    fn owned_by(&mut self, number: u32, owner: &AgentId) -> Result<&mut Subtask, TaskError> {
        if self.state.is_final() {
            return Err(conflict(format!(
                "task {} is {}",
                self.id,
                state_name(self.state)
            )));
        }
        let id = self.subtask_id(number);
        let sub = self.subtask_mut(number)?;
        if sub.owner.as_ref() != Some(owner) || !sub.state.is_active() {
            return Err(TaskError::Forbidden(format!(
                "subtask {id} is not yours to work on"
            )));
        }
        Ok(sub)
    }

    /// Owners of subtasks being worked on, with the subtask's id.
    pub fn working(&self) -> Vec<(AgentId, String)> {
        self.subtasks
            .iter()
            .filter(|s| s.state.is_active())
            .filter_map(|s| s.owner.clone().map(|o| (o, self.subtask_id(s.number))))
            .collect()
    }

    /// The owner reports progress, and where its work is.
    pub fn progress(
        &mut self,
        number: u32,
        owner: &AgentId,
        note: &str,
        workspace: Option<Workspace>,
        now: DateTime<Utc>,
    ) -> Result<(), TaskError> {
        let text = required("the note", note, MAX_TEXT)?;
        let sub = self.owned_by(number, owner)?;
        if workspace.is_some() {
            sub.workspace = workspace;
        }
        // koined's own notes (pauses, assignments) do not count.
        if sub
            .notes
            .iter()
            .filter(|n| n.kind != NoteKind::System)
            .count()
            >= MAX_NOTES
        {
            return Err(conflict(format!(
                "the subtask has {MAX_NOTES} notes, the most kept; finish it or hand it back"
            )));
        }
        sub.notes.push(Note {
            at: now,
            author: owner.to_string(),
            kind: NoteKind::Progress,
            text,
        });
        sub.updated_at = now;
        self.updated_at = now;
        Ok(())
    }

    /// The owner finishes subtask `number` with a summary. Returns whether
    /// every subtask is over now.
    pub fn complete(
        &mut self,
        number: u32,
        owner: &AgentId,
        summary: &str,
        workspace: Option<Workspace>,
        bundle: Option<Bundle>,
        now: DateTime<Utc>,
    ) -> Result<bool, TaskError> {
        let text = required("the summary", summary, MAX_TEXT)?;
        // Progress notes stay allowed: they record where the work stopped.
        if self.state == TaskState::Paused {
            return Err(conflict(format!(
                "task {} is paused by the operator; record where you are with report_progress and wait until it is resumed",
                self.id
            )));
        }
        let sub = self.owned_by(number, owner)?;
        sub.state = SubtaskState::Done;
        sub.pause = None;
        if workspace.is_some() {
            sub.workspace = workspace;
        }
        if bundle.is_some() {
            sub.bundle = bundle;
        }
        sub.notes.push(Note {
            at: now,
            author: owner.to_string(),
            kind: NoteKind::Done,
            text,
        });
        sub.updated_at = now;
        self.updated_at = now;
        Ok(self.all_over())
    }

    /// The owner gives subtask `number` back to the coordinator with a
    /// note, and the work so far as a bundle when there is any.
    pub fn hand_off(
        &mut self,
        number: u32,
        owner: &AgentId,
        note: &str,
        bundle: Option<Bundle>,
        now: DateTime<Utc>,
    ) -> Result<(), TaskError> {
        let text = required("the note", note, MAX_TEXT)?;
        let sub = self.owned_by(number, owner)?;
        sub.state = SubtaskState::Pending;
        sub.owner = None;
        sub.workspace = None;
        sub.pause = None;
        if bundle.is_some() {
            sub.bundle = bundle;
        }
        sub.notes.push(Note {
            at: now,
            author: owner.to_string(),
            kind: NoteKind::Handoff,
            text,
        });
        sub.updated_at = now;
        self.updated_at = now;
        Ok(())
    }

    /// The task's integration subtask `owner` is working on.
    pub fn integration_of(&self, owner: &AgentId) -> Option<&Subtask> {
        self.subtasks
            .iter()
            .find(|s| s.integration && s.state.is_active() && s.owner.as_ref() == Some(owner))
    }

    /// Records that the owner of integration subtask `number` pushed
    /// `commit` to `repo`.
    pub fn record_push(
        &mut self,
        number: u32,
        owner: &AgentId,
        commit: &str,
        now: DateTime<Utc>,
    ) -> Result<(), TaskError> {
        let commit = work::commit("the pushed commit", commit)?;
        let target = format!("{} {}", self.repo, integration_branch(&self.id));
        let sub = self.owned_by(number, owner)?;
        if !sub.integration {
            return Err(TaskError::Forbidden(
                "only the integration subtask pushes".into(),
            ));
        }
        sub.notes.push(Note {
            at: now,
            author: "koined".into(),
            kind: NoteKind::System,
            text: format!("{owner} pushed {commit} to {target}, approved by the operator."),
        });
        sub.updated_at = now;
        self.updated_at = now;
        Ok(())
    }

    /// Whether every subtask is done or cancelled (and there is one).
    pub fn all_over(&self) -> bool {
        !self.subtasks.is_empty() && self.subtasks.iter().all(|s| s.state.is_final())
    }

    /// Cancels subtask `number` (the coordinator, or the operator). Returns
    /// the owner it had.
    pub fn cancel_subtask(
        &mut self,
        number: u32,
        author: &str,
        kind: NoteKind,
        reason: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<AgentId>, TaskError> {
        if kind == NoteKind::Coordinator {
            self.must_be(TaskState::Open, "cancel subtasks")?;
        } else if self.state.is_final() {
            return Err(conflict(format!(
                "task {} is {}",
                self.id,
                state_name(self.state)
            )));
        }
        let text = required("the reason", reason, MAX_TEXT)?;
        let id = self.subtask_id(number);
        let sub = self.subtask_mut(number)?;
        if sub.state.is_final() {
            return Err(conflict(format!("subtask {id} is already over")));
        }
        sub.state = SubtaskState::Cancelled;
        sub.pause = None;
        sub.notes.push(Note {
            at: now,
            author: author.to_owned(),
            kind,
            text,
        });
        sub.updated_at = now;
        let owner = sub.owner.clone();
        self.updated_at = now;
        Ok(owner)
    }

    /// Puts back subtasks whose owner can no longer work on them (left the
    /// group, disabled): they wait for the coordinator again. Returns the
    /// numbers freed.
    pub fn free_owners(
        &mut self,
        still_member: impl Fn(&AgentId) -> bool,
        now: DateTime<Utc>,
    ) -> Vec<u32> {
        let mut freed = Vec::new();
        for sub in &mut self.subtasks {
            let Some(owner) = sub.owner.clone() else {
                continue;
            };
            if sub.state.is_active() && !still_member(&owner) {
                sub.state = SubtaskState::Pending;
                sub.owner = None;
                sub.pause = None;
                sub.notes.push(Note {
                    at: now,
                    author: "koined".into(),
                    kind: NoteKind::System,
                    text: format!(
                        "{owner} is no longer an enabled member of the group; back to pending"
                    ),
                });
                sub.updated_at = now;
                freed.push(sub.number);
            }
        }
        if !freed.is_empty() {
            self.updated_at = now;
        }
        freed
    }

    /// The coordinator says the task is finished: every subtask must be
    /// over. The operator reviews it.
    pub fn submit(
        &mut self,
        by: &AgentId,
        summary: &str,
        now: DateTime<Utc>,
    ) -> Result<(), TaskError> {
        self.must_be(TaskState::Open, "submit it for review")?;
        let text = required("the summary", summary, MAX_TEXT)?;
        if let Some(s) = self.subtasks.iter().find(|s| !s.state.is_final()) {
            return Err(conflict(format!(
                "subtask {} is still {}; finish or cancel it first",
                self.subtask_id(s.number),
                subtask_state_name(s.state)
            )));
        }
        self.summary = Some(Note {
            at: now,
            author: by.to_string(),
            kind: NoteKind::Coordinator,
            text,
        });
        self.state = TaskState::Review;
        self.updated_at = now;
        Ok(())
    }

    /// An administrator moves the task: pause (`open` → `paused`), resume
    /// (`paused` → `open`), close (`review` → `closed`), reopen (`review` →
    /// `open`, with a note for the coordinator) or cancel (any state but
    /// the final ones; active subtasks are cancelled). Returns the owners
    /// whose subtask was cancelled.
    pub fn operator(
        &mut self,
        action: OperatorAction,
        by: &str,
        note: &str,
        now: DateTime<Utc>,
    ) -> Result<Vec<AgentId>, TaskError> {
        let note = text("the note", note, MAX_TEXT)?;
        let (from, to): (&[TaskState], TaskState) = match action {
            OperatorAction::Pause => (&[TaskState::Open], TaskState::Paused),
            OperatorAction::Resume => (&[TaskState::Paused], TaskState::Open),
            OperatorAction::Close => (&[TaskState::Review], TaskState::Closed),
            OperatorAction::Reopen => (&[TaskState::Review], TaskState::Open),
            OperatorAction::Cancel => (
                &[TaskState::Open, TaskState::Paused, TaskState::Review],
                TaskState::Cancelled,
            ),
        };
        if !from.contains(&self.state) {
            return Err(conflict(format!(
                "task {} is {}; cannot {}",
                self.id,
                state_name(self.state),
                action.verb()
            )));
        }
        if action == OperatorAction::Reopen && note.is_empty() {
            return Err(invalid("say what is missing: the coordinator reads it"));
        }
        let mut stopped = Vec::new();
        if to == TaskState::Cancelled {
            for sub in &mut self.subtasks {
                if !sub.state.is_final() {
                    if let Some(owner) = sub.owner.clone().filter(|_| sub.state.is_active()) {
                        stopped.push(owner);
                    }
                    sub.state = SubtaskState::Cancelled;
                    sub.updated_at = now;
                }
            }
        }
        if !note.is_empty() {
            self.notes.push(Note {
                at: now,
                author: format!("admin:{by}"),
                kind: NoteKind::Operator,
                text: note,
            });
        }
        if action == OperatorAction::Reopen {
            self.reopened_at = Some(now);
        }
        self.state = to;
        self.updated_at = now;
        Ok(stopped)
    }
}

/// Ceiling of all the subtasks a task keeps, cancelled and from earlier
/// rounds included, as a multiple of the per-round limit.
pub const TOTAL_SUBTASKS_FACTOR: usize = 4;

/// What an administrator does to a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorAction {
    /// Stop the coordinator.
    Pause,
    /// Let it go on.
    Resume,
    /// Accept the review.
    Close,
    /// Reject the review.
    Reopen,
    /// Abandon it.
    Cancel,
}

impl OperatorAction {
    fn verb(self) -> &'static str {
        match self {
            Self::Pause => "pause it",
            Self::Resume => "resume it",
            Self::Close => "close it",
            Self::Reopen => "reopen it",
            Self::Cancel => "cancel it",
        }
    }
}

/// Name of a task state, as serialized.
pub fn state_name(s: TaskState) -> &'static str {
    match s {
        TaskState::Open => "open",
        TaskState::Paused => "paused",
        TaskState::Review => "review",
        TaskState::Closed => "closed",
        TaskState::Cancelled => "cancelled",
    }
}

/// Name of a subtask state, as serialized.
pub fn subtask_state_name(s: SubtaskState) -> &'static str {
    match s {
        SubtaskState::Pending => "pending",
        SubtaskState::InProgress => "in_progress",
        SubtaskState::Paused => "paused",
        SubtaskState::Done => "done",
        SubtaskState::Cancelled => "cancelled",
    }
}

/// Who coordinates a group's tasks: the operator names a coordinator and,
/// optionally, a substitute.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coordinators {
    /// The coordinator.
    #[serde(default)]
    pub coordinator: Option<AgentId>,
    /// Who takes over while the coordinator is offline or paused.
    #[serde(default)]
    pub substitute: Option<AgentId>,
}

impl Coordinators {
    /// The one coordinating now: the first of coordinator and substitute
    /// that `available` accepts.
    pub fn current(&self, available: impl Fn(&AgentId) -> bool) -> Option<&AgentId> {
        [&self.coordinator, &self.substitute]
            .into_iter()
            .flatten()
            .find(|id| available(id))
    }
}

#[cfg(test)]
mod tests;
