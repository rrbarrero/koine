//! Launcher sessions as detached tmux sessions. Commands run without a
//! shell; the client's command line is passed as separate arguments.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail};
use chrono::{DateTime, Utc};
use koine_protocol::launch::{Input, NamedKey, SESSION_PREFIX};

use crate::app::launcher::{Capture, Fitting, HistoryCapture, OpenSession, Sessions, Terminals};

/// The tmux executable.
pub struct Tmux {
    bin: PathBuf,
    /// Server socket name (`-L`); `None` is the user's default server.
    socket: Option<String>,
    /// Whether this tmux resizes windows and keeps numbered hooks (3.0+).
    fits: bool,
}

/// Window option holding a fitted session's own size, `<cols>x<rows>`.
/// Being on the window, it outlives the launcher.
const SIZE_MARK: &str = "@koine-size";

/// The `client-attached` hook a fit installs: whoever attaches gets the
/// session at their size, even with the launcher gone.
const ATTACH_HOOK: &str = "client-attached[86]";

/// First tmux version with `resize-window` and numbered hooks.
const FIT_SINCE: (u32, u32) = (3, 0);

impl Tmux {
    /// tmux at `bin`, checked to run.
    pub fn new(bin: PathBuf) -> anyhow::Result<Self> {
        Self::on(bin, None)
    }

    /// tmux at `bin` on the server `socket` (`tmux -L`), checked to run.
    pub fn on(bin: PathBuf, socket: Option<String>) -> anyhow::Result<Self> {
        let out = Command::new(&bin)
            .arg("-V")
            .output()
            .with_context(|| format!("tmux not found at {}", bin.display()))?;
        if !out.status.success() {
            bail!("{} -V failed", bin.display());
        }
        let fits =
            parse_version(&String::from_utf8_lossy(&out.stdout)).is_some_and(|v| v >= FIT_SINCE);
        Ok(Self { bin, socket, fits })
    }

    fn run(&self, args: &[&std::ffi::OsStr]) -> anyhow::Result<std::process::Output> {
        let mut command = Command::new(&self.bin);
        // Without a UTF-8 locale, as under systemd, tmux prints every tab
        // and accent as `_`.
        command.arg("-u");
        if let Some(socket) = &self.socket {
            command.args(["-L", socket]);
        }
        command
            .args(args)
            .output()
            .with_context(|| format!("running {}", self.bin.display()))
    }

