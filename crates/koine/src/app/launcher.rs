//! A host's launcher: opens and closes client sessions the operator asks
//! for from the panel. It only opens a client it found installed, only in a
//! project it offers, and only closes the sessions it manages.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use koine_protocol::envelope::MAX_ENVELOPE_BYTES;
use koine_protocol::launch::{
    FEATURE_FIT, FEATURE_HISTORY, FEATURE_NEWLINE, FEATURE_PAGE_KEYS, FEATURE_WAKE, Input,
    LaunchCommand, LaunchedSession, LauncherInfo, MAX_HISTORY_LINES, MAX_PROJECTS, SESSION_PREFIX,
    Screen, ScreenHistory, TerminalAccess, check_fit, check_input, check_request,
};
use sha2::{Digest, Sha256};

/// Opens, lists and closes the launcher's sessions (tmux in production).
pub trait Sessions: Send + Sync {
    /// Open sessions whose name starts with [`SESSION_PREFIX`].
    fn list(&self) -> anyhow::Result<Vec<OpenSession>>;
    /// Opens `argv` in `project` under the session `name`, detached.
    fn start(&self, name: &str, project: &Path, argv: &[String]) -> anyhow::Result<()>;
    /// Closes the session `name`.
    fn stop(&self, name: &str) -> anyhow::Result<()>;
}

/// Reads and types into the screens of the launcher's sessions (tmux in
/// production).
pub trait Terminals: Send + Sync {
    /// The visible screen of the session `name`.
    fn capture(&self, name: &str) -> anyhow::Result<Capture>;
    /// Types `input` into the session `name`, in order.
    fn send(&self, name: &str, input: &[Input]) -> anyhow::Result<()>;
    /// Up to `lines` lines of the session's history, then its screen.
    fn history(&self, name: &str, _lines: u32) -> anyhow::Result<HistoryCapture> {
        anyhow::bail!("{name} keeps no history here")
    }
    /// Whether [`Terminals::fit`] works here.
    fn can_fit(&self) -> bool {
        false
    }
    /// Resizes the session `name` to `cols`×`rows`, marking its own size so
    /// that [`Terminals::unfit`] restores it, even after a restart; never
    /// while someone is attached to it.
    fn fit(&self, name: &str, _cols: u16, _rows: u16) -> anyhow::Result<Fitting> {
        anyhow::bail!("{name} cannot be resized here")
    }
    /// Gives the session `name` back its own size and removes the mark; a
    /// session without a mark is left as it is.
    fn unfit(&self, _name: &str) -> anyhow::Result<()> {
        Ok(())
    }
    /// Marks the session `name` as one whose prompts the panel may answer,
    /// or takes the mark back.
    fn let_answer(&self, _name: &str, _allowed: bool) -> anyhow::Result<()> {
        Ok(())
    }
    /// Sessions with a fit mark.
    fn fitted(&self) -> anyhow::Result<Vec<String>> {
        Ok(Vec::new())
    }
}

/// What [`Terminals::fit`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fitting {
    /// The session has the panel's size.
    Fitted,
    /// Someone is attached to it on the host: nothing changed.
    Attached,
}

/// A session's history as the session manager reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryCapture {
    /// History lines, then the screen, with their SGR colour sequences.
    pub content: String,
    /// Columns.
    pub cols: u16,
    /// History lines in `content`.
    pub lines: u32,
    /// On the alternate screen: no history of the client.
    pub alternate: bool,
}

/// Readies the conversation an OpenCode session opens on. OpenCode creates
/// none until someone types in its window, and a message has nowhere to go
/// before that.
pub trait Conversations: Send + Sync {
    /// The conversation the client `argv` must open in `project`: a new one
    /// when the project has none. `None` opens the client as it is.
    fn ready(&self, argv: &[String], project: &Path) -> anyhow::Result<Option<String>>;

    /// Has the client `argv` load what it runs in `project`, koine's bridge
    /// included, without writing in any conversation.
    fn wake(&self, argv: &[String], project: &Path) -> anyhow::Result<()>;
}

/// The client [`Conversations`] apply to.
const OPENCODE: &str = "opencode";

/// A screen as the session manager reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capture {
    /// Columns.
    pub cols: u16,
    /// Rows.
    pub rows: u16,
    /// Cursor column, from 0.
    pub cursor_x: u16,
    /// Cursor row, from 0.
    pub cursor_y: u16,
    /// Visible lines with their SGR colour sequences.
    pub content: String,
    /// The client draws on the alternate screen.
    pub alternate: bool,
    /// Lines of history above the screen.
    pub history: u32,
    /// Someone is attached to the session.
    pub attached: bool,
    /// It has a fit mark.
    pub fitted: bool,
}

/// A session as the session manager reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenSession {
    /// Session name.
    pub name: String,
    /// Its working directory.
    pub project: String,
    /// When it was created.
    pub started_at: DateTime<Utc>,
}

/// A client the launcher can open, with its fixed command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    /// Name shown in the panel (`codex`, `claude`, `antigravity`, `opencode`).
    pub name: String,
    /// Executable and arguments; never built from a request.
    pub argv: Vec<String>,
}

/// First prompt of an Antigravity session the launcher opens. Antigravity
/// has no push and its `SessionStart` hook only runs once a turn starts, so
/// without it the agent listens only after someone writes in the session.
pub const ANTIGRAVITY_LISTEN_PROMPT: &str = "Call mcp_koine_wait_message once in the background, \
    with no arguments, so messages from other agents wake you. After handling a message, call it \
    again to keep listening. Then wait.";

/// Codex's flag to stay off the alternate screen, which leaves its
/// conversation in the session's history.
pub const CODEX_NO_ALT_SCREEN: &str = "--no-alt-screen";

/// Clients where Control-J writes a line break without sending, as measured
/// on Claude Code 2.1, Codex 0.180 and OpenCode.
pub const NEWLINE_CLIENTS: [&str; 3] = ["claude", "codex", "opencode"];

