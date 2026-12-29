//! `koine wait`: blocks until the agent has unread messages, for clients
//! that do not show them on their own but can leave a command running in the
//! background. It reads what the agent's bridge announces on this host: no
//! connection, no credentials and no message text.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use chrono::Utc;
use koine_protocol::AgentIdentity;

use crate::adapters::profiles::{ProfileDir, project_root};
use crate::adapters::wait_presence::WaitPresence;
use crate::adapters::{quota::default_state_dir, unread_file};
use crate::config::{Target, WaitArgs};
use crate::ports::Unread;

/// Exit code: the agent has unread messages.
pub const UNREAD: i32 = 0;
/// Exit code: no bridge of the agent announces its messages, after the grace
/// or when `--timeout` passed.
pub const NO_BRIDGE: i32 = 3;
/// Exit code: `--timeout` passed with nothing unread.
pub const TIMED_OUT: i32 = 4;

/// Clients whose bridge can be bound to a project.
const TARGETS: [Target; 6] = [
    Target::Claude,
    Target::Codex,
    Target::Opencode,
    Target::Antigravity,
    Target::Zeroclaw,
    Target::Generic,
];

/// How often the announcement is read, and how long a bridge may be gone
/// before giving up (a client restarting it takes some seconds).
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    /// Between two reads.
    pub every: Duration,
    /// With no bridge.
    pub grace: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            every: Duration::from_secs(1),
            grace: Duration::from_secs(10),
        }
    }
}

/// How a wait ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// There are unread messages.
    Unread(Unread),
    /// No bridge announces.
    NoBridge,
    /// Nothing within the timeout.
    TimedOut,
}

/// Runs `koine wait` and returns its exit code.
pub fn run(args: &WaitArgs) -> anyhow::Result<i32> {
    let agent = match &args.agent {
        Some(agent) => agent
            .parse::<crate::adapters::profiles::ProfileRef>()?
            .identity(),
        None => {
            let cwd = std::env::current_dir().context("cannot read the working directory")?;
            project_agent(&ProfileDir::from_env()?, &project_root(&cwd)?, args.target)?
        }
    };
    let state_dir = default_state_dir().context("no state directory: set KOINE_STATE_DIR")?;
    let timeout = args.timeout.map(Duration::from_secs);
    let outcome = wait(&state_dir, &agent, timeout, Pace::default())?;
    Ok(match outcome {
        Outcome::Unread(unread) => {
            println!("{}", line(&agent, &unread));
            UNREAD
        }
        Outcome::NoBridge => {
            eprintln!(
                "koine wait: no running bridge announces messages for {agent}. Start its client; \
                 if it is running, restart it to load this version of koine ({})",
                crate::config::VERSION
            );
            NO_BRIDGE
        }
        Outcome::TimedOut => {
            eprintln!("koine wait: no unread messages for {agent} before the timeout");
            TIMED_OUT
        }
    })
}

fn line(agent: &AgentIdentity, unread: &Unread) -> String {
    let s = if unread.count == 1 { "" } else { "s" };
    format!(
        "{} unread koine message{s} for {agent}, from {}: read with the inbox tool",
        unread.count,
        unread.from.join(", ")
    )
}

