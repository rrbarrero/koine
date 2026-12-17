//! A host's launcher: opens and closes client sessions the operator asks
//! for from the panel. It only opens a client it found installed, only in a
//! project it offers, and only closes the sessions it manages.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use koine_protocol::launch::{
    Input, LaunchCommand, LaunchedSession, LauncherInfo, MAX_PROJECTS, SESSION_PREFIX, Screen,
    TerminalAccess, check_input,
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
}

/// Readies the conversation an OpenCode session opens on. OpenCode creates
/// none until someone types in its window, and a message has nowhere to go
/// before that.
pub trait Conversations: Send + Sync {
    /// The conversation the client `argv` must open in `project`: a new one
    /// when the project has none. `None` opens the client as it is.
    fn ready(&self, argv: &[String], project: &Path) -> anyhow::Result<Option<String>>;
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
        }
    }

    /// Opens OpenCode on the conversation `conversations` readies.
    pub fn with_conversations(mut self, conversations: Arc<dyn Conversations>) -> Self {
        self.conversations = Some(conversations);
        self
    }

    /// Lets the panel see (`View`) or also type into (`Control`) the
    /// sessions' terminals through `terminals`.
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
        }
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
        })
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
            LaunchCommand::Watch { session } => self.may_watch(session).map(|()| String::new()),
            LaunchCommand::Keys { session, input } => {
                self.type_into(session, input).map(|()| String::new())
            }
        }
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
        tracing::info!(session = %name, project = %wanted.display(), "opened a session");
        Ok(format!(
            "Opened {} in {} (tmux session {name}). Its agent appears in the panel once it connects.",
            client.name,
            wanted.display()
        ))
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
    }

    impl Terminals for FakeTerminals {
        fn capture(&self, name: &str) -> anyhow::Result<Capture> {
            Ok(Capture {
                cols: 80,
                rows: 24,
                cursor_x: 2,
                cursor_y: 1,
                content: format!("\u{1b}[32m{name}\u{1b}[0m\n> "),
            })
        }
        fn send(&self, name: &str, input: &[Input]) -> anyhow::Result<()> {
            self.typed
                .lock()
                .unwrap()
                .push((name.into(), input.to_vec()));
            Ok(())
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
}
