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
    /// Have the client of an open session load koine again, after it
    /// unloaded it for being idle. Needs [`FEATURE_WAKE`].
    Wake {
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
    /// Resize a session to the panel's screen for [`WATCH_LEASE_SECS`],
    /// unless someone is attached to it on the host; the panel sends it
    /// again to keep it. Needs [`TerminalAccess::Control`] and
    /// [`FEATURE_FIT`]; not answered.
    Fit {
        /// Session name, one of [`LauncherInfo::sessions`].
        session: String,
        /// Columns, from [`FIT_MIN_COLS`] to [`FIT_MAX_COLS`].
        cols: u16,
        /// Rows, from [`FIT_MIN_ROWS`] to [`FIT_MAX_ROWS`].
        rows: u16,
    },
    /// Give a fitted session back its own size. Needs
    /// [`TerminalAccess::Control`] and [`FEATURE_FIT`]; not answered.
    Unfit {
        /// Session name, one of [`LauncherInfo::sessions`].
        session: String,
    },
    /// Publish the last lines of a session's history, with its screen, as a
    /// [`ScreenHistory`] on the launcher's screen topic. Needs
    /// [`TerminalAccess::View`] or more and [`FEATURE_HISTORY`].
    History {
        /// Session name, one of [`LauncherInfo::sessions`].
        session: String,
        /// Chosen by the operator; the answer carries it back.
        request: String,
        /// History lines wanted, at most [`MAX_HISTORY_LINES`].
        lines: u32,
    },
}

/// The launcher fits sessions to the panel's screen ([`LaunchCommand::Fit`]).
pub const FEATURE_FIT: &str = "fit";
/// The launcher sends a session's history ([`LaunchCommand::History`]).
pub const FEATURE_HISTORY: &str = "history";
/// The launcher types [`NamedKey::Newline`].
pub const FEATURE_NEWLINE: &str = "newline";
/// The launcher types [`NamedKey::PageUp`] and [`NamedKey::PageDown`].
pub const FEATURE_PAGE_KEYS: &str = "page_keys";
/// The launcher wakes idle OpenCode sessions ([`LaunchCommand::Wake`]).
pub const FEATURE_WAKE: &str = "wake";

/// Fewest columns a session is fitted to.
pub const FIT_MIN_COLS: u16 = 40;
/// Most columns a session is fitted to.
pub const FIT_MAX_COLS: u16 = 500;
/// Fewest rows a session is fitted to.
pub const FIT_MIN_ROWS: u16 = 12;
/// Most rows a session is fitted to.
pub const FIT_MAX_ROWS: u16 = 200;

/// Most history lines one [`LaunchCommand::History`] asks for.
pub const MAX_HISTORY_LINES: u32 = 2000;

/// Longest [`LaunchCommand::History`] request id.
pub const MAX_REQUEST_CHARS: usize = 64;

/// Checks a [`LaunchCommand::Fit`] size.
pub fn check_fit(cols: u16, rows: u16) -> Result<(), String> {
    if !(FIT_MIN_COLS..=FIT_MAX_COLS).contains(&cols)
        || !(FIT_MIN_ROWS..=FIT_MAX_ROWS).contains(&rows)
    {
        return Err(format!(
            "a session fits from {FIT_MIN_COLS}x{FIT_MIN_ROWS} to {FIT_MAX_COLS}x{FIT_MAX_ROWS}"
        ));
    }
    Ok(())
}

/// Checks a [`LaunchCommand::History`] request id: a few letters, digits
/// and dashes.
pub fn check_request(request: &str) -> Result<(), String> {
    if request.is_empty()
        || request.len() > MAX_REQUEST_CHARS
        || !request
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err("a request id is 1 to 64 letters, digits or dashes".into());
    }
    Ok(())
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
    /// Control-J: a line break that does not send, in the clients of
    /// [`LauncherInfo::newline_clients`]. Needs [`FEATURE_NEWLINE`].
    Newline,
    /// Page up: the client scrolls its own view back, for everyone who
    /// sees it. Needs [`FEATURE_PAGE_KEYS`].
    PageUp,
    /// Page down. Needs [`FEATURE_PAGE_KEYS`].
    PageDown,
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
            Self::Newline => "newline",
            Self::PageUp => "page_up",
            Self::PageDown => "page_down",
        }
    }

    /// The launcher feature this key needs, if it is not one every
    /// launcher types.
    pub fn feature(self) -> Option<&'static str> {
        match self {
            Self::Newline => Some(FEATURE_NEWLINE),
            Self::PageUp | Self::PageDown => Some(FEATURE_PAGE_KEYS),
            _ => None,
        }
    }
}

