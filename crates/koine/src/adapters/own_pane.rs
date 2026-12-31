//! The tmux pane the client of this bridge draws in, if a launcher that
//! lets the panel type opened it. A terminal of the user's own is never
//! read nor typed into.

use std::process::{Command, Stdio};

use anyhow::{Context, bail};
use koine_protocol::launch::SESSION_PREFIX;

use super::processes::ancestors;
use crate::app::prompt::{Key, Pane};

/// Session option a launcher sets while the panel may type.
pub const ANSWERS_MARK: &str = "@koine-answers";

/// Finds the pane again each time: the launcher may take the mark back.
pub trait FindPane: Send + Sync {
    /// The pane, or `None` if the panel may not type in it.
    fn find(&self) -> Option<Box<dyn Pane>>;
}

/// Looks in the user's default tmux server, where launchers open sessions.
#[derive(Default)]
pub struct OwnPane {
    /// Another server (`-L`), for tests.
    pub(super) socket: Option<String>,
    /// The client's processes; `None`, those this bridge hangs from.
    pub(super) client: Option<Vec<u32>>,
}

/// The pane of `out`, lines of [`format`], that runs one of `mine`, and
/// whether somebody is attached to its session on the host.
fn pick(out: &str, mine: &[u32]) -> Option<(String, bool)> {
    out.lines().find_map(|line| {
        let mut parts = line.split('\t');
        let (pid, pane, session) = (parts.next()?, parts.next()?, parts.next()?);
        let marked = parts.next() == Some("1");
        let attended = parts.next().is_none_or(|n| n != "0");
        let own = pid.parse().is_ok_and(|pid| mine.contains(&pid));
        let named = pane
            .strip_prefix('%')
            .is_some_and(|n| n.parse::<u32>().is_ok());
        (own && marked && named && session.starts_with(SESSION_PREFIX))
            .then(|| (pane.to_owned(), attended))
    })
}

fn format() -> String {
    format!(
        "#{{pane_pid}}\t#{{pane_id}}\t#{{session_name}}\t#{{{ANSWERS_MARK}}}\t#{{session_attached}}"
    )
}

fn tmux(socket: Option<&str>, args: &[&str]) -> anyhow::Result<String> {
    let mut command = Command::new("tmux");
    // Without a UTF-8 locale, as under systemd, tmux prints every tab and
    // accent as `_`.
    command.arg("-u");
    if let Some(socket) = socket {
        command.args(["-L", socket]);
    }
    let out = command
        .args(args)
        // The default server, whatever this process inherited.
        .env_remove("TMUX")
        .stdin(Stdio::null())
        .output()
        .context("running tmux")?;
    if !out.status.success() {
        bail!("tmux {} failed", args.first().unwrap_or(&""));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

impl OwnPane {
    fn look(&self) -> Option<(String, bool)> {
        let socket = self.socket.as_deref();
        let panes = tmux(socket, &["list-panes", "-a", "-F", &format()]).ok()?;
        let client = self.client.clone().unwrap_or_else(ancestors);
        pick(&panes, &client)
    }

    /// Whether the client is in a session where the panel may type and
    /// nobody is attached on the host: whatever it asks there, only the
    /// panel can see it.
    pub fn unattended(&self) -> bool {
        self.look().is_some_and(|(_, attended)| !attended)
    }
}

impl FindPane for OwnPane {
    fn find(&self) -> Option<Box<dyn Pane>> {
        Some(Box::new(TmuxPane {
            socket: self.socket.clone(),
            pane: self.look()?.0,
        }))
    }
}

struct TmuxPane {
    socket: Option<String>,
    pane: String,
}

impl Pane for TmuxPane {
    fn screen(&self) -> anyhow::Result<String> {
        let args = ["capture-pane", "-p", "-t", &self.pane];
        tmux(self.socket.as_deref(), &args)
    }

    fn press(&self, key: Key) -> anyhow::Result<()> {
        let name = match key {
            Key::Up => "Up",
            Key::Down => "Down",
            Key::Enter => "Enter",
        };
        let args = ["send-keys", "-t", &self.pane, name];
        tmux(self.socket.as_deref(), &args).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_marked_session_of_a_launcher_is_used() {
        let line = |session: &str, mark: &str| format!("100\t%7\t{session}\t{mark}\t0\n");
        let good = line("koine-antigravity-shop-0a1b2c", "1");
        assert_eq!(pick(&good, &[90, 100]), Some(("%7".into(), false)));
        let attended = good.replace("\t0\n", "\t1\n");
        assert_eq!(pick(&attended, &[100]), Some(("%7".into(), true)));
        assert_eq!(pick(&good, &[90]), None, "another client's");
        for (session, mark) in [("koine-antigravity-shop-0a1b2c", ""), ("work", "1")] {
            assert_eq!(pick(&line(session, mark), &[100]), None);
        }
        assert_eq!(pick("odd line\n", &[100]), None);
    }
}