    /// Runs `args`, failing with tmux's own words.
    fn ok(&self, args: &[&str]) -> anyhow::Result<String> {
        let args: Vec<&std::ffi::OsStr> = args.iter().map(std::ffi::OsStr::new).collect();
        let out = self.run(&args)?;
        if !out.status.success() {
            bail!(
                "tmux {} failed: {}",
                args.first().and_then(|a| a.to_str()).unwrap_or_default(),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// `format` for the session `name`'s active pane.
    fn show(&self, name: &str, format: &str) -> anyhow::Result<String> {
        Ok(self
            .ok(&["display-message", "-p", "-t", &pane(name), format])?
            .trim_end_matches('\n')
            .to_owned())
    }

    /// Clients attached to `name`, and its fitted mark, if any.
    fn fit_state(&self, name: &str) -> anyhow::Result<(u32, Option<(u16, u16)>)> {
        let out = self.show(name, &format!("#{{session_attached}} #{{{SIZE_MARK}}}"))?;
        let mut parts = out.splitn(2, ' ');
        let attached = parts
            .next()
            .and_then(|n| n.trim().parse().ok())
            .unwrap_or(0);
        Ok((attached, parts.next().and_then(parse_size)))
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
        NamedKey::Newline => "C-j",
        NamedKey::PageUp => "PPage",
        NamedKey::PageDown => "NPage",
    }
}

impl Terminals for Tmux {
    fn capture(&self, name: &str) -> anyhow::Result<Capture> {
        let target = pane(name);
        let out = self.show(
            name,
            &format!(
                "#{{pane_width}} #{{pane_height}} #{{cursor_x}} #{{cursor_y}} #{{alternate_on}} \
                 #{{history_size}} #{{session_attached}} #{{{SIZE_MARK}}}"
            ),
        )?;
        let state = parse_state(&out).context("tmux gave no pane geometry")?;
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
            cols: state.cols,
            rows: state.rows,
            cursor_x: state.cursor_x,
            cursor_y: state.cursor_y,
            content: String::from_utf8_lossy(&out.stdout).into_owned(),
            alternate: state.alternate,
            history: state.history,
            attached: state.attached > 0,
            fitted: state.fitted,
        })
    }

    fn history(&self, name: &str, lines: u32) -> anyhow::Result<HistoryCapture> {
        let target = pane(name);
        let out = self.show(name, "#{history_size} #{alternate_on} #{pane_width}")?;
        let mut parts = out.split_whitespace().map(str::parse::<u32>);
        let (Some(Ok(size)), Some(Ok(alt)), Some(Ok(cols))) =
            (parts.next(), parts.next(), parts.next())
        else {
            bail!("tmux gave no history size");
        };
        let cols = u16::try_from(cols).unwrap_or(u16::MAX);
        // On the alternate screen tmux only keeps what was there before the
        // client started: none of the client's own lines.
        if alt != 0 {
            return Ok(HistoryCapture {
                content: String::new(),
                cols,
                lines: 0,
                alternate: true,
            });
        }
        let lines = lines.min(size);
        let start = format!("-{lines}");
        let mut args = vec!["capture-pane", "-e", "-p", "-t", &target];
        if lines > 0 {
            args.extend(["-S", &start]);
        }
        let content = self.ok(&args)?;
        Ok(HistoryCapture {
            content,
            cols,
            lines,
            alternate: false,
        })
    }

    fn let_answer(&self, name: &str, allowed: bool) -> anyhow::Result<()> {
        let target = format!("={name}:");
        let mark = super::own_pane::ANSWERS_MARK;
        let value = if allowed { "1" } else { "0" };
        self.ok(&["set-option", "-t", &target, mark, value])
            .map(drop)
    }

    fn can_fit(&self) -> bool {
        self.fits
    }

    fn fit(&self, name: &str, cols: u16, rows: u16) -> anyhow::Result<Fitting> {
        if !self.fits {
            bail!("this tmux cannot resize sessions (needs 3.0 or later)");
        }
        let target = pane(name);
        let (attached, mark) = self.fit_state(name)?;
        if attached > 0 {
            return Ok(Fitting::Attached);
        }
        if mark.is_none() {
            let own = self.show(name, "#{window_width}x#{window_height}")?;
            parse_size(&own).context("tmux gave no window size")?;
            // The mark and the hook go first: a launcher that dies after the
            // resize still leaves a way back.
            self.ok(&["set-option", "-w", "-t", &target, SIZE_MARK, &own])?;
            self.ok(&[
                "set-hook",
                "-t",
                &target,
                ATTACH_HOOK,
                "set-option -wu window-size ; set-option -wu @koine-size",
            ])?;
        }
        self.ok(&[
            "resize-window",
            "-t",
            &target,
            "-x",
            &cols.to_string(),
            "-y",
            &rows.to_string(),
        ])?;
        // Someone may have attached between the look and the resize.
        if self.fit_state(name)?.0 > 0 {
            self.unfit(name)?;
            return Ok(Fitting::Attached);
        }
        Ok(Fitting::Fitted)
    }

    fn unfit(&self, name: &str) -> anyhow::Result<()> {
        let target = pane(name);
        let (attached, mark) = self.fit_state(name)?;
        if let Some((cols, rows)) = mark
            && attached == 0
        {
            self.ok(&[
                "resize-window",
                "-t",
                &target,
                "-x",
                &cols.to_string(),
                "-y",
                &rows.to_string(),
            ])?;
        }
        if mark.is_some() || attached > 0 {
            // Back to following its clients, if any.
            self.ok(&["set-option", "-wu", "-t", &target, "window-size"])?;
        }
        self.ok(&["set-option", "-wu", "-t", &target, SIZE_MARK])?;
        if self.fits {
            self.ok(&["set-hook", "-u", "-t", &target, ATTACH_HOOK])?;
        }
        Ok(())
    }

    fn fitted(&self) -> anyhow::Result<Vec<String>> {
        // tmux prints a tab as `_`; koine's names never hold a space.
        let format = format!("#{{session_name}} #{{{SIZE_MARK}}}");
        let out = self.run(&["list-sessions".as_ref(), "-F".as_ref(), format.as_ref()])?;
        if !out.status.success() {
            return Ok(Vec::new());
        }
        Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| l.split_once(' '))
            .filter(|(name, mark)| name.starts_with(SESSION_PREFIX) && parse_size(mark).is_some())
            .map(|(name, _)| name.to_owned())
            .collect())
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

/// A pane as `capture` reads it.
#[derive(Debug, PartialEq, Eq)]
struct PaneState {
    cols: u16,
    rows: u16,
    cursor_x: u16,
    cursor_y: u16,
    alternate: bool,
    history: u32,
    attached: u32,
    fitted: bool,
}

fn parse_state(out: &str) -> Option<PaneState> {
    let mut parts = out.trim_end_matches('\n').splitn(8, ' ');
    let mut num = || parts.next()?.trim().parse::<u32>().ok();
    let [cols, rows, cursor_x, cursor_y] =
        [num()?, num()?, num()?, num()?].map(|n| u16::try_from(n).unwrap_or(u16::MAX));
    let (alternate, history, attached) = (num()? != 0, num()?, num()?);
    let fitted = parts.next().and_then(parse_size).is_some();
    Some(PaneState {
        cols,
        rows,
        cursor_x,
        cursor_y,
        alternate,
        history,
        attached,
        fitted,
    })
}

/// `<cols>x<rows>`.
fn parse_size(text: &str) -> Option<(u16, u16)> {
    let (cols, rows) = text.trim().split_once('x')?;
    Some((
        cols.parse().ok().filter(|&n| n > 0)?,
        rows.parse().ok().filter(|&n| n > 0)?,
    ))
}

/// `tmux 3.4`, `tmux 3.3a`, `tmux next-3.5`, `tmux master`: major and minor.
fn parse_version(out: &str) -> Option<(u32, u32)> {
    let version = out.split_whitespace().nth(1)?;
    let version = version.strip_prefix("next-").unwrap_or(version);
    let (major, rest) = version.split_once('.')?;
    let minor: String = rest.chars().take_while(char::is_ascii_digit).collect();
    Some((major.parse().ok()?, minor.parse().ok()?))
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
    fn reads_the_pane_state() {
        let state = parse_state("200 50 3 7 1 120 0 80x24\n").unwrap();
        assert_eq!(
            state,
            PaneState {
                cols: 200,
                rows: 50,
                cursor_x: 3,
                cursor_y: 7,
                alternate: true,
                history: 120,
                attached: 0,
                fitted: true
            }
        );
        let plain = parse_state("80 24 0 0 0 0 2 \n").unwrap();
        assert!(!plain.fitted && plain.attached == 2);
        assert_eq!(parse_state("200 50 3"), None);
        assert_eq!(parse_state("a b c d e f g"), None);
    }

    #[test]
    fn reads_sizes_and_versions() {
        assert_eq!(parse_size("80x24"), Some((80, 24)));
        assert_eq!(parse_size(""), None);
        assert_eq!(parse_size("0x24"), None);
        assert_eq!(parse_size("80"), None);
        assert_eq!(parse_version("tmux 3.4\n"), Some((3, 4)));
        assert_eq!(parse_version("tmux 3.3a"), Some((3, 3)));
        assert_eq!(parse_version("tmux next-3.5"), Some((3, 5)));
        assert_eq!(parse_version("tmux 2.8"), Some((2, 8)));
        assert_eq!(parse_version("tmux master"), None);
        assert!(parse_version("tmux 2.9").unwrap() < FIT_SINCE);
    }

    #[test]
    fn targets_the_session_by_its_exact_name() {
        assert_eq!(pane("koine-codex-a-123456"), "=koine-codex-a-123456:");
        assert_eq!(key_name(NamedKey::CtrlC), "C-c");
        assert_eq!(key_name(NamedKey::Backspace), "BSpace");
        assert_eq!(key_name(NamedKey::Newline), "C-j");
        assert_eq!(key_name(NamedKey::PageUp), "PPage");
    }

    /// Against a real tmux, each test on its own server (`tmux -L`), never
    /// the user's. `make test-tmux` runs them.
    mod real {
        use std::process::{Child, Stdio};
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::time::Duration;

        use super::*;

        static NEXT: AtomicU32 = AtomicU32::new(0);

        struct Server {
            tmux: Tmux,
            socket: String,
        }

        impl Server {
            fn new() -> Self {
                Self::with_bin(PathBuf::from("tmux"))
            }

            fn with_bin(bin: PathBuf) -> Self {
                let socket = format!(
                    "koine-test-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                );
                let tmux = Tmux::on(bin, Some(socket.clone())).expect("tmux runs");
                Self { tmux, socket }
            }

            /// A session running a shell that printed `lines` lines.
            fn session(&self, name: &str, lines: u32) {
                let script = format!("seq 1 {lines}; exec sleep 600");
                self.tmux
                    .ok(&[
                        "new-session",
                        "-d",
                        "-s",
                        name,
                        "-x",
                        "100",
                        "-y",
                        "40",
                        "--",
                        "sh",
                        "-c",
                        &script,
                    ])
                    .unwrap();
                std::thread::sleep(Duration::from_millis(300));
            }

            fn size(&self, name: &str) -> String {
                self.tmux
                    .show(name, "#{window_width}x#{window_height}")
                    .unwrap()
            }

            fn hooks(&self, name: &str) -> String {
                self.tmux
                    .ok(&["show-hooks", "-t", &pane(name)])
                    .unwrap_or_default()
            }

            /// A client attached at `cols`×`rows`, until detached. A
            /// control-mode client (`tmux -C`) needs no terminal, so the
            /// test does not depend on `script` or `stty`; tmux runs the
            /// same `client-attached` hook for it.
            fn attach(&self, name: &str, cols: u16, rows: u16) -> Child {
                let mut child = Command::new("tmux")
                    .args([
                        "-L",
                        &self.socket,
                        "-C",
                        "attach",
                        "-t",
                        &format!("={name}"),
                    ])
                    // Not a client nested in a tmux running the tests.
                    .env_remove("TMUX")
                    .env_remove("TMUX_PANE")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .expect("tmux -C attaches");
                for _ in 0..50 {
                    if self.tmux.fit_state(name).unwrap().0 > 0 {
                        let client = self
                            .tmux
                            .ok(&[
                                "list-clients",
                                "-t",
                                &format!("={name}"),
                                "-F",
                                "#{client_name}",
                            ])
                            .unwrap();
                        let client = client.lines().next().expect("a client").to_owned();
                        self.tmux
                            .ok(&[
                                "refresh-client",
                                "-t",
                                &client,
                                "-C",
                                &format!("{cols}x{rows}"),
                            ])
                            .unwrap();
                        std::thread::sleep(Duration::from_millis(200));
                        return child;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                let _ = child.kill();
                let _ = child.wait();
                panic!("the client did not attach");
            }

            fn detach(&self, name: &str, mut client: Child) {
                let _ = self.tmux.ok(&["detach-client", "-s", &format!("={name}")]);
                let _ = client.kill();
                let _ = client.wait();
                std::thread::sleep(Duration::from_millis(300));
            }
        }

        impl Drop for Server {
            fn drop(&mut self) {
                let _ = self.tmux.ok(&["kill-server"]);
            }
        }

        const S: &str = "koine-codex-p-0a1b2c";

        #[test]
        #[ignore = "needs tmux (make test-tmux)"]
        fn a_fit_is_given_back_and_leaves_nothing_behind() {
            let server = Server::new();
            server.session(S, 10);
            assert!(server.tmux.can_fit());
            assert_eq!(server.tmux.fit(S, 46, 30).unwrap(), Fitting::Fitted);
            assert_eq!(server.size(S), "46x30");
            let screen = server.tmux.capture(S).unwrap();
            assert!(screen.fitted && !screen.attached && (screen.cols, screen.rows) == (46, 30));
            assert!(server.hooks(S).contains("client-attached[86]"));
            assert_eq!(server.tmux.fitted().unwrap(), [S]);
            // A second viewer's size moves it again; its own size is kept.
            assert_eq!(server.tmux.fit(S, 60, 20).unwrap(), Fitting::Fitted);
            assert_eq!(server.size(S), "60x20");
            server.tmux.unfit(S).unwrap();
            assert_eq!(server.size(S), "100x40");
            assert!(!server.tmux.capture(S).unwrap().fitted);
            assert!(server.tmux.fitted().unwrap().is_empty());
            assert!(!server.hooks(S).contains("client-attached[86]"));
            server.tmux.unfit(S).unwrap();
            assert_eq!(server.size(S), "100x40", "restoring twice changes nothing");
        }

        #[test]
        #[ignore = "needs tmux (make test-tmux)"]
        fn a_killed_launcher_leaves_a_mark_the_next_one_restores() {
            let server = Server::new();
            server.session(S, 10);
            server.session("work", 10);
            assert_eq!(server.tmux.fit(S, 46, 30).unwrap(), Fitting::Fitted);
            // The launcher dies here; another one starts on the same server.
            let again = Tmux::on(PathBuf::from("tmux"), Some(server.socket.clone())).unwrap();
            assert_eq!(again.fitted().unwrap(), [S], "only koine's marked sessions");
            again.unfit(S).unwrap();
            assert_eq!(server.size(S), "100x40");
            assert_eq!(server.size("work"), "100x40");
        }

        #[test]
        #[ignore = "needs tmux (make test-tmux)"]
        fn someone_attaching_gets_their_size_and_blocks_new_fits() {
            let server = Server::new();
            server.session(S, 10);
            assert_eq!(server.tmux.fit(S, 46, 30).unwrap(), Fitting::Fitted);
            let client = server.attach(S, 120, 40);
            // tmux's own hook, with no launcher involved.
            assert_eq!(server.size(S), "120x40");
            let screen = server.tmux.capture(S).unwrap();
            assert!(screen.attached && !screen.fitted, "{screen:?}");
            assert!(server.tmux.fitted().unwrap().is_empty());
            assert_eq!(server.tmux.fit(S, 46, 30).unwrap(), Fitting::Attached);
            assert_eq!(server.size(S), "120x40", "never while attached");
            server.tmux.unfit(S).unwrap();
            assert_eq!(
                server.size(S),
                "120x40",
                "restoring leaves the attached size"
            );
            assert!(!server.hooks(S).contains("client-attached[86]"));
            server.detach(S, client);
        }

        /// `make test-tmux` runs it without a UTF-8 locale too.
        #[test]
        #[ignore = "needs tmux (make test-tmux)"]
        fn accents_and_tabs_arrive_whatever_the_locale() {
            let server = Server::new();
            let argv = ["sh", "-c", "printf 'Sí · ❯ 日本'; sleep 60"].map(str::to_owned);
            server.tmux.start(S, Path::new("/"), &argv).unwrap();
            assert_eq!(server.tmux.list().unwrap()[0].name, S, "split on tabs");
            for _ in 0..50 {
                if !server.tmux.capture(S).unwrap().content.trim().is_empty() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let content = server.tmux.capture(S).unwrap().content;
            assert!(content.contains("Sí · ❯ 日本"), "{content}");
        }

        /// The prompt of a client, answered through tmux with its keys.
        #[tokio::test]
        #[ignore = "needs tmux (make test-tmux)"]
        async fn a_prompt_is_answered_only_in_a_session_the_launcher_marked() {
            use crate::adapters::own_pane::{FindPane, OwnPane};
            use crate::app::prompt::{Prompt, answer};

            const PROMPT: &str = "printf 'Requesting permission for:\\n  ls -la\\n\\nRun this \
                command?\\n> 1. Yes, run command\\n  2. No, cancel\\n'; read x; clear; echo ran; sleep 60";
            let server = Server::new();
            let argv = ["sh", "-c", PROMPT].map(str::to_owned);
            server.tmux.start(S, Path::new("/"), &argv).unwrap();
            let pid = server.tmux.show(S, "#{pane_pid}").unwrap();
            let find = |pid: u32| {
                OwnPane {
                    socket: Some(server.socket.clone()),
                    client: Some(vec![pid]),
                }
                .find()
            };
            let pid = pid.parse().unwrap();
            assert!(find(pid).is_none(), "no mark yet");
            server.tmux.let_answer(S, true).unwrap();
            let own = OwnPane {
                socket: Some(server.socket.clone()),
                client: Some(vec![pid]),
            };
            assert!(own.unattended());
            let viewer = server.attach(S, 100, 40);
            assert!(!own.unattended(), "somebody is there to answer");
            server.detach(S, viewer);
            assert!(find(1).is_none(), "another client's");
            let pane = find(pid).unwrap();
            for _ in 0..50 {
                if Prompt::read(&pane.screen().unwrap()).is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            answer(&*pane, "ls -la", true).await.unwrap();
            assert!(pane.screen().unwrap().contains("ran"));
            server.tmux.let_answer(S, false).unwrap();
            assert!(find(pid).is_none(), "the mark was taken back");
        }

        #[test]
        #[ignore = "needs tmux (make test-tmux)"]
        fn a_tmux_without_resize_window_does_not_fit() {
            let dir = tempfile::tempdir().unwrap();
            let old = dir.path().join("tmux");
            std::fs::write(
                &old,
                "#!/bin/sh\n[ \"$1\" = -V ] && { echo 'tmux 2.8'; exit 0; }\nexec tmux \"$@\"\n",
            )
            .unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            let server = Server::with_bin(old);
            server.session(S, 10);
            assert!(!server.tmux.can_fit());
            assert!(server.tmux.fit(S, 46, 30).is_err());
            assert_eq!(server.size(S), "100x40");
            server.tmux.unfit(S).unwrap();
        }

        #[test]
        #[ignore = "needs tmux (make test-tmux)"]
        fn history_is_read_without_touching_the_pane_and_not_on_the_alternate_screen() {
            let server = Server::new();
            server.session(S, 300);
            let before = server.tmux.capture(S).unwrap();
            assert!(before.history > 200, "{}", before.history);
            let h = server.tmux.history(S, 100).unwrap();
            assert!(!h.alternate && h.lines == 100 && h.cols == 100);
            let lines: Vec<&str> = h.content.lines().collect();
            assert_eq!(lines.len(), 100 + 40);
            assert_eq!(lines[0].trim(), (before.history - 99).to_string());
            assert_eq!(
                server.tmux.capture(S).unwrap(),
                before,
                "reading the history changes nothing"
            );
            let all = server.tmux.history(S, 5000).unwrap();
            assert_eq!(all.lines, before.history);

            server
                .tmux
                .ok(&[
                    "new-session",
                    "-d",
                    "-s",
                    "koine-opencode-p-0a1b2c",
                    "--",
                    "sh",
                    "-c",
                    "seq 1 50; printf '\\033[?1049hUI'; exec sleep 600",
                ])
                .unwrap();
            std::thread::sleep(Duration::from_millis(300));
            let alt = server.tmux.history("koine-opencode-p-0a1b2c", 100).unwrap();
            assert!(alt.alternate && alt.content.is_empty() && alt.lines == 0);
            assert!(
                server
                    .tmux
                    .capture("koine-opencode-p-0a1b2c")
                    .unwrap()
                    .alternate
            );
        }

        #[test]
        #[ignore = "needs tmux (make test-tmux)"]
        fn newline_and_page_keys_reach_the_pane() {
            let server = Server::new();
            server
                .tmux
                .ok(&[
                    "new-session",
                    "-d",
                    "-s",
                    S,
                    "--",
                    "sh",
                    "-c",
                    "stty raw -echo; exec cat -v",
                ])
                .unwrap();
            std::thread::sleep(Duration::from_millis(300));
            server
                .tmux
                .send(
                    S,
                    &[
                        Input::Text("a".into()),
                        Input::Key(NamedKey::Newline),
                        Input::Text("b".into()),
                        Input::Key(NamedKey::PageUp),
                        Input::Key(NamedKey::PageDown),
                    ],
                )
                .unwrap();
            std::thread::sleep(Duration::from_millis(300));
            let screen = server.tmux.capture(S).unwrap().content;
            let lines: Vec<&str> = screen.lines().collect();
            // Raw mode: Control-J is a bare line feed, so `b` starts one line
            // down, one column in.
            assert_eq!(lines[0], "a", "{screen}");
            assert_eq!(lines[1], " b^[[5~^[[6~", "{screen}");
        }
    }
}
