//! What `koine wait` reads: how many messages the agent has not read, kept
//! by its bridge in `<state>/unread/<namespace>/<agent>.json`, with who sent
//! them and never their text. The bridge holds a lock on `<agent>.lock` while
//! it runs; the system releases it however the bridge ends, so a file left
//! behind by a dead bridge is never taken for a live one.

use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use koine_protocol::AgentIdentity;

use super::profiles::{create_private_dir, write_private};
use crate::ports::{Unread, UnreadSignal};

/// How often a bridge tries again to take a lock the previous one, still
/// closing, holds.
const LEASE_RETRY: Duration = Duration::from_millis(200);
/// Largest file read.
const MAX_BYTES: u64 = 64 * 1024;

fn paths(state_dir: &Path, identity: &AgentIdentity) -> (PathBuf, PathBuf) {
    let dir = state_dir.join("unread").join(identity.namespace().as_str());
    let file = |ext: &str| dir.join(format!("{}.{ext}", identity.agent_id()));
    (file("json"), file("lock"))
}

#[derive(Default)]
struct State {
    /// The held lock; nothing is written without it.
    lease: Option<File>,
    unread: Unread,
}

/// The bridge's side.
pub struct UnreadFile {
    path: PathBuf,
    state: Mutex<State>,
}

impl UnreadFile {
    /// Announces for `identity` under `state_dir` once the lock is free,
    /// which it is at once unless another bridge of the agent is closing.
    pub fn open(state_dir: &Path, identity: &AgentIdentity) -> anyhow::Result<Arc<Self>> {
        let (path, lock_path) = paths(state_dir, identity);
        create_private_dir(path.parent().expect("a path in a directory"))?;
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(false);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let lock = options.open(lock_path)?;
        let this = Arc::new(Self {
            path,
            state: Mutex::default(),
        });
        if let Some(lock) = this.lease(lock) {
            let waiting = Arc::downgrade(&this);
            tokio::spawn(async move {
                let mut lock = Some(lock);
                while let Some(held) = lock.take() {
                    tokio::time::sleep(LEASE_RETRY).await;
                    let Some(this) = waiting.upgrade() else {
                        return;
                    };
                    lock = this.lease(held);
                }
            });
        }
        Ok(this)
    }

    /// Takes the lock and announces, or gives `lock` back.
    fn lease(&self, lock: File) -> Option<File> {
        if lock.try_lock().is_err() {
            return Some(lock);
        }
        let mut state = self.state.lock().expect("unread state");
        state.lease = Some(lock);
        self.write(&state.unread);
        None
    }

    fn write(&self, unread: &Unread) {
        let written = serde_json::to_vec(unread)
            .map_err(anyhow::Error::from)
            .and_then(|json| write_private(&self.path, &json));
        if let Err(e) = written {
            tracing::warn!("`koine wait` will not see the unread messages: {e:#}");
        }
    }
}

impl UnreadSignal for UnreadFile {
    fn announce(&self, unread: Unread) {
        let mut state = self.state.lock().expect("unread state");
        if state.unread == unread {
            return;
        }
        state.unread = unread;
        if state.lease.is_some() {
            self.write(&state.unread);
        }
    }
}

/// What the running bridge of `identity` announces. `None`: no bridge that
/// announces is running.
pub fn read(state_dir: &Path, identity: &AgentIdentity) -> io::Result<Option<Unread>> {
    let (path, lock_path) = paths(state_dir, identity);
    let missing = |e: &io::Error| e.kind() == io::ErrorKind::NotFound;
    let lock = match File::open(lock_path) {
        Ok(lock) => lock,
        Err(e) if missing(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    // Shared, so two readers do not take each other for the bridge.
    match lock.try_lock_shared() {
        Ok(()) => return Ok(None),
        Err(TryLockError::WouldBlock) => {}
        Err(TryLockError::Error(e)) => return Err(e),
    }
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if !meta.is_file() || meta.len() > MAX_BYTES => {
            return Err(io::Error::other(format!(
                "{} is not a koine file",
                path.display()
            )));
        }
        Ok(_) => {}
        // The bridge is about to write it.
        Err(e) if missing(&e) => return Ok(Some(Unread::default())),
        Err(e) => return Err(e),
    }
    let json = std::fs::read(&path)?;
    Ok(Some(serde_json::from_slice(&json)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::eventually;

    fn id() -> AgentIdentity {
        AgentIdentity::parse("default:me").unwrap()
    }

    fn unread(count: usize) -> Unread {
        Unread {
            count,
            from: vec!["bob".into()],
            ready_at: None,
        }
    }

    #[tokio::test]
    async fn what_a_bridge_announces_is_read_only_while_it_runs() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read(dir.path(), &id()).unwrap(), None);
        let file = UnreadFile::open(dir.path(), &id()).unwrap();
        assert_eq!(read(dir.path(), &id()).unwrap(), Some(Unread::default()));
        file.announce(unread(2));
        assert_eq!(read(dir.path(), &id()).unwrap(), Some(unread(2)));
        // Its file stays, and counts for nothing.
        drop(file);
        eventually(|| read(dir.path(), &id()).unwrap().is_none().then_some(())).await;
        let _file = UnreadFile::open(dir.path(), &id()).unwrap();
        let announced = eventually(|| read(dir.path(), &id()).unwrap()).await;
        assert_eq!(announced, Unread::default());
    }

    #[tokio::test]
    async fn a_bridge_takes_over_from_the_one_that_is_closing() {
        let dir = tempfile::tempdir().unwrap();
        let old = UnreadFile::open(dir.path(), &id()).unwrap();
        let new = UnreadFile::open(dir.path(), &id()).unwrap();
        new.announce(unread(3));
        assert_eq!(read(dir.path(), &id()).unwrap(), Some(Unread::default()));
        drop(old);
        eventually(|| {
            let announced = read(dir.path(), &id()).unwrap()?;
            (announced == unread(3)).then_some(())
        })
        .await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = UnreadFile::open(dir.path(), &id()).unwrap();
        file.announce(unread(1));
        let (json, lock) = paths(dir.path(), &id());
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&json), mode(&lock)), (0o600, 0o600));
        assert_eq!(mode(json.parent().unwrap()), 0o700);
    }
}
