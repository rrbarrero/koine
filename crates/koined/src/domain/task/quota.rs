//! Subtasks whose owner runs out of client quota: paused, given to someone
//! else, or back to their owner once the quota returns.

use chrono::{DateTime, Utc};
use koine_protocol::AgentId;
use serde::{Deserialize, Serialize};

use super::{Note, NoteKind, SubtaskState, Task, TaskError, conflict};

/// Why a subtask is paused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseReason {
    /// Its owner is out of quota; the coordinator decides.
    Quota,
    /// Its owner is out of quota and nobody else can take it.
    NoOneAvailable,
    /// Its owner is out of quota and the task used its reassignments for
    /// the hour.
    ReassignmentLimit,
}

/// A subtask's pause.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pause {
    /// Why.
    pub reason: PauseReason,
    /// When its owner's quota resets, if known.
    #[serde(default)]
    pub until: Option<DateTime<Utc>>,
    /// Since when.
    pub since: DateTime<Utc>,
    /// Whether the coordinator was told someone can take it now.
    #[serde(default)]
    pub told: bool,
}

fn system(text: String, now: DateTime<Utc>) -> Note {
    Note {
        at: now,
        author: "koined".into(),
        kind: NoteKind::System,
        text,
    }
}

impl Task {
    /// Pauses subtask `number`: its owner is out of quota until `until`.
    /// `false` when it is not in progress.
    pub fn pause_for_quota(
        &mut self,
        number: u32,
        until: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Result<bool, TaskError> {
        let sub = self.subtask_mut(number)?;
        let Some(owner) = sub.owner.clone() else {
            return Ok(false);
        };
        if sub.state != SubtaskState::InProgress {
            return Ok(false);
        }
        sub.state = SubtaskState::Paused;
        sub.pause = Some(Pause {
            reason: PauseReason::Quota,
            until,
            since: now,
            told: false,
        });
        let when = until.map_or_else(String::new, |u| format!(" until {} UTC", u.format("%H:%M")));
        sub.notes.push(system(
            format!("paused: {owner} is out of quota{when}"),
            now,
        ));
        sub.updated_at = now;
        self.updated_at = now;
        Ok(true)
    }

    /// Whether the task can still change a subtask's owner this hour.
    pub fn can_reassign(&self, limits: &super::TaskLimits, now: DateTime<Utc>) -> bool {
        self.reassigned_at
            .iter()
            .filter(|at| now - **at < super::REASSIGN_WINDOW)
            .count()
            < limits.reassignments_per_hour
    }

    /// Paused subtask `number` cannot move to someone else (`reason`): it
    /// waits for its owner. Returns whether that is news.
    pub fn waits(
        &mut self,
        number: u32,
        reason: PauseReason,
        now: DateTime<Utc>,
    ) -> Result<bool, TaskError> {
        let id = self.subtask_id(number);
        let sub = self.subtask_mut(number)?;
        let Some(pause) = sub
            .pause
            .as_mut()
            .filter(|_| sub.state == SubtaskState::Paused)
        else {
            return Err(conflict(format!("subtask {id} is not paused for quota")));
        };
        if pause.reason == reason {
            return Ok(false);
        }
        pause.reason = reason;
        pause.told = false;
        let text = match reason {
            PauseReason::ReassignmentLimit => {
                "the task used its reassignments for this hour; it waits for its owner or the next hour"
            }
            _ => "no other member can take it now; it waits for its owner",
        };
        sub.notes.push(system(text.into(), now));
        sub.updated_at = now;
        self.updated_at = now;
        Ok(true)
    }

    /// The coordinator was told someone can take paused subtask `number`.
    pub fn told_coordinator(&mut self, number: u32) -> Result<(), TaskError> {
        if let Some(p) = self.subtask_mut(number)?.pause.as_mut() {
            p.told = true;
        }
        Ok(())
    }

    /// Subtask `number`, paused for quota and still with `owner`, goes on:
    /// its owner has quota again. `false` when that is not the case.
    pub fn resume_after_quota(
        &mut self,
        number: u32,
        owner: &AgentId,
        now: DateTime<Utc>,
    ) -> Result<bool, TaskError> {
        let sub = self.subtask_mut(number)?;
        if sub.state != SubtaskState::Paused
            || sub.pause.is_none()
            || sub.owner.as_ref() != Some(owner)
        {
            return Ok(false);
        }
        sub.state = SubtaskState::InProgress;
        sub.pause = None;
        sub.notes.push(system(
            format!("{owner} has quota again; back in progress"),
            now,
        ));
        sub.updated_at = now;
        self.updated_at = now;
        Ok(true)
    }
}
