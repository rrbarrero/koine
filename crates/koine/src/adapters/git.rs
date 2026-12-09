//! git for group tasks: read a worktree, bundle its work, take in a bundle
//! from another agent and push the integration.
//!
//! A bundle is another agent's work: data, never trusted. Taking one in
//! runs git without hooks or fsmonitor, checks every object (fsck) and uses
//! no network. Every command runs with `GIT_TERMINAL_PROMPT=0`, so nothing
//! waits for a password.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, bail};
use async_trait::async_trait;
use tokio::process::Command;

use crate::ports::{GitState, Repo};

/// Options on every command: no fsmonitor daemon, no submodules, and no
/// transport that runs a command (the push remote comes from koined).
const SAFE: [&str; 6] = [
    "-c",
    "core.fsmonitor=false",
    "-c",
    "submodule.recurse=false",
    "-c",
    "protocol.ext.allow=never",
];
/// The first git that checks the objects of a bundle it fetches
/// (`fetch.fsckObjects`).
const MIN_GIT: (u32, u32) = (2, 46);
/// Options when another agent's objects come in: no hooks, every object
/// checked.
const UNTRUSTED: [&str; 6] = [
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "transfer.fsckObjects=true",
    "-c",
    "fetch.fsckObjects=true",
];

/// git in the repository the bridge was started in.
pub struct Git {
    /// The repository's common git directory (shared by its worktrees).
    common: PathBuf,
    /// Where the bridge runs.
    cwd: PathBuf,
}

