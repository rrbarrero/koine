//! Where an owner's work is (its git worktree) and the work handed over as
//! a git bundle. The bridge reads git; koined checks what it reports.

use chrono::{DateTime, Utc};
use koine_protocol::AgentId;
use serde::{Deserialize, Serialize};

use super::{MAX_REF, TaskError, branch, invalid};

/// Longest worktree path.
pub const MAX_PATH: usize = 1024;
/// Longest host name.
pub const MAX_HOST: usize = 255;

/// The owner's git worktree, as its bridge read it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    /// Host of the agent's card.
    pub host: String,
    /// Absolute path of the worktree.
    pub path: String,
    /// Branch checked out, under `koine/<task>/`.
    pub branch: String,
    /// Commit the work starts from.
    pub base: String,
    /// Commit checked out.
    pub head: String,
    /// When it was read.
    pub at: DateTime<Utc>,
}

/// Work handed over: a git bundle of `base..head` in an attachment of the
/// task's group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bundle {
    /// Attachment key.
    pub key: String,
    /// Its digest, as koined stored it.
    pub sha256: String,
    /// Its size.
    pub size: u64,
    /// Branch inside the bundle.
    pub branch: String,
    /// Commit the receiver must already have.
    pub base: String,
    /// Commit the bundle brings.
    pub head: String,
    /// Who made it.
    pub by: AgentId,
    /// When.
    pub at: DateTime<Utc>,
}

/// What a bridge reports about a worktree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct WorkspaceInput {
    /// Absolute path.
    pub path: String,
    /// Branch checked out.
    pub branch: String,
    /// Commit the work starts from.
    pub base: String,
    /// Commit checked out.
    pub head: String,
}

/// The attachment of a bundle, as a bridge reports it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct BundleInput {
    /// Attachment key.
    pub key: String,
    /// Branch inside the bundle.
    pub branch: String,
    /// Commit the receiver must already have.
    pub base: String,
    /// Commit the bundle brings.
    pub head: String,
}

/// A full commit id: 40 (SHA-1) or 64 (SHA-256) lowercase hex digits.
pub fn commit(what: &str, s: &str) -> Result<String, TaskError> {
    let ok =
        matches!(s.len(), 40 | 64) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !ok {
        return Err(invalid(format!("{what} must be a full commit id")));
    }
    Ok(s.to_owned())
}

/// Branches of task `task` live under this prefix.
pub fn branch_prefix(task: &str) -> String {
    format!("koine/{task}/")
}

/// The one branch the integration pushes.
pub fn integration_branch(task: &str) -> String {
    format!("koine/{task}/integration")
}

/// A branch of task `task`: valid and under `koine/<task>/`.
pub fn work_branch(task: &str, s: &str) -> Result<String, TaskError> {
    let b = branch(s)?;
    let prefix = branch_prefix(task);
    if b.len() <= prefix.len() || !b.starts_with(&prefix) {
        return Err(invalid(format!(
            "work on task {task} goes on a branch under `{prefix}`, not `{s}`"
        )));
    }
    Ok(b)
}

impl WorkspaceInput {
    /// Checks it for task `task` on `host`.
    pub fn check(
        &self,
        task: &str,
        host: &str,
        now: DateTime<Utc>,
    ) -> Result<Workspace, TaskError> {
        let path = self.path.trim();
        if !path.starts_with('/') || path.len() > MAX_PATH || path.chars().any(char::is_control) {
            return Err(invalid("the worktree must be an absolute path"));
        }
        if host.is_empty() || host.len() > MAX_HOST {
            return Err(invalid("the agent's card has no host"));
        }
        Ok(Workspace {
            host: host.to_owned(),
            path: path.to_owned(),
            branch: work_branch(task, &self.branch)?,
            base: commit("the base commit", &self.base)?,
            head: commit("the head commit", &self.head)?,
            at: now,
        })
    }
}

impl BundleInput {
    /// Checks the git side for task `task`; koined adds the digest and size
    /// from its own attachment record.
    pub fn check(&self, task: &str) -> Result<(), TaskError> {
        if self.key.is_empty() || self.key.len() > MAX_REF * 2 {
            return Err(invalid("the bundle needs its attachment key"));
        }
        work_branch(task, &self.branch)?;
        commit("the base commit", &self.base)?;
        commit("the head commit", &self.head)?;
        if self.base == self.head {
            return Err(invalid("the bundle brings no commits"));
        }
        Ok(())
    }
}
