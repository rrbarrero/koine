//! Launcher sessions as detached tmux sessions. Commands run without a
//! shell; the client's command line is passed as separate arguments.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail};
use chrono::{DateTime, Utc};
use koine_protocol::launch::SESSION_PREFIX;

use crate::app::launcher::{OpenSession, Sessions};

/// The tmux executable.
pub struct Tmux {
    bin: PathBuf,
}

impl Tmux {
    /// tmux at `bin`, checked to run.
    pub fn new(bin: PathBuf) -> anyhow::Result<Self> {
        let out = Command::new(&bin)
            .arg("-V")
            .output()
            .with_context(|| format!("tmux not found at {}", bin.display()))?;
        if !out.status.success() {
            bail!("{} -V failed", bin.display());
        }
        Ok(Self { bin })
    }

    fn run(&self, args: &[&std::ffi::OsStr]) -> anyhow::Result<std::process::Output> {
        Command::new(&self.bin)
            .args(args)
            .output()
            .with_context(|| format!("running {}", self.bin.display()))
    }
}

impl Sessions for Tmux {
    fn list(&self) -> anyhow::Result<Vec<OpenSession>> {
        let out = self.run(&[
            "list-sessions".as_ref(),
            "-F".as_ref(),
            "#{session_name}\t#{session_path}\t#{session_created}".as_ref(),
        ])?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            // No server yet means no sessions.
            if err.contains("no server running") || err.contains("error connecting") {
                return Ok(Vec::new());
            }
            bail!("tmux list-sessions failed: {}", err.trim());
        }
        Ok(parse_sessions(&String::from_utf8_lossy(&out.stdout)))
    }

    fn start(&self, name: &str, project: &Path, argv: &[String]) -> anyhow::Result<()> {
        let mut args: Vec<&std::ffi::OsStr> = vec![
            "new-session".as_ref(),
            "-d".as_ref(),
            "-s".as_ref(),
            name.as_ref(),
            "-c".as_ref(),
            project.as_os_str(),
            "--".as_ref(),
        ];
        // tmux hands a single argument to the shell; two or more run
        // directly, so a path with spaces is never split.
        if argv.len() == 1 {
            args.push("/usr/bin/env".as_ref());
        }
        args.extend(argv.iter().map(std::ffi::OsStr::new));
        let out = self.run(&args)?;
        if !out.status.success() {
            bail!(
                "tmux new-session failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(())
    }

    fn stop(&self, name: &str) -> anyhow::Result<()> {
        // `=` matches the name exactly, never a prefix.
        let target = format!("={name}");
        let out = self.run(&["kill-session".as_ref(), "-t".as_ref(), target.as_ref()])?;
        if !out.status.success() {
            bail!(
                "tmux kill-session failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(())
    }
}

fn parse_sessions(out: &str) -> Vec<OpenSession> {
    out.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let name = parts.next()?;
            let project = parts.next()?;
            let created: i64 = parts.next()?.trim().parse().ok()?;
            name.starts_with(SESSION_PREFIX).then(|| OpenSession {
                name: name.to_owned(),
                project: project.to_owned(),
                started_at: DateTime::<Utc>::from_timestamp(created, 0).unwrap_or_default(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_only_koine_sessions() {
        let out = "work\t/srv/work\t1700000000\nkoine-codex-a-123456\t/srv/work/a\t1700000100\nbroken line\n";
        let sessions = parse_sessions(out);
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].name, "koine-codex-a-123456");
        assert_eq!(sessions[0].project, "/srv/work/a");
        assert_eq!(sessions[0].started_at.timestamp(), 1_700_000_100);
    }
}