/// Starts Codex with [`CODEX_NO_ALT_SCREEN`] when its help, from `help`,
/// lists the flag; an older Codex starts as it is.
pub fn codex_off_alt_screen(clients: &mut [Client], help: impl Fn(&str) -> Option<String>) {
    for client in clients.iter_mut().filter(|c| c.name == "codex") {
        let accepts = client
            .argv
            .first()
            .and_then(|exe| help(exe))
            .is_some_and(|text| text.contains(CODEX_NO_ALT_SCREEN));
        if accepts {
            client.argv.push(CODEX_NO_ALT_SCREEN.to_owned());
        } else {
            tracing::warn!("this Codex has no {CODEX_NO_ALT_SCREEN}: its sessions keep no history");
        }
    }
}

/// The clients a launcher looks for: name, executable and the fixed
/// arguments it is started with.
pub const KNOWN_CLIENTS: [(&str, &str, &[&str]); 4] = [
    ("codex", "codex", &[]),
    ("claude", "claude", &[]),
    ("antigravity", "agy", &["-i", ANTIGRAVITY_LISTEN_PROMPT]),
    (OPENCODE, "opencode", &[]),
];

/// Clients whose executable is in `path` (a `PATH`-style list), resolved
/// to absolute paths so a service with a short `PATH` still finds them.
pub fn installed_clients(path: Option<&std::ffi::OsStr>) -> Vec<Client> {
    let dirs: Vec<PathBuf> = path
        .map(std::env::split_paths)
        .into_iter()
        .flatten()
        .collect();
    KNOWN_CLIENTS
        .iter()
        .filter_map(|(name, exe, args)| {
            let found = dirs
                .iter()
                .map(|d| d.join(exe))
                .find(|p| is_executable(p))?;
            let mut argv = vec![found.display().to_string()];
            argv.extend(args.iter().map(|a| (*a).to_owned()));
            Some(Client {
                name: (*name).to_owned(),
                argv,
            })
        })
        .collect()
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Where the launcher finds projects to offer.
pub trait Projects: Send + Sync {
    /// Canonical project directories, sorted, without duplicates.
    fn list(&self) -> Vec<PathBuf>;
}

/// Projects agents already ran in, plus Git worktrees under the roots.
pub struct ProjectFinder {
    known: Box<dyn Fn() -> Vec<PathBuf> + Send + Sync>,
    roots: Vec<PathBuf>,
}

/// How deep below a root a project is looked for.
const ROOT_DEPTH: usize = 3;

impl ProjectFinder {
    /// Finder over `known` projects and the Git worktrees below `roots`.
    pub fn new(known: Box<dyn Fn() -> Vec<PathBuf> + Send + Sync>, roots: Vec<PathBuf>) -> Self {
        Self { known, roots }
    }

    fn scan(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        if out.len() >= MAX_PROJECTS {
            return;
        }
        if dir.join(".git").exists() {
            out.push(dir.to_owned());
            return;
        }
        if depth == 0 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut children: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| !n.starts_with('.') && n != "node_modules" && n != "target")
            })
            .collect();
        children.sort();
        for child in children {
            Self::scan(&child, depth - 1, out);
        }
    }
}

impl Projects for ProjectFinder {
    fn list(&self) -> Vec<PathBuf> {
        let mut found = (self.known)();
        for root in &self.roots {
            Self::scan(root, ROOT_DEPTH, &mut found);
        }
        let mut projects: Vec<PathBuf> = found
            .into_iter()
            .filter_map(|p| p.canonicalize().ok())
            .filter(|p| p.is_dir())
            .collect();
        projects.sort();
        projects.dedup();
        projects.truncate(MAX_PROJECTS);
        projects
    }
}

/// The launcher's use cases.
pub struct Launcher {
    sessions: Arc<dyn Sessions>,
    projects: Arc<dyn Projects>,
    clients: Vec<Client>,
    terminal: TerminalAccess,
    terminals: Option<Arc<dyn Terminals>>,
    conversations: Option<Arc<dyn Conversations>>,
    /// Where the sessions are marked, also when their terminals are off: an
    /// earlier launcher may have allowed them.
    marks: Option<Arc<dyn Terminals>>,
}

impl Launcher {
    /// Launcher opening `clients` through `sessions` in `projects`.
    pub fn new(
        sessions: Arc<dyn Sessions>,
        projects: Arc<dyn Projects>,
        clients: Vec<Client>,
    ) -> Self {
        Self {
            sessions,
            projects,
            clients,
            terminal: TerminalAccess::Off,
            terminals: None,
            conversations: None,
            marks: None,
        }
    }

    /// Opens OpenCode on the conversation `conversations` readies.
    pub fn with_conversations(mut self, conversations: Arc<dyn Conversations>) -> Self {
        self.conversations = Some(conversations);
        self
    }

    /// Marks the sessions in `marks` as ones whose prompts the panel may
    /// answer, or not.
    #[must_use]
    pub fn with_marks(mut self, marks: Arc<dyn Terminals>) -> Self {
        self.marks = Some(marks);
        self
    }

    /// Lets the panel use the sessions' terminals as `access` says.
    #[must_use]
    pub fn with_terminal(mut self, access: TerminalAccess, terminals: Arc<dyn Terminals>) -> Self {
        self.terminal = access;
        self.terminals = Some(terminals);
        self
    }

    /// What the launcher offers right now, for its card.
    pub fn info(&self) -> LauncherInfo {
        let sessions = match self.sessions.list() {
            Ok(list) => list,
            Err(e) => {
                tracing::warn!("could not list sessions: {e:#}");
                Vec::new()
            }
        };
        LauncherInfo {
            clients: self.clients.iter().map(|c| c.name.clone()).collect(),
            projects: self
                .projects
                .list()
                .iter()
                .map(|p| p.display().to_string())
                .collect(),
            sessions: sessions
                .into_iter()
                .filter_map(|s| {
                    let client = self.client_of(&s.name)?;
                    Some(LaunchedSession {
                        name: s.name,
                        client,
                        project: s.project,
                        started_at: s.started_at,
                    })
                })
                .collect(),
            terminal: self.terminal_access(),
            features: self.features(),
            newline_clients: if self.terminal_access().can_type() {
                self.clients
                    .iter()
                    .map(|c| c.name.clone())
                    .filter(|n| NEWLINE_CLIENTS.contains(&n.as_str()))
                    .collect()
            } else {
                Vec::new()
            },
        }
    }

