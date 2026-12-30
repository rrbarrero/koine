//! The last role koined gave an agent, in
//! `<state>/roles/<namespace>/<agent>.json`, readable only by its user.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use koine_protocol::AgentIdentity;

use super::profiles::write_private;
use crate::app::role::SavedRole;
use crate::ports::RoleStore;

/// The file of one agent.
#[derive(Debug, Clone)]
pub struct RoleFile {
    path: PathBuf,
}

impl RoleFile {
    /// The file of `identity` under `state_dir`.
    pub fn new(state_dir: &Path, identity: &AgentIdentity) -> Self {
        Self {
            path: state_dir
                .join("roles")
                .join(identity.namespace().as_str())
                .join(format!("{}.json", identity.agent_id())),
        }
    }
}

impl RoleStore for RoleFile {
    fn load(&self) -> Option<SavedRole> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => return None,
            Err(e) => {
                tracing::warn!("could not read the saved role: {e}");
                return None;
            }
        };
        serde_json::from_slice(&bytes)
            .inspect_err(|e| tracing::warn!("ignoring the saved role, malformed: {e}"))
            .ok()
    }

    fn save(&self, role: Option<&SavedRole>) -> anyhow::Result<()> {
        match role {
            Some(role) => write_private(&self.path, &serde_json::to_vec(role)?),
            None => match std::fs::remove_file(&self.path) {
                Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::role::Role;

    #[test]
    fn it_is_kept_private_replaced_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let file = |id: &str| RoleFile::new(dir.path(), &AgentIdentity::parse(id).unwrap());
        let saved = |text: &str| SavedRole {
            role: Role {
                text: text.into(),
                updated_at: chrono::DateTime::UNIX_EPOCH,
            },
            read_at: chrono::DateTime::UNIX_EPOCH,
        };
        let ann = file("team:ann");
        assert_eq!(ann.load(), None);
        ann.save(None).unwrap();
        ann.save(Some(&saved("a"))).unwrap();
        ann.save(Some(&saved("b"))).unwrap();
        assert_eq!(ann.load(), Some(saved("b")));
        assert_eq!(file("team:bob").load(), None, "each its own");
        assert_eq!(file("other:ann").load(), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&ann.path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        ann.save(None).unwrap();
        assert_eq!(ann.load(), None);
        write_private(&ann.path, b"{").unwrap();
        assert_eq!(ann.load(), None, "malformed");
    }
}