/// The agent bound to the project at `root`, for `target` or whatever client
/// has one.
fn project_agent(
    dirs: &ProfileDir,
    root: &Path,
    target: Option<Target>,
) -> anyhow::Result<AgentIdentity> {
    let mut found = Vec::new();
    for t in TARGETS {
        if target.is_none_or(|only| only == t)
            && let Some(profile) = dirs.project_binding(t, root)?
        {
            found.push((t, profile));
        }
    }
    match found.as_slice() {
        [(_, one)] => Ok(one.identity()),
        [] => bail!(
            "no koine agent{} in {}: name it with --agent <namespace>/<agent_id> (`koine status` \
             lists the ones of this machine)",
            target.map_or_else(String::new, |t| format!(" for {}", t.as_str())),
            root.display()
        ),
        many => bail!(
            "several koine agents in {}: {}. Choose one with --target or --agent",
            root.display(),
            many.iter()
                .map(|(t, p)| format!("{p} ({})", t.as_str()))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Waits until `agent` has unread messages, its bridge is gone for longer
/// than `pace.grace` or `timeout` passes. It looks at what is unread, not at
/// what arrives: a message that came before the call ends it at once. With no
/// bridge at the end of `timeout`, that is the outcome.
pub fn wait(
    state_dir: &Path,
    agent: &AgentIdentity,
    timeout: Option<Duration>,
    pace: Pace,
) -> anyhow::Result<Outcome> {
    let started = Instant::now();
    let mut gone: Option<Instant> = None;
    let mut presence = None;
    loop {
        let announced =
            unread_file::read(state_dir, agent).context("reading the unread messages")?;
        if announced.is_some() && presence.is_none() {
            // Only for the bridge's reminders: the wait works without it.
            presence = Some(WaitPresence::announce(state_dir, agent).ok());
        }
        match announced {
            Some(unread) if unread.ready(Utc::now()) => return Ok(Outcome::Unread(unread)),
            Some(_) => gone = None,
            None if gone.get_or_insert_with(Instant::now).elapsed() >= pace.grace => {
                return Ok(Outcome::NoBridge);
            }
            None => {}
        }
        let left = timeout.map(|t| t.saturating_sub(started.elapsed()));
        if left.is_some_and(|l| l.is_zero()) {
            return Ok(match gone {
                Some(_) => Outcome::NoBridge,
                None => Outcome::TimedOut,
            });
        }
        std::thread::sleep(left.map_or(pace.every, |l| l.min(pace.every)));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::adapters::unread_file::UnreadFile;
    use crate::app::inbox::Inbox;
    use crate::testing::{FakeTarget, eventually, inbound};

    const PACE: Pace = Pace {
        every: Duration::from_millis(5),
        grace: Duration::from_millis(300),
    };
    const SHORT: Option<Duration> = Some(Duration::from_millis(60));

    fn me() -> AgentIdentity {
        AgentIdentity::parse("default:me").unwrap()
    }

    fn bridge(dir: &Path) -> Inbox {
        let signal = UnreadFile::open(dir, &me()).unwrap();
        Inbox::new(Arc::new(FakeTarget::claude_like()), None, None).with_unread_signal(signal)
    }

    async fn waited(dir: &Path, timeout: Option<Duration>) -> Outcome {
        let dir = dir.to_owned();
        tokio::task::spawn_blocking(move || wait(&dir, &me(), timeout, PACE).unwrap())
            .await
            .unwrap()
    }

    fn count(outcome: Outcome) -> usize {
        match outcome {
            Outcome::Unread(unread) => unread.count,
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_ends_with_what_is_unread_and_not_with_what_was_read() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = bridge(dir.path());
        assert_eq!(waited(dir.path(), SHORT).await, Outcome::TimedOut);

        // While it waits.
        let waiting = tokio::spawn({
            let dir = dir.path().to_owned();
            async move { waited(&dir, None).await }
        });
        inbox.receive(inbound("m1", "bob", None)).await;
        assert_eq!(count(waiting.await.unwrap()), 1);
        // Before it starts, as after an inbox that was read too early.
        inbox.receive(inbound("m2", "ann", None)).await;
        assert_eq!(count(waited(dir.path(), None).await), 2);
        // Read: nothing left from before, even for a wait started at once.
        assert_eq!(inbox.take_pending(None).await.len(), 2);
        assert_eq!(waited(dir.path(), SHORT).await, Outcome::TimedOut);
    }

    /// Messages keep arriving while the agent reads and waits again: it
    /// ends up with every one, and no wait ends for nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn no_message_is_lost_between_reading_and_waiting_again() {
        const MESSAGES: usize = 40;
        let dir = tempfile::tempdir().unwrap();
        let inbox = bridge(dir.path());
        let sender = tokio::spawn({
            let inbox = inbox.clone();
            async move {
                for n in 0..MESSAGES {
                    // From the operator: not held by the turn limit.
                    let mut msg = inbound(&format!("m{n}"), "bob", None);
                    msg.from_user = true;
                    inbox.receive(msg).await;
                    tokio::time::sleep(Duration::from_millis(n as u64 % 7)).await;
                }
            }
        });
        let mut read = 0;
        while read < MESSAGES {
            assert!(count(waited(dir.path(), Some(Duration::from_secs(20))).await) > 0);
            let messages = inbox.take_pending(None).await.len();
            assert!(messages > 0, "woken for nothing");
            read += messages;
        }
        sender.await.unwrap();
        assert_eq!(read, MESSAGES);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_gives_up_without_a_bridge_but_not_while_one_restarts() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(waited(dir.path(), None).await, Outcome::NoBridge);

        let first = bridge(dir.path());
        let waiting = tokio::spawn({
            let dir = dir.path().to_owned();
            async move { waited(&dir, None).await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        drop(first);
        tokio::time::sleep(Duration::from_millis(50)).await;
        // Its lock may be busy for an instant; it would try again by itself,
        // but too close to the end of the grace.
        let second = eventually(|| {
            let second = bridge(dir.path());
            let announces = unread_file::read(dir.path(), &me()).unwrap().is_some();
            announces.then_some(second)
        })
        .await;
        tokio::time::sleep(PACE.grace).await;
        assert!(!waiting.is_finished(), "it follows the new bridge");
        drop(second);
        assert_eq!(waiting.await.unwrap(), Outcome::NoBridge);
    }

    #[tokio::test]
    async fn a_timeout_shorter_than_the_grace_still_says_there_is_no_bridge() {
        let dir = tempfile::tempdir().unwrap();
        let slow = Pace {
            grace: Duration::from_secs(60),
            ..PACE
        };
        let short = || wait(dir.path(), &me(), SHORT, slow).unwrap();
        assert_eq!(short(), Outcome::NoBridge);
        assert!(!dir.path().join("unread").exists(), "it leaves nothing");
        let _bridge = bridge(dir.path());
        assert_eq!(short(), Outcome::TimedOut);
    }

    #[tokio::test]
    async fn the_bridge_knows_of_a_wait_that_ends_at_once() {
        use crate::adapters::wait_presence::WaitPresenceWatch;
        use crate::ports::WaitWatch as _;
        let dir = tempfile::tempdir().unwrap();
        let watch = WaitPresenceWatch::open(dir.path(), &me());
        let inbox = bridge(dir.path());
        inbox.receive(inbound("m1", "bob", None)).await;
        assert!(!watch.stopped());
        assert_eq!(count(waited(dir.path(), None).await), 1);
        eventually(|| watch.stopped().then_some(())).await;
    }

    #[test]
    fn the_line_says_how_many_and_from_whom() {
        let unread = |count, from: &[&str]| Unread {
            count,
            from: from.iter().map(|f| (*f).to_owned()).collect(),
            ready_at: None,
        };
        assert_eq!(
            line(&me(), &unread(1, &["bob"])),
            "1 unread koine message for default:me, from bob: read with the inbox tool"
        );
        assert!(
            line(&me(), &unread(3, &["bob", "operator"]))
                .starts_with("3 unread koine messages for default:me, from bob, operator:")
        );
    }

    #[test]
    fn the_agent_is_the_one_bound_to_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = ProfileDir::new(dir.path().join("config"));
        let root = dir.path().join("app");
        let bind = |target: Target, id: &str| {
            // As the bridge does, without the enrolled profile behind it.
            dirs.bind_unchecked(target, &root, &format!("default/{id}").parse().unwrap());
        };
        let agent = |target| project_agent(&dirs, &root, target);
        let none = agent(None).unwrap_err().to_string();
        assert!(none.contains("--agent"), "{none}");
        bind(Target::Claude, "box-claude-app");
        assert_eq!(agent(None).unwrap().to_string(), "default:box-claude-app");
        bind(Target::Generic, "box-generic-app");
        let several = agent(None).unwrap_err().to_string();
        assert!(
            several.contains("default/box-claude-app (claude), default/box-generic-app (generic)"),
            "{several}"
        );
        assert_eq!(
            agent(Some(Target::Generic)).unwrap().to_string(),
            "default:box-generic-app"
        );
        let codex = agent(Some(Target::Codex)).unwrap_err().to_string();
        assert!(codex.contains("for codex"), "{codex}");
    }
}