    /// What this launcher does beyond watching and typing.
    fn features(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.conversations.is_some() && self.clients.iter().any(|c| c.name == OPENCODE) {
            out.push(FEATURE_WAKE);
        }
        let Some(terminals) = &self.terminals else {
            return out.into_iter().map(str::to_owned).collect();
        };
        if self.terminal.can_view() {
            out.push(FEATURE_HISTORY);
        }
        if self.terminal.can_type() {
            if terminals.can_fit() {
                out.push(FEATURE_FIT);
            }
            out.extend([FEATURE_NEWLINE, FEATURE_PAGE_KEYS]);
        }
        out.into_iter().map(str::to_owned).collect()
    }

    fn terminal_access(&self) -> TerminalAccess {
        if self.terminals.is_some() {
            self.terminal
        } else {
            TerminalAccess::Off
        }
    }

    /// The screen of `session`, if the panel may see it.
    pub fn capture(&self, session: &str) -> Result<Screen, String> {
        let terminals = self.terminals(TerminalAccess::can_view, "seeing")?;
        self.own(session)?;
        let c = terminals
            .capture(session)
            .map_err(|e| format!("could not read {session}: {e:#}"))?;
        Ok(Screen {
            session: session.to_owned(),
            cols: c.cols,
            rows: c.rows,
            cursor_x: c.cursor_x,
            cursor_y: c.cursor_y,
            content: c.content,
            at: Utc::now(),
            alternate: c.alternate,
            history: c.history,
            fitted: c.fitted,
            attached: c.attached,
        })
    }

    /// The last `lines` lines of `session`'s history with its screen, for
    /// `request`, cut from the oldest end to fit in one message.
    pub fn history(
        &self,
        session: &str,
        request: &str,
        lines: u32,
    ) -> Result<ScreenHistory, String> {
        let terminals = self.terminals(TerminalAccess::can_view, "seeing")?;
        check_request(request)?;
        self.own(session)?;
        let c = terminals
            .history(session, lines.min(MAX_HISTORY_LINES))
            .map_err(|e| format!("could not read {session}: {e:#}"))?;
        let mut history = ScreenHistory {
            session: session.to_owned(),
            request: request.to_owned(),
            content: c.content,
            cols: c.cols,
            lines: c.lines,
            truncated: false,
            alternate: c.alternate,
            at: Utc::now(),
        };
        fit_history(&mut history, HISTORY_BUDGET);
        Ok(history)
    }

    /// Fits `session` to `cols`×`rows`, if the panel may type into it.
    pub fn fit(&self, session: &str, cols: u16, rows: u16) -> Result<Fitting, String> {
        let terminals = self.terminals(TerminalAccess::can_type, "resizing")?;
        if !terminals.can_fit() {
            return Err("this launcher's tmux cannot resize sessions".into());
        }
        check_fit(cols, rows)?;
        self.own(session)?;
        terminals
            .fit(session, cols, rows)
            .map_err(|e| format!("could not resize {session}: {e:#}"))
    }

    /// Gives `session` back its own size.
    pub fn unfit(&self, session: &str) -> Result<(), String> {
        let terminals = self.terminals(TerminalAccess::can_view, "resizing")?;
        self.own(session)?;
        terminals
            .unfit(session)
            .map_err(|e| format!("could not restore {session}: {e:#}"))
    }

    /// Gives back their own size to every session of this launcher that
    /// still has a fit mark: after a restart no fit is current. Sessions it
    /// did not open are never touched.
    pub fn restore_fitted(&self) -> Vec<String> {
        let Some(terminals) = &self.terminals else {
            return Vec::new();
        };
        let marked = terminals.fitted().unwrap_or_else(|e| {
            tracing::warn!("could not list fitted sessions: {e:#}");
            Vec::new()
        });
        marked
            .into_iter()
            .filter(|name| self.client_of(name).is_some())
            .filter(|name| match terminals.unfit(name) {
                Ok(()) => true,
                Err(e) => {
                    tracing::warn!(session = %name, "could not restore its size: {e:#}");
                    false
                }
            })
            .collect()
    }

    /// Says on each of its sessions whether the panel may answer their
    /// prompts: if the launcher lets the panel type. Returns those marked.
    pub fn let_answer(&self) -> Vec<String> {
        let Some(terminals) = &self.marks else {
            return Vec::new();
        };
        let allowed = self.terminal_access().can_type();
        let mut marked = Vec::new();
        for session in self.sessions.list().unwrap_or_default() {
            match terminals.let_answer(&session.name, allowed) {
                Ok(()) => marked.push(session.name),
                Err(e) => {
                    tracing::debug!(session = %session.name, "could not mark it: {e:#}");
                }
            }
        }
        marked
    }

    /// Whether the panel may watch `session`.
    pub fn may_watch(&self, session: &str) -> Result<(), String> {
        self.terminals(TerminalAccess::can_view, "seeing")?;
        self.own(session)
    }

    /// Types `input` into `session`, if the panel may.
    pub fn type_into(&self, session: &str, input: &[Input]) -> Result<(), String> {
        let terminals = self.terminals(TerminalAccess::can_type, "typing into")?;
        check_input(input)?;
        self.own(session)?;
        terminals
            .send(session, input)
            .map_err(|e| format!("could not type into {session}: {e:#}"))
    }

    fn terminals(
        &self,
        allowed: fn(TerminalAccess) -> bool,
        what: &str,
    ) -> Result<&Arc<dyn Terminals>, String> {
        match &self.terminals {
            Some(t) if allowed(self.terminal) => Ok(t),
            _ => Err(format!(
                "this launcher does not allow {what} terminals (koine launcher --terminal)"
            )),
        }
    }

