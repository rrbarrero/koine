//! How a bridge knows about the `koine wait` of its agent, next to what it
//! announces to it (see [`super::unread_file`]): each one holds a shared
//! lock on `<agent>.waiting` while it runs, which the system releases however
//! it ends, and leaves a new random mark in `<agent>.waited` when it starts,
//! so one that came and went is noticed too. Neither says anything about the
//! messages.

use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use koine_protocol::AgentIdentity;

use super::profiles::{create_private_dir, write_private};
use crate::ports::WaitWatch;

/// How long a wait insists on its lock, which a bridge looking at it can
/// hold for an instant.
const LOCK_LIMIT: Duration = Duration::from_secs(1);
const LOCK_RETRY: Duration = Duration::from_millis(10);

fn paths(state_dir: &Path, identity: &AgentIdentity) -> (PathBuf, PathBuf) {
    let dir = state_dir.join("unread").join(identity.namespace().as_str());
    let file = |ext: &str| dir.join(format!("{}.{ext}", identity.agent_id()));
    (file("waiting"), file("waited"))
}

/// The side of `koine wait`: it shows as running until this is dropped.
#[derive(Debug)]
pub struct WaitPresence {
    _lock: File,
}

impl WaitPresence {
    /// Shows that a wait for `identity` runs.
    pub fn announce(state_dir: &Path, identity: &AgentIdentity) -> anyhow::Result<Self> {
        let (lock_path, mark_path) = paths(state_dir, identity);
        create_private_dir(lock_path.parent().expect("a path in a directory"))?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let lock = options.open(lock_path)?;
        // The mark even without the lock: that this one was used is known.
        let locked = lock_shared(&lock);
        write_private(
            &mark_path,
            uuid::Uuid::new_v4().simple().to_string().as_bytes(),
        )?;
        locked?;
        Ok(Self { _lock: lock })
    }
}

fn lock_shared(lock: &File) -> Result<(), TryLockError> {
    let started = Instant::now();
    loop {
        match lock.try_lock_shared() {
            Err(TryLockError::WouldBlock) if started.elapsed() < LOCK_LIMIT => {
                std::thread::sleep(LOCK_RETRY);
            }
            result => return result,
        }
    }
}

struct Seen {
    /// The mark there was when the bridge started.
    mark: Option<Vec<u8>>,
    used: bool,
}

/// The bridge's side.
pub struct WaitPresenceWatch {
    lock_path: PathBuf,
    mark_path: PathBuf,
    seen: Mutex<Seen>,
}

impl WaitPresenceWatch {
    /// Watches the waits for `identity`, from now on. A wait only shows once
    /// it sees a bridge, so open this before announcing the bridge.
    pub fn open(state_dir: &Path, identity: &AgentIdentity) -> Self {
        let (lock_path, mark_path) = paths(state_dir, identity);
        let mark = std::fs::read(&mark_path).ok();
        // One that followed the previous bridge is this one's too.
        let used = is_running(&lock_path);
        Self {
            lock_path,
            mark_path,
            seen: Mutex::new(Seen { mark, used }),
        }
    }
}

/// Whether some wait holds the lock. When it cannot be known, yes: nobody is
/// told to run another one.
fn is_running(lock_path: &Path) -> bool {
    match File::open(lock_path) {
        Ok(lock) => lock.try_lock().is_err(),
        Err(e) => e.kind() != io::ErrorKind::NotFound,
    }
}

impl WaitWatch for WaitPresenceWatch {
    fn stopped(&self) -> bool {
        // Held to the end: two looks at once would take each other for a wait.
        let mut seen = self.seen.lock().expect("wait watch");
        if !seen.used {
            seen.used = match std::fs::read(&self.mark_path) {
                Ok(mark) => seen.mark.as_ref() != Some(&mark),
                Err(_) => false,
            };
        }
        seen.used && !is_running(&self.lock_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::eventually;

    fn id() -> AgentIdentity {
        AgentIdentity::parse("default:me").unwrap()
    }

    fn watch(dir: &Path) -> WaitPresenceWatch {
        WaitPresenceWatch::open(dir, &id())
    }

    fn wait(dir: &Path) -> WaitPresence {
        WaitPresence::announce(dir, &id()).unwrap()
    }

    /// Until the lock of a dropped wait is free (see [`eventually`]).
    async fn stops(watch: &WaitPresenceWatch) {
        eventually(|| watch.stopped().then_some(())).await;
    }

    #[tokio::test]
    async fn a_wait_counts_only_if_this_bridge_saw_it_used() {
        let dir = tempfile::tempdir().unwrap();
        let first = watch(dir.path());
        assert!(!first.stopped(), "never used");
        // It came and went between two looks.
        drop(wait(dir.path()));
        stops(&first).await;
        // Of an earlier bridge: its mark stays and says nothing.
        // (Opened until the lock the first one just looked at is free.)
        let second = eventually(|| {
            let second = watch(dir.path());
            (!second.stopped()).then_some(second)
        })
        .await;
        drop(wait(dir.path()));
        stops(&second).await;
    }

    #[tokio::test]
    async fn it_has_stopped_when_none_of_several_runs() {
        let dir = tempfile::tempdir().unwrap();
        let watch = watch(dir.path());
        let (one, two) = (wait(dir.path()), wait(dir.path()));
        assert!(!watch.stopped());
        drop(one);
        // Long enough for its lock to go, whoever holds a copy.
        for _ in 0..10 {
            assert!(!watch.stopped(), "the other one still runs");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        drop(two);
        stops(&watch).await;
        let _again = wait(dir.path());
        assert!(!watch.stopped());
    }

    #[tokio::test]
    async fn a_wait_that_outlives_a_bridge_counts_for_the_next() {
        let dir = tempfile::tempdir().unwrap();
        let running = wait(dir.path());
        let watch = watch(dir.path());
        assert!(!watch.stopped());
        drop(running);
        stops(&watch).await;
    }

    #[cfg(unix)]
    #[test]
    fn the_files_are_private_and_say_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let _wait = wait(dir.path());
        let (lock, mark) = paths(dir.path(), &id());
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&lock), mode(&mark)), (0o600, 0o600));
        assert_eq!(mode(lock.parent().unwrap()), 0o700);
        assert_eq!(std::fs::read(&lock).unwrap(), b"");
        assert_eq!(std::fs::read(&mark).unwrap().len(), 32);
    }
}