async fn run(dir: &Path, args: &[&str], untrusted: bool) -> anyhow::Result<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(SAFE);
    if untrusted {
        cmd.args(UNTRUSTED);
    }
    cmd.args(args)
        // Only the options above: none passed in from the environment.
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let out = cmd
        .output()
        .await
        .with_context(|| format!("cannot run git {}", args.first().unwrap_or(&"")))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!(
            "git {} failed: {}",
            args.first().unwrap_or(&""),
            err.trim().lines().last().unwrap_or("no output")
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

async fn common_dir(dir: &Path) -> anyhow::Result<PathBuf> {
    let p = run(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        false,
    )
    .await?;
    Ok(std::fs::canonicalize(&p).unwrap_or_else(|_| PathBuf::from(p)))
}

/// `(2, 46)` from `git version 2.46.0` (or `2.50.1 (Apple Git-155)`).
fn version(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.strip_prefix("git version ")?.split(['.', ' ']);
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

impl Git {
    /// git in the repository at `cwd`, or an error if there is none or
    /// git is too old to check bundles.
    pub async fn open(cwd: &Path) -> anyhow::Result<Self> {
        let v = run(cwd, &["--version"], false).await?;
        match version(&v) {
            Some(found) if found >= MIN_GIT => {}
            _ => bail!(
                "{v} cannot check the work other agents send: group tasks need git {}.{} or later",
                MIN_GIT.0,
                MIN_GIT.1
            ),
        }
        let common = common_dir(cwd)
            .await
            .context("the agent does not run in a git repository")?;
        Ok(Self {
            common,
            cwd: cwd.to_owned(),
        })
    }

    /// `path`, if it is a worktree of this repository.
    async fn worktree(&self, path: &Path) -> anyhow::Result<PathBuf> {
        if !path.is_absolute() {
            bail!("the worktree must be an absolute path");
        }
        let same = common_dir(path)
            .await
            .ok()
            .is_some_and(|c| c == self.common);
        if !same {
            bail!(
                "{} is not a worktree of the repository the agent runs in",
                path.display()
            );
        }
        let top = run(path, &["rev-parse", "--show-toplevel"], false).await?;
        Ok(PathBuf::from(top))
    }

    /// The commit `base` (a branch) names: the remote's copy first.
    async fn base_commit(&self, dir: &Path, base: &str) -> anyhow::Result<String> {
        for r in [
            format!("refs/remotes/origin/{base}"),
            format!("refs/heads/{base}"),
        ] {
            if let Ok(c) = run(
                dir,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("{r}^{{commit}}"),
                ],
                false,
            )
            .await
            {
                return Ok(c);
            }
        }
        bail!("this repository has no branch `{base}`, the task's base")
    }
}

#[async_trait]
impl Repo for Git {
    async fn read(&self, path: &Path, base: &str) -> anyhow::Result<GitState> {
        let top = self.worktree(path).await?;
        let branch = run(&top, &["symbolic-ref", "--quiet", "--short", "HEAD"], false)
            .await
            .context("the worktree has no branch checked out")?;
        let head = run(&top, &["rev-parse", "HEAD^{commit}"], false).await?;
        let base_tip = self.base_commit(&top, base).await?;
        let base = run(&top, &["merge-base", &head, &base_tip], false)
            .await
            .context("the branch does not come from the task's base")?;
        let dirty = !run(
            &top,
            &["status", "--porcelain", "--untracked-files=no"],
            false,
        )
        .await?
        .is_empty();
        Ok(GitState {
            path: top,
            branch,
            head,
            base,
            dirty,
        })
    }

    async fn bundle(&self, state: &GitState, file: &Path) -> anyhow::Result<()> {
        let file = file.to_str().context("bundle path is not UTF-8")?;
        let range = format!("{}..refs/heads/{}", state.base, state.branch);
        run(&state.path, &["bundle", "create", file, &range], false).await?;
        Ok(())
    }

    async fn has_commit(&self, commit: &str) -> bool {
        run(
            &self.cwd,
            &["cat-file", "-e", &format!("{commit}^{{commit}}")],
            false,
        )
        .await
        .is_ok()
    }

    async fn take_in(
        &self,
        file: &Path,
        branch: &str,
        base: &str,
        head: &str,
        incoming: &str,
    ) -> anyhow::Result<()> {
        let file = file.to_str().context("bundle path is not UTF-8")?;
        run(&self.cwd, &["bundle", "verify", "--quiet", file], true)
            .await
            .context("the bundle does not verify")?;
        // A ref left by an earlier attempt must not stand in for this one.
        let drop_args = ["update-ref", "-d", incoming];
        let drop_ref = || run(&self.cwd, &drop_args, false);
        let _ = drop_ref().await;
        let refspec = format!("+refs/heads/{branch}:{incoming}");
        let checked = async {
            run(
                &self.cwd,
                &[
                    "fetch",
                    "--no-tags",
                    "--no-write-fetch-head",
                    file,
                    &refspec,
                ],
                true,
            )
            .await
            .context("cannot take in the bundle")?;
            let got = run(
                &self.cwd,
                &["rev-parse", &format!("{incoming}^{{commit}}")],
                false,
            )
            .await?;
            if got != head {
                bail!("the bundle brings {got}, not {head} as koined recorded");
            }
            run(
                &self.cwd,
                &["merge-base", "--is-ancestor", base, head],
                false,
            )
            .await
            .context("the bundle's work does not come from its base commit")?;
            Ok(())
        }
        .await;
        // The commit is kept by the branch or worktree made from it next.
        let _ = drop_ref().await;
        checked
    }

    async fn branch_at(&self, branch: &str, commit: &str) -> anyhow::Result<()> {
        let r = format!("refs/heads/{branch}");
        match run(&self.cwd, &["rev-parse", "--verify", "--quiet", &r], false).await {
            Ok(at) if at == commit => Ok(()),
            Ok(_) => bail!("branch {branch} already exists at another commit"),
            Err(_) => run(
                &self.cwd,
                &["branch", "--no-track", "--end-of-options", branch, commit],
                false,
            )
            .await
            .map(drop),
        }
    }

    async fn add_worktree(&self, path: &Path, branch: &str, commit: &str) -> anyhow::Result<()> {
        if path.exists() {
            // Made by an earlier attempt that did not finish: take it as is.
            let same = self.worktree(path).await.is_ok()
                && run(path, &["symbolic-ref", "--quiet", "HEAD"], false)
                    .await
                    .is_ok_and(|r| r == format!("refs/heads/{branch}"))
                && run(path, &["rev-parse", "HEAD"], false)
                    .await
                    .is_ok_and(|h| h == commit);
            if same {
                return Ok(());
            }
            bail!("{} already exists", path.display());
        }
        let p = path.to_str().context("worktree path is not UTF-8")?;
        let args = [
            "worktree",
            "add",
            "--no-track",
            "-b",
            branch,
            "--end-of-options",
            p,
            commit,
        ];
        run(&self.cwd, &args, true).await?;
        Ok(())
    }

    fn sibling(&self, name: &str) -> PathBuf {
        let top = self.common.parent().unwrap_or(&self.common);
        let stem = top
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "repo".into());
        top.with_file_name(format!("{stem}-{name}"))
    }

    async fn tip(&self, branch: &str) -> anyhow::Result<String> {
        run(
            &self.cwd,
            &[
                "rev-parse",
                "--verify",
                &format!("refs/heads/{branch}^{{commit}}"),
            ],
            false,
        )
        .await
        .with_context(|| format!("this repository has no branch {branch}"))
    }

    async fn check_remote(&self, remote: &str) -> anyhow::Result<()> {
        let names = run(&self.cwd, &["remote"], false).await?;
        if names.lines().any(|n| n == remote) {
            bail!("the task's repository `{remote}` is the name of a remote here, not a URL");
        }
        // Rules `url.<base>.insteadOf <prefix>` from every config git reads.
        let rules = run(
            &self.cwd,
            &[
                "config",
                "--get-regexp",
                r"^url\..*\.(pushinsteadof|insteadof)$",
            ],
            false,
        )
        .await
        .unwrap_or_default();
        if let Some(rule) = rules.lines().find(|l| {
            l.rsplit_once(' ')
                .is_some_and(|(_, prefix)| !prefix.is_empty() && remote.starts_with(prefix))
        }) {
            bail!(
                "git config here rewrites `{remote}` ({rule}): nothing was pushed; remove that \
                 rule to push the integration"
            );
        }
        Ok(())
    }

    async fn push(&self, remote: &str, commit: &str, branch: &str) -> anyhow::Result<()> {
        // Checked again right before pushing, so config changed since the
        // approval cannot redirect it.
        self.check_remote(remote).await?;
        let refspec = format!("{commit}:refs/heads/{branch}");
        let args = [
            "push",
            "--porcelain",
            "--no-recurse-submodules",
            "--end-of-options",
            remote,
            &refspec,
        ];
        run(&self.cwd, &args, false).await?;
        Ok(())
    }

    fn top(&self) -> PathBuf {
        self.common.parent().unwrap_or(&self.common).to_owned()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_git_versions() {
        assert_eq!(super::version("git version 2.46.0"), Some((2, 46)));
        assert_eq!(
            super::version("git version 2.50.1 (Apple Git-155)"),
            Some((2, 50))
        );
        assert_eq!(super::version("git version 2.39.5"), Some((2, 39)));
        assert_eq!(super::version("nonsense"), None);
    }
}
