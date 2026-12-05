//! Sessions started from the admin panel: what a host's launcher offers and
//! the commands the operator sends it.
//!
//! A command travels in a signed [`crate::Envelope`] from the operator to a
//! launcher. The launcher accepts it only from the operator with a verified
//! signature, and only for a client and a project it announced itself.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Kind written on a launcher's card.
pub const LAUNCHER_KIND: &str = "launcher";

/// Prefix of the tmux sessions a launcher manages; it never touches others.
pub const SESSION_PREFIX: &str = "koine-";

/// Most projects a launcher lists on its card.
pub const MAX_PROJECTS: usize = 300;

/// A command from the operator to a launcher.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum LaunchCommand {
    /// Open `client` in `project`, in a new tmux session.
    Start {
        /// Client name, one of [`LauncherInfo::clients`].
        client: String,
        /// Absolute project directory, one of [`LauncherInfo::projects`].
        project: String,
    },
    /// Close one of the launcher's sessions.
    Stop {
        /// Session name, one of [`LauncherInfo::sessions`].
        session: String,
    },
}

/// What a launcher offers, published on its card.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LauncherInfo {
    /// Clients installed on the host that the launcher can open.
    #[serde(default)]
    pub clients: Vec<String>,
    /// Project directories the panel may open a session in.
    #[serde(default)]
    pub projects: Vec<String>,
    /// Sessions the launcher has open.
    #[serde(default)]
    pub sessions: Vec<LaunchedSession>,
}

/// An open session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchedSession {
    /// tmux session name, starting with [`SESSION_PREFIX`].
    pub name: String,
    /// Client running in it.
    pub client: String,
    /// Its project directory.
    pub project: String,
    /// When it was opened.
    pub started_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_tagged_by_action() {
        let start = LaunchCommand::Start {
            client: "codex".into(),
            project: "/srv/work/devel/koine".into(),
        };
        let json = serde_json::to_value(&start).unwrap();
        assert_eq!(json["action"], "start");
        assert_eq!(
            serde_json::from_value::<LaunchCommand>(json).unwrap(),
            start
        );
        let stop: LaunchCommand =
            serde_json::from_str(r#"{"action":"stop","session":"koine-codex-x"}"#).unwrap();
        assert_eq!(
            stop,
            LaunchCommand::Stop {
                session: "koine-codex-x".into()
            }
        );
        assert!(serde_json::from_str::<LaunchCommand>(r#"{"action":"exec"}"#).is_err());
    }
}
