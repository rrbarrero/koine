//! Work on group tasks that moves between agents: the owner's worktree,
//! the bundle it leaves when it hands a subtask over or finishes it, the
//! next owner (or the integration) taking that bundle in, and the
//! integration push the operator approves.
//!
//! koined keeps the record (who has what, which bundle, its digest); this
//! side runs git where the agent works.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use koine_protocol::{AgentIdentity, Attachment, AttachmentKey, FileName, MessageId, Sha256};
use serde_json::{Value, json};

use crate::ports::{BlobStore, GitState, OperatorAnswer, OperatorApproval, Repo, TaskApi};

/// How long the bridge waits for the operator to approve a push.
pub const PUSH_WAIT: Duration = Duration::from_secs(590);
/// Tool name the panel shows for a push.
pub use koine_protocol::approval::PUSH_TOOL;

/// The agent's side of work between agents.
pub struct TaskWork {
    tasks: Arc<dyn TaskApi>,
    blobs: Option<Arc<dyn BlobStore>>,
    repo: Result<Arc<dyn Repo>, String>,
    approval: Option<Arc<dyn OperatorApproval>>,
    me: AgentIdentity,
    scratch: PathBuf,
}

/// A subtask as koined shows it to a member.
struct Sub {
    id: String,
    task: String,
    group: String,
    base: String,
    state: String,
    yours: bool,
    integration: bool,
    bundle: Option<Value>,
}

fn field<'a>(v: &'a Value, path: &[&str]) -> &'a Value {
    path.iter().fold(v, |v, k| &v[*k])
}

fn text(v: &Value, path: &[&str]) -> String {
    field(v, path).as_str().unwrap_or_default().to_owned()
}

impl TaskWork {
    /// Work through koined (`tasks`, `blobs`) in the repository `repo`
    /// (or why there is none); pushes asked through `approval`. Bundles
    /// pass through `scratch`.
    pub fn new(
        tasks: Arc<dyn TaskApi>,
        blobs: Option<Arc<dyn BlobStore>>,
        repo: Result<Arc<dyn Repo>, String>,
        approval: Option<Arc<dyn OperatorApproval>>,
        me: AgentIdentity,
        scratch: PathBuf,
    ) -> Self {
        Self {
            tasks,
            blobs,
            repo,
            approval,
            me,
            scratch,
        }
    }

    fn repo(&self) -> anyhow::Result<&Arc<dyn Repo>> {
        self.repo.as_ref().map_err(|e| anyhow!("{e}"))
    }

    fn blobs(&self) -> anyhow::Result<&Arc<dyn BlobStore>> {
        self.blobs
            .as_ref()
            .context("this bridge has no attachments: work cannot travel")
    }

    async fn sub(&self, id: &str) -> anyhow::Result<Sub> {
        let v = self.tasks.get(&["subtasks", id]).await?;
        Ok(Sub {
            id: id.to_owned(),
            task: text(&v, &["task", "id"]),
            group: text(&v, &["task", "group"]),
            base: text(&v, &["task", "base"]),
            state: text(&v, &["state"]),
            yours: field(&v, &["yours"]).as_bool().unwrap_or(false),
            integration: field(&v, &["work", "integration"])
                .as_bool()
                .unwrap_or(false),
            bundle: Some(field(&v, &["work", "bundle"]).clone()).filter(|b| b.is_object()),
        })
    }

    /// Reads the worktree at `path` for subtask `sub`.
    async fn read(&self, sub: &Sub, path: &Path) -> anyhow::Result<GitState> {
        if sub.base.is_empty() {
            bail!(
                "task {} names no base branch: there is no git work to track",
                sub.task
            );
        }
        let state = self.repo()?.read(path, &sub.base).await?;
        let prefix = format!("koine/{}/", sub.task);
        if !state.branch.starts_with(&prefix) {
            bail!(
                "the worktree is on branch {}; work on task {} goes on a branch under {prefix}",
                state.branch,
                sub.task
            );
        }
        Ok(state)
    }

    fn workspace(state: &GitState) -> Value {
        json!({
            "path": state.path.to_string_lossy(),
            "branch": state.branch,
            "base": state.base,
            "head": state.head,
        })
    }