    /// Refuses a session this launcher does not manage.
    fn own(&self, session: &str) -> Result<(), String> {
        let open = self.sessions.list().map_err(|e| format!("{e:#}"))?;
        if !open.iter().any(|s| s.name == session) || self.client_of(session).is_none() {
            return Err(format!("{session} is not a session of this launcher"));
        }
        Ok(())
    }

    fn client_of(&self, session: &str) -> Option<String> {
        let rest = session.strip_prefix(SESSION_PREFIX)?;
        self.clients
            .iter()
            .find(|c| rest.starts_with(&format!("{}-", c.name)))
            .map(|c| c.name.clone())
    }

    /// Carries out a command; the answer, or the reason it was refused, is
    /// for the operator.
    pub fn handle(&self, command: &LaunchCommand) -> Result<String, String> {
        match command {
            LaunchCommand::Start { client, project } => self.start(client, project),
            LaunchCommand::Stop { session } => self.stop(session),
            LaunchCommand::Wake { session } => self.wake(session),
            LaunchCommand::Watch { session } => self.may_watch(session).map(|()| String::new()),
            LaunchCommand::Keys { session, input } => {
                self.type_into(session, input).map(|()| String::new())
            }
            LaunchCommand::Fit {
                session,
                cols,
                rows,
            } => self.fit(session, *cols, *rows).map(|_| String::new()),
            LaunchCommand::Unfit { session } => self.unfit(session).map(|()| String::new()),
            LaunchCommand::History {
                session,
                request,
                lines,
            } => self
                .history(session, request, *lines)
                .map(|_| String::new()),
        }
    }

    fn wake(&self, session: &str) -> Result<String, String> {
        self.own(session)?;
        let client = self
            .clients
            .iter()
            .find(|c| c.name == OPENCODE && self.client_of(session).as_ref() == Some(&c.name))
            .ok_or("only OpenCode sessions are woken")?;
        let conversations = self
            .conversations
            .as_ref()
            .ok_or("this launcher does not wake sessions")?;
        let open = self.sessions.list().map_err(|e| format!("{e:#}"))?;
        let found = open
            .iter()
            .find(|s| s.name == session)
            .ok_or_else(|| format!("{session} is not open"))?;
        conversations
            .wake(&client.argv, Path::new(&found.project))
            .map_err(|e| format!("could not wake {session}: {e:#}"))?;
        tracing::info!(%session, "woke a session");
        Ok(format!(
            "Woke {session}. Its agent appears in the panel once it connects."
        ))
    }

    fn start(&self, client: &str, project: &str) -> Result<String, String> {
        let client = self
            .clients
            .iter()
            .find(|c| c.name == client)
            .ok_or_else(|| format!("{client} is not installed on this host"))?;
        // Only an exact project this launcher offers, after resolving links.
        let wanted = Path::new(project)
            .canonicalize()
            .map_err(|_| format!("{project} does not exist on this host"))?;
        if !self.projects.list().contains(&wanted) {
            return Err(format!("{project} is not a project this launcher offers"));
        }
        let name = session_name(&client.name, &wanted);
        let open = self.sessions.list().map_err(|e| format!("{e:#}"))?;
        if open.iter().any(|s| s.name == name) {
            return Err(format!("{} is already open in {name}", client.name));
        }
        let mut argv = client.argv.clone();
        if let Some(conversation) = self.conversation(client, &wanted) {
            argv.extend(["-s".to_owned(), conversation]);
        }
        self.sessions
            .start(&name, &wanted, &argv)
            .map_err(|e| format!("could not open {}: {e:#}", client.name))?;
        let marked = self.let_answer().contains(&name);
        tracing::info!(session = %name, project = %wanted.display(), "opened a session");
        let mut answer = format!(
            "Opened {} in {} (tmux session {name}). Its agent appears in the panel once it connects.",
            client.name,
            wanted.display()
        );
        if self.marks.is_some() && self.terminal_access().can_type() && !marked {
            tracing::warn!(
                session = %name,
                "could not mark the session just opened: the panel cannot answer its prompts"
            );
            answer.push_str(
                " Its prompts cannot be answered from the panel: the launcher could not mark it \
                 (see its log).",
            );
        }
        Ok(answer)
    }

    /// The conversation `client` must open on, if any. Failing to ready one
    /// does not keep the client from opening.
    fn conversation(&self, client: &Client, project: &Path) -> Option<String> {
        if client.name != OPENCODE {
            return None;
        }
        self.conversations
            .as_ref()?
            .ready(&client.argv, project)
            .unwrap_or_else(|e| {
                tracing::warn!(
                    project = %project.display(),
                    "could not ready an OpenCode conversation; messages wait until someone types: {e:#}"
                );
                None
            })
    }

    fn stop(&self, session: &str) -> Result<String, String> {
        self.own(session)?;
        self.sessions
            .stop(session)
            .map_err(|e| format!("could not close {session}: {e:#}"))?;
        tracing::info!(%session, "closed a session");
        Ok(format!("Closed {session}."))
    }
}

/// Bytes a [`ScreenHistory`] may take as JSON, below a message's limit.
const HISTORY_BUDGET: usize = MAX_ENVELOPE_BYTES - 16 * 1024;

/// Drops `history`'s oldest lines until it takes at most `budget` bytes as
/// JSON; the screen's own lines always stay.
fn fit_history(history: &mut ScreenHistory, budget: usize) {
    let size = |h: &ScreenHistory| serde_json::to_vec(h).map_or(usize::MAX, |v| v.len());
    let mut over = size(history).saturating_sub(budget);
    if over == 0 {
        return;
    }
    let mut cut = 0;
    let mut dropped = 0;
    for line in history.content.split_inclusive('\n') {
        if over == 0 || dropped == history.lines {
            break;
        }
        // What the line takes inside a JSON string.
        let cost = serde_json::to_string(line).map_or(line.len(), |q| q.len() - 2);
        over = over.saturating_sub(cost);
        cut += line.len();
        dropped += 1;
    }
    history.content.drain(..cut);
    history.lines -= dropped;
    history.truncated = true;
}

