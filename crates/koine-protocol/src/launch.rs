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
    /// Publish the screen of a session on the launcher's screen topic for
    /// [`WATCH_LEASE_SECS`], while it changes. The panel sends it again to
    /// keep watching. Needs [`TerminalAccess::View`] or more; not answered.
    Watch {
        /// Session name, one of [`LauncherInfo::sessions`].
        session: String,
    },
    /// Type into a session. Needs [`TerminalAccess::Control`]; not
    /// answered.
    Keys {
        /// Session name, one of [`LauncherInfo::sessions`].
        session: String,
        /// What to type, in order.
        input: Vec<Input>,
    },
}

/// How long a [`LaunchCommand::Watch`] lasts.
pub const WATCH_LEASE_SECS: u64 = 30;

/// Most characters of text one [`LaunchCommand::Keys`] carries.
pub const MAX_INPUT_CHARS: usize = 4096;

/// Most items one [`LaunchCommand::Keys`] carries.
pub const MAX_INPUT_ITEMS: usize = 64;

/// What the panel may do with a launcher's sessions, set on the host with
/// `koine launcher --terminal`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalAccess {
    /// Nothing: the panel only opens and closes sessions.
    #[default]
    Off,
    /// See their screens.
    View,
    /// See their screens and type into them.
    Control,
}

impl TerminalAccess {
    /// Whether the panel may see the screens.
    pub fn can_view(self) -> bool {
        self != Self::Off
    }

    /// Whether the panel may type.
    pub fn can_type(self) -> bool {
        self == Self::Control
    }
}

/// One piece of what is typed into a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Input {
    /// Printable text, typed as is.
    Text(String),
    /// A key with a name.
    Key(NamedKey),
}

/// The keys the panel can press besides text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NamedKey {
    /// Enter.
    Enter,
    /// Escape.
    Escape,
    /// Tab.
    Tab,
    /// Backspace.
    Backspace,
    /// Arrow up.
    Up,
    /// Arrow down.
    Down,
    /// Arrow left.
    Left,
    /// Arrow right.
    Right,
    /// Control-C.
    CtrlC,
}

impl NamedKey {
    /// The key's name, as the audit trail writes it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Enter => "enter",
            Self::Escape => "escape",
            Self::Tab => "tab",
            Self::Backspace => "backspace",
            Self::Up => "up",
            Self::Down => "down",
            Self::Left => "left",
            Self::Right => "right",
            Self::CtrlC => "ctrl_c",
        }
    }
}

/// Checks what [`LaunchCommand::Keys`] types: something, within the
/// limits, and text without control characters (those go as named keys).
pub fn check_input(input: &[Input]) -> Result<(), String> {
    if input.is_empty() {
        return Err("nothing to type".into());
    }
    if input.len() > MAX_INPUT_ITEMS {
        return Err(format!("at most {MAX_INPUT_ITEMS} pieces at a time"));
    }
    let mut chars = 0;
    for piece in input {
        if let Input::Text(text) = piece {
            if text.is_empty() {
                return Err("empty text".into());
            }
            if text.chars().any(char::is_control) {
                return Err("text has control characters; send them as keys".into());
            }
            chars += text.chars().count();
        }
    }
    if chars > MAX_INPUT_CHARS {
        return Err(format!("at most {MAX_INPUT_CHARS} characters at a time"));
    }
    Ok(())
}

/// Characters of text in `input`, for the audit trail.
pub fn typed_chars(input: &[Input]) -> usize {
    input
        .iter()
        .map(|p| match p {
            Input::Text(t) => t.chars().count(),
            Input::Key(_) => 0,
        })
        .sum()
}

/// A session's screen as a launcher publishes it on its screen topic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Screen {
    /// Session name.
    pub session: String,
    /// Columns.
    pub cols: u16,
    /// Rows.
    pub rows: u16,
    /// Cursor column, from 0.
    pub cursor_x: u16,
    /// Cursor row, from 0.
    pub cursor_y: u16,
    /// The visible lines, with their colours as ANSI SGR sequences.
    pub content: String,
    /// When it was captured.
    pub at: DateTime<Utc>,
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
    /// What the panel may do in those sessions' terminals.
    #[serde(default)]
    pub terminal: TerminalAccess,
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
        let keys: LaunchCommand = serde_json::from_str(
            r#"{"action":"keys","session":"koine-codex-x","input":[{"text":"2"},{"key":"enter"}]}"#,
        )
        .unwrap();
        assert_eq!(
            keys,
            LaunchCommand::Keys {
                session: "koine-codex-x".into(),
                input: vec![Input::Text("2".into()), Input::Key(NamedKey::Enter)],
            }
        );
    }

    #[test]
    fn an_old_launchers_card_has_no_terminal() {
        let info: LauncherInfo = serde_json::from_str(r#"{"clients":["codex"]}"#).unwrap();
        assert_eq!(info.terminal, TerminalAccess::Off);
        assert!(!info.terminal.can_view());
        assert!(TerminalAccess::View.can_view() && !TerminalAccess::View.can_type());
        assert!(TerminalAccess::Control.can_type());
    }

    #[test]
    fn typed_input_stays_printable_and_small() {
        let text = |t: &str| Input::Text(t.into());
        assert!(check_input(&[text("2"), Input::Key(NamedKey::Enter)]).is_ok());
        assert!(check_input(&[]).is_err());
        assert!(check_input(&[text("")]).is_err());
        assert!(
            check_input(&[text("ls\n")]).is_err(),
            "a newline goes as Enter"
        );
        assert!(check_input(&[text("\u{1b}[A")]).is_err());
        assert!(check_input(&[text(&"x".repeat(MAX_INPUT_CHARS + 1))]).is_err());
        assert!(check_input(&vec![Input::Key(NamedKey::Up); MAX_INPUT_ITEMS + 1]).is_err());
        assert_eq!(
            typed_chars(&[text("añ"), Input::Key(NamedKey::Tab), text("b")]),
            3
        );
    }
}