    /// Bundles the work of `state` for `sub` and sends it to the task's
    /// group. `None` when there are no commits to send.
    async fn send_bundle(&self, sub: &Sub, state: &GitState) -> anyhow::Result<Option<Value>> {
        if state.dirty {
            bail!(
                "{} has changes not committed: commit them on {} first, so they travel",
                state.path.display(),
                state.branch
            );
        }
        if state.head == state.base {
            return Ok(None);
        }
        let blobs = self.blobs()?;
        let dir = Scratch::new(&self.scratch)?;
        let file = dir.path().join(format!("{}.bundle", sub.id));
        self.repo()?.bundle(state, &file).await?;
        let id = MessageId::parse(uuid::Uuid::new_v4().simple().to_string())?;
        let group = koine_protocol::GroupName::parse(sub.group.clone())?;
        let sent = blobs
            .upload(&id, None, Some(&group), std::slice::from_ref(&file))
            .await
            .context("cannot send the bundle (attachments hold at most 25 MiB)")?;
        let att = sent.first().context("the bundle was not stored")?;
        Ok(Some(json!({
            "key": att.key.to_string(),
            "branch": state.branch,
            "base": state.base,
            "head": state.head,
        })))
    }

    /// `report_progress`: a note, and where the work is when `worktree` is
    /// given.
    pub async fn report(
        &self,
        id: &str,
        note: &str,
        worktree: Option<&Path>,
    ) -> anyhow::Result<Value> {
        let mut body = json!({ "note": note });
        if let Some(path) = worktree {
            let sub = self.sub(id).await?;
            let state = self.read(&sub, path).await?;
            body["workspace"] = Self::workspace(&state);
        }
        self.tasks.post(&["subtasks", id, "progress"], body).await?;
        Ok(json!({ "ok": true }))
    }

    /// `complete_subtask`, sending the work in `worktree` as a bundle.
    pub async fn complete(
        &self,
        id: &str,
        summary: &str,
        worktree: Option<&Path>,
    ) -> anyhow::Result<Value> {
        let mut body = json!({ "summary": summary });
        if let Some(path) = worktree {
            let sub = self.sub(id).await?;
            let state = self.read(&sub, path).await?;
            body["workspace"] = Self::workspace(&state);
            if let Some(b) = self.send_bundle(&sub, &state).await? {
                body["bundle"] = b;
            }
        }
        self.tasks
            .post(&["subtasks", id, "complete"], body.clone())
            .await?;
        Ok(json!({ "ok": true, "bundle": body.get("bundle") }))
    }

    /// `hand_off_subtask`, sending the work in `worktree` as a bundle.
    pub async fn hand_off(
        &self,
        id: &str,
        note: &str,
        worktree: Option<&Path>,
    ) -> anyhow::Result<Value> {
        let mut body = json!({ "note": note });
        if let Some(path) = worktree {
            let sub = self.sub(id).await?;
            let state = self.read(&sub, path).await?;
            if let Some(b) = self.send_bundle(&sub, &state).await? {
                body["bundle"] = b;
            }
        }
        self.tasks
            .post(&["subtasks", id, "hand-off"], body.clone())
            .await?;
        Ok(json!({ "ok": true, "bundle": body.get("bundle") }))
    }