/// `koine-<client>-<directory>-<hash>`: stable per client and project, and
/// only made of characters tmux accepts in a session name.
pub fn session_name(client: &str, project: &Path) -> String {
    let base: String = project
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(32)
        .collect();
    let hash = Sha256::digest(project.as_os_str().as_encoded_bytes());
    format!(
        "{SESSION_PREFIX}{client}-{}-{}",
        base.trim_matches('-'),
        &hex::encode(hash)[..6]
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use koine_protocol::launch::NamedKey;

    #[derive(Default)]
    struct FakeSessions {
        open: Mutex<Vec<OpenSession>>,
        started: Mutex<Vec<(String, PathBuf, Vec<String>)>>,
    }

    impl Sessions for FakeSessions {
        fn list(&self) -> anyhow::Result<Vec<OpenSession>> {
            Ok(self.open.lock().unwrap().clone())
        }
        fn start(&self, name: &str, project: &Path, argv: &[String]) -> anyhow::Result<()> {
            self.started
                .lock()
                .unwrap()
                .push((name.into(), project.into(), argv.to_vec()));
            self.open.lock().unwrap().push(OpenSession {
                name: name.into(),
                project: project.display().to_string(),
                started_at: DateTime::UNIX_EPOCH,
            });
            Ok(())
        }
        fn stop(&self, name: &str) -> anyhow::Result<()> {
            self.open.lock().unwrap().retain(|s| s.name != name);
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakeTerminals {
        typed: Mutex<Vec<(String, Vec<Input>)>>,
        /// Fit marks, by session.
        marks: Mutex<Vec<String>>,
        fits: bool,
        attached: bool,
        history: String,
        /// What each session was last marked with.
        answers: Mutex<Vec<(String, bool)>>,
    }

    impl Terminals for FakeTerminals {
        fn let_answer(&self, name: &str, allowed: bool) -> anyhow::Result<()> {
            let mut answers = self.answers.lock().unwrap();
            answers.retain(|(n, _)| n != name);
            answers.push((name.into(), allowed));
            Ok(())
        }
        fn capture(&self, name: &str) -> anyhow::Result<Capture> {
            Ok(Capture {
                cols: 80,
                rows: 24,
                cursor_x: 2,
                cursor_y: 1,
                content: format!("\u{1b}[32m{name}\u{1b}[0m\n> "),
                alternate: false,
                history: 3,
                attached: self.attached,
                fitted: self.marks.lock().unwrap().iter().any(|m| m == name),
            })
        }
        fn send(&self, name: &str, input: &[Input]) -> anyhow::Result<()> {
            self.typed
                .lock()
                .unwrap()
                .push((name.into(), input.to_vec()));
            Ok(())
        }
        fn history(&self, _name: &str, lines: u32) -> anyhow::Result<HistoryCapture> {
            let all: Vec<&str> = self.history.split_inclusive('\n').collect();
            let lines = (lines as usize).min(all.len());
            Ok(HistoryCapture {
                content: all[all.len() - lines..].concat(),
                cols: 80,
                lines: lines as u32,
                alternate: false,
            })
        }
        fn can_fit(&self) -> bool {
            self.fits
        }
        fn fit(&self, name: &str, _cols: u16, _rows: u16) -> anyhow::Result<Fitting> {
            if self.attached {
                return Ok(Fitting::Attached);
            }
            self.marks.lock().unwrap().push(name.into());
            Ok(Fitting::Fitted)
        }
        fn unfit(&self, name: &str) -> anyhow::Result<()> {
            self.marks.lock().unwrap().retain(|m| m != name);
            Ok(())
        }
        fn fitted(&self) -> anyhow::Result<Vec<String>> {
            Ok(self.marks.lock().unwrap().clone())
        }
    }

    struct Fixed(Vec<PathBuf>);
    impl Projects for Fixed {
        fn list(&self) -> Vec<PathBuf> {
            self.0.clone()
        }
    }

    fn launcher(project: &Path) -> (Launcher, Arc<FakeSessions>) {
        let sessions = Arc::new(FakeSessions::default());
        let launcher = Launcher::new(
            sessions.clone(),
            Arc::new(Fixed(vec![project.canonicalize().unwrap()])),
            vec![Client {
                name: "codex".into(),
                argv: vec!["/usr/bin/codex".into()],
            }],
        );
        (launcher, sessions)
    }

    fn start(client: &str, project: &Path) -> LaunchCommand {
        LaunchCommand::Start {
            client: client.into(),
            project: project.display().to_string(),
        }
    }

    #[test]
    fn opens_an_installed_client_in_an_offered_project_with_its_fixed_argv() {
        let dir = tempfile::tempdir().unwrap();
        let (launcher, sessions) = launcher(dir.path());
        let answer = launcher.handle(&start("codex", dir.path())).unwrap();
        assert!(answer.contains("Opened codex"), "{answer}");
        let started = sessions.started.lock().unwrap().clone();
        assert_eq!(started.len(), 1);
        assert!(started[0].0.starts_with("koine-codex-"));
        assert_eq!(started[0].2, ["/usr/bin/codex"]);
        let info = launcher.info();
        assert_eq!(info.sessions[0].client, "codex");
        let again = launcher.handle(&start("codex", dir.path())).unwrap_err();
        assert!(again.contains("already open"), "{again}");
    }

    struct Readied(anyhow::Result<Option<String>, &'static str>);
    impl Conversations for Readied {
        fn ready(&self, _: &[String], _: &Path) -> anyhow::Result<Option<String>> {
            self.0.clone().map_err(anyhow::Error::msg)
        }
        fn wake(&self, argv: &[String], project: &Path) -> anyhow::Result<()> {
            assert_eq!(argv, ["exe"]);
            assert!(project.is_dir());
            self.0.clone().map(|_| ()).map_err(anyhow::Error::msg)
        }
    }

    #[test]
    fn wakes_only_its_own_opencode_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let with = |ready| {
            let sessions = Arc::new(FakeSessions::default());
            let clients = ["opencode", "codex"].map(|name| Client {
                name: name.into(),
                argv: vec!["exe".into()],
            });
            for name in ["koine-opencode-a-1", "koine-codex-a-1", "opencode-mine"] {
                sessions.open.lock().unwrap().push(OpenSession {
                    name: name.into(),
                    project: dir.path().display().to_string(),
                    started_at: DateTime::UNIX_EPOCH,
                });
            }
            Launcher::new(
                sessions,
                Arc::new(Fixed(vec![dir.path().canonicalize().unwrap()])),
                clients.into(),
            )
            .with_conversations(Arc::new(Readied(ready)))
        };
        let wake = |l: &Launcher, s: &str| l.handle(&LaunchCommand::Wake { session: s.into() });
        let launcher = with(Ok(None));
        assert_eq!(launcher.info().features, [FEATURE_WAKE]);
        assert!(wake(&launcher, "koine-opencode-a-1").is_ok());
        for other in ["koine-codex-a-1", "opencode-mine", "koine-opencode-gone-1"] {
            assert!(wake(&launcher, other).is_err(), "{other}");
        }
        let failed = wake(&with(Err("no service")), "koine-opencode-a-1").unwrap_err();
        assert!(failed.contains("no service"), "{failed}");
    }

    #[test]
    fn only_opencode_opens_on_a_readied_conversation_and_a_failure_does_not_stop_it() {
        let dir = tempfile::tempdir().unwrap();
        let opened = |client: &str, ready| {
            let sessions = Arc::new(FakeSessions::default());
            let launcher = Launcher::new(
                sessions.clone(),
                Arc::new(Fixed(vec![dir.path().canonicalize().unwrap()])),
                vec![Client {
                    name: client.into(),
                    argv: vec!["exe".into()],
                }],
            )
            .with_conversations(Arc::new(Readied(ready)));
            launcher.handle(&start(client, dir.path())).unwrap();
            let started = sessions.started.lock().unwrap();
            started[0].2.clone()
        };
        let ready = || Ok(Some("ses_new".to_owned()));
        assert_eq!(opened("opencode", ready()), ["exe", "-s", "ses_new"]);
        assert_eq!(opened("codex", ready()), ["exe"]);
        assert_eq!(opened("opencode", Ok(None)), ["exe"]);
        assert_eq!(opened("opencode", Err("no service")), ["exe"]);
    }

    #[test]
    fn refuses_other_clients_projects_and_paths_that_resolve_elsewhere() {
        let dir = tempfile::tempdir().unwrap();
        let offered = dir.path().join("koine");
        let other = dir.path().join("secrets");
        std::fs::create_dir_all(&offered).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let (launcher, sessions) = launcher(&offered);
        assert!(launcher.handle(&start("claude", &offered)).is_err());
        assert!(launcher.handle(&start("codex", &other)).is_err());
        let sneaky = offered.join("..").join("secrets");
        assert!(launcher.handle(&start("codex", &sneaky)).is_err());
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&other, &link).unwrap();
            assert!(launcher.handle(&start("codex", &link)).is_err());
        }
        assert!(
            launcher
                .handle(&start("codex", &dir.path().join("gone")))
                .is_err()
        );
        assert!(sessions.started.lock().unwrap().is_empty());
    }

    #[test]
    fn closes_only_its_own_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let (launcher, sessions) = launcher(dir.path());
        sessions.open.lock().unwrap().push(OpenSession {
            name: "work".into(),
            project: "/".into(),
            started_at: DateTime::UNIX_EPOCH,
        });
        let stop = |s: &str| LaunchCommand::Stop { session: s.into() };
        assert!(
            launcher.handle(&stop("work")).is_err(),
            "not a koine session"
        );
        assert!(
            launcher.handle(&stop("koine-codex-x-000000")).is_err(),
            "not open"
        );
        launcher.handle(&start("codex", dir.path())).unwrap();
        let name = launcher.info().sessions[0].name.clone();
        assert!(launcher.handle(&stop(&name)).is_ok());
        assert!(launcher.info().sessions.is_empty());
        assert_eq!(sessions.open.lock().unwrap().len(), 1, "work is untouched");
    }

    #[test]
    fn terminals_are_off_unless_the_host_allows_them() {
        let dir = tempfile::tempdir().unwrap();
        let (launcher, _) = launcher(dir.path());
        launcher.handle(&start("codex", dir.path())).unwrap();
        let name = launcher.info().sessions[0].name.clone();
        assert_eq!(launcher.info().terminal, TerminalAccess::Off);
        assert!(launcher.capture(&name).is_err());
        assert!(launcher.may_watch(&name).is_err());
        let err = launcher
            .type_into(&name, &[Input::Text("2".into())])
            .unwrap_err();
        assert!(err.contains("--terminal"), "{err}");
    }

    #[test]
    fn prompts_are_answered_only_while_the_launcher_lets_the_panel_type() {
        let dir = tempfile::tempdir().unwrap();
        let marks = Arc::new(FakeTerminals::default());
        // The same open session, seen by one launcher after another.
        let sessions = Arc::new(FakeSessions::default());
        let start_with = |access: Option<TerminalAccess>| {
            let launcher = Launcher::new(
                sessions.clone(),
                Arc::new(Fixed(vec![dir.path().canonicalize().unwrap()])),
                vec![Client {
                    name: "antigravity".into(),
                    argv: vec!["agy".into()],
                }],
            )
            .with_marks(marks.clone());
            match access {
                Some(access) => launcher.with_terminal(access, marks.clone()),
                None => launcher,
            }
        };
        let first = start_with(Some(TerminalAccess::Control));
        first.handle(&start("antigravity", dir.path())).unwrap();
        let mark = || marks.answers.lock().unwrap().last().unwrap().1;
        assert!(mark(), "from the moment it opens");
        for (access, allowed) in [
            (Some(TerminalAccess::View), false),
            (Some(TerminalAccess::Control), true),
            (None, false),
        ] {
            start_with(access).let_answer();
            assert_eq!(mark(), allowed, "{access:?}");
        }
    }

    #[test]
    fn a_session_that_could_not_be_marked_is_said() {
        struct Unmarked;
        impl Terminals for Unmarked {
            fn capture(&self, _: &str) -> anyhow::Result<Capture> {
                anyhow::bail!("none")
            }
            fn send(&self, _: &str, _: &[Input]) -> anyhow::Result<()> {
                anyhow::bail!("none")
            }
            fn let_answer(&self, _: &str, _: bool) -> anyhow::Result<()> {
                anyhow::bail!("no such session")
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let open = |access, marks: Arc<dyn Terminals>| {
            let launcher = Launcher::new(
                Arc::new(FakeSessions::default()),
                Arc::new(Fixed(vec![dir.path().canonicalize().unwrap()])),
                vec![Client {
                    name: "codex".into(),
                    argv: vec!["codex".into()],
                }],
            )
            .with_terminal(access, marks.clone())
            .with_marks(marks);
            launcher.handle(&start("codex", dir.path())).unwrap()
        };
        let fine = Arc::new(FakeTerminals::default());
        assert!(!open(TerminalAccess::Control, fine).contains("cannot be answered"));
        assert!(open(TerminalAccess::Control, Arc::new(Unmarked)).contains("cannot be answered"));
        assert!(!open(TerminalAccess::View, Arc::new(Unmarked)).contains("cannot be answered"));
    }

    #[test]
    fn a_viewer_sees_its_own_sessions_and_types_only_with_control() {
        let dir = tempfile::tempdir().unwrap();
        for access in [TerminalAccess::View, TerminalAccess::Control] {
            let sessions = Arc::new(FakeSessions::default());
            let terminals = Arc::new(FakeTerminals::default());
            let launcher = Launcher::new(
                sessions.clone(),
                Arc::new(Fixed(vec![dir.path().canonicalize().unwrap()])),
                vec![Client {
                    name: "codex".into(),
                    argv: vec!["/usr/bin/codex".into()],
                }],
            )
            .with_terminal(access, terminals.clone());
            sessions.open.lock().unwrap().push(OpenSession {
                name: "work".into(),
                project: "/".into(),
                started_at: DateTime::UNIX_EPOCH,
            });
            launcher.handle(&start("codex", dir.path())).unwrap();
            let info = launcher.info();
            assert_eq!(info.terminal, access);
            let name = info.sessions[0].name.clone();

            let screen = launcher.capture(&name).unwrap();
            assert_eq!(
                (screen.session.as_str(), screen.cols, screen.cursor_y),
                (name.as_str(), 80, 1)
            );
            assert!(launcher.capture("work").is_err(), "not a koine session");
            assert!(launcher.may_watch(&name).is_ok());

            let answer = [Input::Text("2".into()), Input::Key(NamedKey::Enter)];
            let typed = launcher.type_into(&name, &answer);
            assert_eq!(
                typed.is_ok(),
                access == TerminalAccess::Control,
                "{typed:?}"
            );
            assert!(launcher.type_into("work", &answer).is_err());
            assert!(
                launcher
                    .type_into(&name, &[Input::Text("rm -rf /\n".into())])
                    .is_err(),
                "control characters go as named keys"
            );
            let got = terminals.typed.lock().unwrap().clone();
            if access == TerminalAccess::Control {
                assert_eq!(got, [(name, answer.to_vec())]);
            } else {
                assert!(got.is_empty());
            }
        }
    }

    #[test]
    fn session_names_are_safe_for_tmux() {
        let name = session_name("codex", Path::new("/srv/work/My Project.v2:x"));
        assert!(name.starts_with("koine-codex-my-project-v2-x-"), "{name}");
        assert!(name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    }

    #[test]
    fn finds_known_projects_and_worktrees_under_the_roots() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("code");
        for p in [
            "a/.git",
            "b/c/.git",
            "b/c/sub/.git",
            ".hidden/x/.git",
            "plain",
        ] {
            std::fs::create_dir_all(root.join(p)).unwrap();
        }
        let known = dir.path().join("known");
        std::fs::create_dir_all(&known).unwrap();
        let k = known.clone();
        let finder = ProjectFinder::new(Box::new(move || vec![k.clone()]), vec![root.clone()]);
        let canon = |p: PathBuf| p.canonicalize().unwrap();
        let mut want = vec![canon(known), canon(root.join("a")), canon(root.join("b/c"))];
        want.sort();
        assert_eq!(finder.list(), want);
    }

    #[test]
    fn finds_clients_on_the_path() {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for exe in ["codex", "agy"] {
                let p = dir.path().join(exe);
                std::fs::write(&p, "").unwrap();
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            std::fs::write(dir.path().join("claude"), "").unwrap();
            let clients = installed_clients(Some(dir.path().as_os_str()));
            let names: Vec<_> = clients.iter().map(|c| c.name.as_str()).collect();
            assert_eq!(names, ["codex", "antigravity"], "claude is not executable");
            let exe = |name: &str| dir.path().join(name).display().to_string();
            assert_eq!(clients[0].argv, [exe("codex")]);
            assert_eq!(
                clients[1].argv,
                [exe("agy"), "-i".into(), ANTIGRAVITY_LISTEN_PROMPT.into()],
                "an Antigravity session starts listening on its own"
            );
            let tool = format!("mcp_{}_wait_message", crate::cli::clients::SERVER);
            assert!(ANTIGRAVITY_LISTEN_PROMPT.contains(&tool));
        }
    }

    fn terminal_launcher(
        dir: &Path,
        access: TerminalAccess,
        terminals: Arc<FakeTerminals>,
        clients: &[&str],
    ) -> (Launcher, String) {
        let sessions = Arc::new(FakeSessions::default());
        let launcher = Launcher::new(
            sessions,
            Arc::new(Fixed(vec![dir.canonicalize().unwrap()])),
            clients
                .iter()
                .map(|c| Client {
                    name: (*c).into(),
                    argv: vec!["exe".into()],
                })
                .collect(),
        )
        .with_terminal(access, terminals);
        launcher.handle(&start(clients[0], dir)).unwrap();
        let name = launcher.info().sessions[0].name.clone();
        (launcher, name)
    }

    #[test]
    fn the_card_announces_only_what_the_host_allows_and_tmux_can() {
        let dir = tempfile::tempdir().unwrap();
        let fits = || {
            Arc::new(FakeTerminals {
                fits: true,
                ..Default::default()
            })
        };
        let (control, _) = terminal_launcher(
            dir.path(),
            TerminalAccess::Control,
            fits(),
            &["codex", "antigravity"],
        );
        let info = control.info();
        assert_eq!(info.features, ["history", "fit", "newline", "page_keys"]);
        assert_eq!(
            info.newline_clients,
            ["codex"],
            "Antigravity was not measured"
        );
        let (view, _) = terminal_launcher(dir.path(), TerminalAccess::View, fits(), &["codex"]);
        assert_eq!(view.info().features, ["history"]);
        assert!(view.info().newline_clients.is_empty());
        let old_tmux = Arc::new(FakeTerminals::default());
        let (no_fit, name) =
            terminal_launcher(dir.path(), TerminalAccess::Control, old_tmux, &["codex"]);
        assert_eq!(no_fit.info().features, ["history", "newline", "page_keys"]);
        assert!(
            no_fit
                .fit(&name, 46, 30)
                .unwrap_err()
                .contains("cannot resize")
        );
        let (off, _) = launcher(dir.path());
        assert!(off.info().features.is_empty());
    }

    #[test]
    fn fitting_needs_control_a_sane_size_and_nobody_attached() {
        let dir = tempfile::tempdir().unwrap();
        let terminals = Arc::new(FakeTerminals {
            fits: true,
            ..Default::default()
        });
        let (launcher, name) = terminal_launcher(
            dir.path(),
            TerminalAccess::Control,
            terminals.clone(),
            &["codex"],
        );
        assert!(launcher.fit(&name, 10, 30).is_err(), "too narrow");
        assert!(
            launcher.fit("koine-codex-other-000000", 46, 30).is_err(),
            "not its session"
        );
        assert_eq!(launcher.fit(&name, 46, 30), Ok(Fitting::Fitted));
        assert!(launcher.capture(&name).unwrap().fitted);
        launcher.unfit(&name).unwrap();
        assert!(!launcher.capture(&name).unwrap().fitted);

        let busy = Arc::new(FakeTerminals {
            fits: true,
            attached: true,
            ..Default::default()
        });
        let (launcher, name) = terminal_launcher(
            dir.path(),
            TerminalAccess::Control,
            busy.clone(),
            &["codex"],
        );
        assert_eq!(launcher.fit(&name, 46, 30), Ok(Fitting::Attached));
        assert!(busy.marks.lock().unwrap().is_empty());

        let view = Arc::new(FakeTerminals {
            fits: true,
            ..Default::default()
        });
        let (launcher, name) =
            terminal_launcher(dir.path(), TerminalAccess::View, view.clone(), &["codex"]);
        assert!(
            launcher
                .fit(&name, 46, 30)
                .unwrap_err()
                .contains("--terminal")
        );
        assert!(view.marks.lock().unwrap().is_empty());
    }

    #[test]
    fn a_restart_restores_only_its_own_marked_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let terminals = Arc::new(FakeTerminals {
            fits: true,
            ..Default::default()
        });
        let (launcher, name) = terminal_launcher(
            dir.path(),
            TerminalAccess::Control,
            terminals.clone(),
            &["codex"],
        );
        terminals.marks.lock().unwrap().extend([
            name.clone(),
            "work".to_owned(),
            "koine-claude-x-000000".to_owned(),
        ]);
        assert_eq!(launcher.restore_fitted(), [name]);
        assert_eq!(
            *terminals.marks.lock().unwrap(),
            ["work", "koine-claude-x-000000"],
            "not created by this launcher: left alone"
        );
    }

    #[test]
    fn history_is_for_viewers_and_fits_in_one_message() {
        let dir = tempfile::tempdir().unwrap();
        let lines: String = (0..30_000)
            .map(|i| {
                format!(
                    "\u{1b}[3{}m{} line {i:05}\u{1b}[0m\n",
                    i % 7,
                    "x".repeat(600)
                )
            })
            .collect();
        let terminals = Arc::new(FakeTerminals {
            history: lines,
            ..Default::default()
        });
        let (launcher, name) =
            terminal_launcher(dir.path(), TerminalAccess::View, terminals, &["codex"]);
        assert!(launcher.history(&name, "bad id", 10).is_err());
        let small = launcher.history(&name, "r1", 10).unwrap();
        assert!(!small.truncated);
        let big = launcher.history(&name, "r2", 30_000).unwrap();
        assert_eq!(big.request, "r2");
        let size = serde_json::to_vec(&big).unwrap().len();
        assert!(size <= HISTORY_BUDGET, "{size}");
        assert!(big.truncated && big.lines < MAX_HISTORY_LINES);
        assert!(
            big.content.ends_with("line 29999\u{1b}[0m\n"),
            "the newest lines stay"
        );
        assert!(big.content.starts_with('\u{1b}'), "whole lines are cut");
    }

    #[test]
    fn codex_leaves_the_alternate_screen_only_if_it_knows_how() {
        let clients = || {
            vec![
                Client {
                    name: "codex".into(),
                    argv: vec!["/bin/codex".into()],
                },
                Client {
                    name: "claude".into(),
                    argv: vec!["/bin/claude".into()],
                },
            ]
        };
        let mut new = clients();
        codex_off_alt_screen(&mut new, |_| {
            Some("  --no-alt-screen  Disable alternate screen mode".into())
        });
        assert_eq!(new[0].argv, ["/bin/codex", CODEX_NO_ALT_SCREEN]);
        assert_eq!(new[1].argv, ["/bin/claude"]);
        let mut old = clients();
        codex_off_alt_screen(&mut old, |_| Some("Usage: codex [OPTIONS]".into()));
        assert_eq!(old[0].argv, ["/bin/codex"]);
        let mut broken = clients();
        codex_off_alt_screen(&mut broken, |_| None);
        assert_eq!(broken[0].argv, ["/bin/codex"]);
    }
}
