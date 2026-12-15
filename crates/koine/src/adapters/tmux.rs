//! Launcher sessions as detached tmux sessions. Commands run without a
//! shell; the client's command line is passed as separate arguments.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail};
use chrono::{DateTime, Utc};
use koine_protocol::launch::{Input, NamedKey, SESSION_PREFIX};

use crate::app::launcher::{Capture, OpenSession, Sessions, Terminals};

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

/// The active pane of the session `name`: `=` matches the name exactly.
fn pane(name: &str) -> String {
    format!("={name}:")
}

/// tmux's name for `key`.
fn key_name(key: NamedKey) -> &'static str {
    match key {
        NamedKey::Enter => "Enter",
        NamedKey::Escape => "Escape",
        NamedKey::Tab => "Tab",
        NamedKey::Backspace => "BSpace",
        NamedKey::Up => "Up",
        NamedKey::Down => "Down",
        NamedKey::Left => "Left",
        NamedKey::Right => "Right",
        NamedKey::CtrlC => "C-c",
    }
}

impl Terminals for Tmux {
    fn capture(&self, name: &str) -> anyhow::Result<Capture> {
        let target = pane(name);
        let out = self.run(&[
            "display-message".as_ref(),
            "-p".as_ref(),
            "-t".as_ref(),
            target.as_ref(),
            "#{pane_width} #{pane_height} #{cursor_x} #{cursor_y}".as_ref(),
        ])?;
        if !out.status.success() {
            bail!(
                "tmux display-message failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        let [cols, rows, cursor_x, cursor_y] =
            parse_geometry(&String::from_utf8_lossy(&out.stdout))
                .context("tmux gave no pane geometry")?;
        let out = self.run(&[
            "capture-pane".as_ref(),
            "-e".as_ref(),
            "-p".as_ref(),
            "-t".as_ref(),
            target.as_ref(),
        ])?;
        if !out.status.success() {
            bail!(
                "tmux capture-pane failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(Capture {
            cols,
            rows,
            cursor_x,
            cursor_y,
            content: String::from_utf8_lossy(&out.stdout).into_owned(),
        })
    }

    fn send(&self, name: &str, input: &[Input]) -> anyhow::Result<()> {
        let target = pane(name);
        for piece in input {
            let mut args: Vec<&std::ffi::OsStr> =
                vec!["send-keys".as_ref(), "-t".as_ref(), target.as_ref()];
            match piece {
                // `-l` types the text literally, never as key names.
                Input::Text(text) => args.extend::<[&std::ffi::OsStr; 3]>([
                    "-l".as_ref(),
                    "--".as_ref(),
                    text.as_ref(),
                ]),
                Input::Key(key) => args.push(key_name(*key).as_ref()),
            }
            let out = self.run(&args)?;
            if !out.status.success() {
                bail!(
                    "tmux send-keys failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
        }
        Ok(())
    }
}

fn parse_geometry(out: &str) -> Option<[u16; 4]> {
    let numbers: Vec<u16> = out
        .split_whitespace()
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    numbers.try_into().ok()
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

    #[test]
    fn reads_the_pane_geometry() {
        assert_eq!(parse_geometry("200 50 3 7\n"), Some([200, 50, 3, 7]));
        assert_eq!(parse_geometry("200 50 3"), None);
        assert_eq!(parse_geometry("a b c d"), None);
    }

    #[test]
    fn targets_the_session_by_its_exact_name() {
        assert_eq!(pane("koine-codex-a-123456"), "=koine-codex-a-123456:");
        assert_eq!(key_name(NamedKey::CtrlC), "C-c");
        assert_eq!(key_name(NamedKey::Backspace), "BSpace");
    }
}