/// The features `input` needs from the launcher, beyond typing.
pub fn needed_features(input: &[Input]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = input
        .iter()
        .filter_map(|p| match p {
            Input::Key(k) => k.feature(),
            Input::Text(_) => None,
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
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
    /// The client draws on the alternate screen, so the session keeps no
    /// history of it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub alternate: bool,
    /// Lines of history above the screen.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub history: u32,
    /// Fitted to the panel's screen ([`LaunchCommand::Fit`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fitted: bool,
    /// Someone is attached to the session on the host, so it keeps their
    /// size.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attached: bool,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// The answer to a [`LaunchCommand::History`], published on the
/// launcher's screen topic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenHistory {
    /// Session name.
    pub session: String,
    /// The request's id.
    pub request: String,
    /// The history lines, then the screen, with their SGR colour sequences.
    /// Empty on the alternate screen.
    pub content: String,
    /// Columns of the lines.
    pub cols: u16,
    /// History lines in `content`, above the screen's.
    pub lines: u32,
    /// Older lines were left out to keep it within a message.
    pub truncated: bool,
    /// The client draws on the alternate screen, so there is no history.
    pub alternate: bool,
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
    /// What this launcher does beyond watching and typing: [`FEATURE_FIT`],
    /// [`FEATURE_HISTORY`], [`FEATURE_NEWLINE`], [`FEATURE_PAGE_KEYS`],
    /// [`FEATURE_WAKE`]. An older launcher announces none and refuses the
    /// commands and keys they name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
    /// Clients where [`NamedKey::Newline`] writes a line break without
    /// sending.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub newline_clients: Vec<String>,
}

impl LauncherInfo {
    /// Whether the launcher announces `feature`.
    pub fn has(&self, feature: &str) -> bool {
        self.features.iter().any(|f| f == feature)
    }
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

    #[test]
    fn what_old_launchers_sign_and_show_stays_byte_for_byte() {
        // An old launcher re-serialises the command to check its signature:
        // a command without the new keys must look exactly as before.
        let keys = LaunchCommand::Keys {
            session: "koine-codex-x".into(),
            input: vec![Input::Text("2".into()), Input::Key(NamedKey::Enter)],
        };
        assert_eq!(
            serde_json::to_string(&keys).unwrap(),
            r#"{"action":"keys","session":"koine-codex-x","input":[{"text":"2"},{"key":"enter"}]}"#
        );
        let info = LauncherInfo::default();
        assert_eq!(
            serde_json::to_string(&info).unwrap(),
            r#"{"clients":[],"projects":[],"sessions":[],"terminal":"off"}"#
        );
        let old_screen = r#"{"session":"s","cols":80,"rows":24,"cursor_x":0,"cursor_y":0,"content":"x","at":"2026-12-30T08:00:00Z"}"#;
        let screen: Screen = serde_json::from_str(old_screen).unwrap();
        assert!(!screen.alternate && !screen.fitted && !screen.attached && screen.history == 0);
        assert_eq!(serde_json::to_string(&screen).unwrap(), old_screen);
    }

    #[test]
    fn new_commands_keys_and_features_read_back() {
        for (json, command) in [
            (
                r#"{"action":"fit","session":"s","cols":46,"rows":30}"#,
                LaunchCommand::Fit {
                    session: "s".into(),
                    cols: 46,
                    rows: 30,
                },
            ),
            (
                r#"{"action":"unfit","session":"s"}"#,
                LaunchCommand::Unfit {
                    session: "s".into(),
                },
            ),
            (
                r#"{"action":"history","session":"s","request":"r-1","lines":200}"#,
                LaunchCommand::History {
                    session: "s".into(),
                    request: "r-1".into(),
                    lines: 200,
                },
            ),
        ] {
            assert_eq!(
                serde_json::from_str::<LaunchCommand>(json).unwrap(),
                command
            );
            assert_eq!(serde_json::to_string(&command).unwrap(), json);
        }
        let input = [
            Input::Key(NamedKey::Newline),
            Input::Text("a".into()),
            Input::Key(NamedKey::PageUp),
            Input::Key(NamedKey::PageDown),
            Input::Key(NamedKey::Enter),
        ];
        assert_eq!(
            needed_features(&input),
            [FEATURE_NEWLINE, FEATURE_PAGE_KEYS]
        );
        assert!(needed_features(&[Input::Key(NamedKey::Enter)]).is_empty());
        let info: LauncherInfo =
            serde_json::from_str(r#"{"features":["fit","later"],"newline_clients":["codex"]}"#)
                .unwrap();
        assert!(
            info.has(FEATURE_FIT) && !info.has(FEATURE_HISTORY),
            "unknown features are kept, not fatal"
        );
    }

    #[test]
    fn a_history_is_never_taken_for_a_screen_nor_the_other_way() {
        let history = ScreenHistory {
            session: "s".into(),
            request: "r".into(),
            content: "a\nb".into(),
            cols: 80,
            lines: 1,
            truncated: false,
            alternate: false,
            at: DateTime::UNIX_EPOCH,
        };
        let json = serde_json::to_vec(&history).unwrap();
        assert!(serde_json::from_slice::<Screen>(&json).is_err());
        let screen = r#"{"session":"s","cols":80,"rows":24,"cursor_x":0,"cursor_y":0,"content":"x","at":"2026-12-30T08:00:00Z"}"#;
        assert!(serde_json::from_str::<ScreenHistory>(screen).is_err());
    }

    #[test]
    fn fit_sizes_and_request_ids_have_limits() {
        assert!(check_fit(FIT_MIN_COLS, FIT_MIN_ROWS).is_ok());
        assert!(check_fit(FIT_MAX_COLS, FIT_MAX_ROWS).is_ok());
        assert!(check_fit(FIT_MIN_COLS - 1, 30).is_err());
        assert!(check_fit(80, FIT_MAX_ROWS + 1).is_err());
        assert!(check_request("0f8c-11").is_ok());
        assert!(check_request("").is_err());
        assert!(check_request("a b").is_err());
        assert!(check_request(&"a".repeat(MAX_REQUEST_CHARS + 1)).is_err());
    }
}