    /// `receive_subtask_work`: takes in the last bundle of subtask `id`.
    /// Its owner gets a worktree to go on with it; the owner of the task's
    /// integration, a branch to merge once the subtask is done.
    pub async fn receive(&self, id: &str) -> anyhow::Result<Value> {
        let sub = self.sub(id).await?;
        let taking_over = sub.yours && matches!(sub.state.as_str(), "in_progress" | "paused");
        let integrating = !taking_over
            && sub.state == "done"
            && !sub.integration
            && self
                .tasks
                .get(&["tasks", &sub.task, "integration"])
                .await
                .is_ok();
        if !taking_over && !integrating {
            bail!(
                "subtask {id}'s work goes to its owner, or to the owner of the task's integration \
                 once it is done"
            );
        }
        let b = sub
            .bundle
            .as_ref()
            .with_context(|| format!("subtask {id} has no work handed over yet"))?;
        let (branch, base, head) = (text(b, &["branch"]), text(b, &["base"]), text(b, &["head"]));
        let repo = self.repo()?;
        // Decision 7: without the base commit, refuse (no fetching).
        if !repo.has_commit(&base).await {
            bail!(
                "this repository does not have {base}, the commit the work starts from: \
                 hand the subtask back so the coordinator picks someone who has it"
            );
        }
        let key = AttachmentKey::parse(&text(b, &["key"]))?;
        let att = Attachment {
            name: FileName::parse(key.name().as_str())?,
            key,
            size: field(b, &["size"]).as_u64().unwrap_or_default(),
            // koined's digest, not one from a message.
            sha256: Sha256::parse(text(b, &["sha256"]))?,
        };
        let dir = Scratch::new(&self.scratch)?;
        let (file, _) = self.blobs()?.fetch(&att, Some(dir.path())).await?;
        let incoming = format!("refs/koine/incoming/{id}");
        repo.take_in(&file, &branch, &base, &head, &incoming)
            .await?;
        if taking_over {
            let mine = format!(
                "koine/{}/{}-{}",
                sub.task,
                id_number(id),
                self.me.agent_id()
            );
            let path = repo.sibling(&format!("{id}-{}", self.me.agent_id()));
            repo.add_worktree(&path, &mine, &head).await?;
            let workspace = json!({
                "path": path.to_string_lossy(),
                "branch": mine,
                "base": base,
                "head": head,
            });
            self.tasks
                .post(
                    &["subtasks", id, "progress"],
                    json!({
                        "note": format!("Took in the work of {id} at {head}."),
                        "workspace": workspace,
                    }),
                )
                .await?;
            Ok(json!({ "worktree": path.to_string_lossy(), "branch": mine, "head": head }))
        } else {
            let name = format!("koine/{}/from-{}", sub.task, id_number(id));
            repo.branch_at(&name, &head).await?;
            Ok(json!({
                "branch": name,
                "head": head,
                "merge_into": format!("koine/{}/integration", sub.task),
            }))
        }
    }

    /// `push_integration`: asks the operator to approve pushing the exact
    /// commit of the task's integration branch, then pushes that commit.
    pub async fn push(&self, task: &str) -> anyhow::Result<Value> {
        let target = self.tasks.get(&["tasks", task, "integration"]).await?;
        let (repo_url, branch, subtask, title) = (
            text(&target, &["repo"]),
            text(&target, &["branch"]),
            text(&target, &["subtask"]),
            text(&target, &["title"]),
        );
        let repo = self.repo()?;
        let commit = repo.tip(&branch).await?;
        let approval = self
            .approval
            .as_ref()
            .context("this bridge cannot ask the operator: it has no signing key")?;
        // Where git would really push: refused if local config redirects it.
        repo.check_remote(&repo_url).await?;
        let summary =
            koine_protocol::approval::push_summary(task, &title, &commit, &repo_url, &branch);
        let cwd = repo.top().to_string_lossy().into_owned();
        let approved = match approval.ask(PUSH_TOOL, &summary, &cwd, PUSH_WAIT).await? {
            OperatorAnswer::Approved(id) => id,
            OperatorAnswer::Denied(reason) => bail!(
                "the operator denied the push{}",
                reason.map(|r| format!(": {r}")).unwrap_or_default()
            ),
            OperatorAnswer::None => bail!("the operator did not answer: nothing was pushed"),
        };
        // Exactly what was approved: if the branch moved, ask again.
        let now = repo.tip(&branch).await?;
        if now != commit {
            bail!(
                "{branch} moved from {commit} to {now} after the approval: nothing was pushed; \
                 call push_integration again"
            );
        }
        repo.push(&repo_url, &commit, &branch).await?;
        self.tasks
            .post(
                &["subtasks", &subtask, "pushed"],
                json!({ "commit": commit, "approval": approved }),
            )
            .await?;
        Ok(json!({ "pushed": commit, "to": repo_url, "branch": branch }))
    }
}

/// A private directory for one bundle, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(parent: &Path) -> anyhow::Result<Self> {
        let dir = parent.join(format!("koine-bundle-{}", uuid::Uuid::new_v4().simple()));
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
            .create(&dir)
            .with_context(|| format!("cannot create {}", dir.display()))?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `3` from `tk-0a1b2c3d-3`.
fn id_number(id: &str) -> &str {
    id.rsplit_once('-').map_or(id, |(_, n)| n)
}

#[cfg(test)]
#[path = "task_work/tests.rs"]
mod tests;
