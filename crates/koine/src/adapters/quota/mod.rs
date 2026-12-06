//! Client quota adapters: file-backed readers and the `koine statusline` capture helper.

pub mod antigravity;
pub mod file;
pub mod statusline;

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::config::Target;
use crate::ports::QuotaProvider;

/// Default poll interval for file-backed quota providers (20 seconds).
pub const DEFAULT_POLL_INTERVAL: Duration = Duration::from_secs(20);

/// Resolves the private koine state directory: `$KOINE_STATE_DIR`, else
/// `$XDG_STATE_HOME/koine` (if absolute), else `$HOME/.local/state/koine`.
pub fn default_state_dir() -> Option<PathBuf> {
    state_dir_from(
        std::env::var_os("KOINE_STATE_DIR")
            .as_deref()
            .map(Path::new),
        std::env::var_os("XDG_STATE_HOME").as_deref().map(Path::new),
        std::env::var_os("HOME").as_deref().map(Path::new),
    )
}

/// Pure version of [`default_state_dir`] for tests.
pub fn state_dir_from(
    koine_state: Option<&Path>,
    xdg_state: Option<&Path>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    koine_state
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .or_else(|| {
            xdg_state
                .filter(|p| p.is_absolute())
                .map(|p| p.join("koine"))
        })
        .or_else(|| {
            home.filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.join(".local/state/koine"))
        })
}

/// Path to the private per-client quota snapshot file: `<state>/quota/<client>.json`.
pub fn quota_file(state_dir: &Path, client: &str) -> PathBuf {
    state_dir.join("quota").join(format!("{client}.json"))
}

/// Builds the quota provider for `target`, if supported.
pub fn build_provider(target: Target, state_dir: Option<&Path>) -> Option<Box<dyn QuotaProvider>> {
    let dir = state_dir?;
    match target {
        Target::Antigravity => Some(Box::new(file::FileQuotaProvider::new(
            quota_file(dir, Target::Antigravity.as_str()),
            DEFAULT_POLL_INTERVAL,
        ))),
        Target::Claude | Target::Codex | Target::Opencode | Target::Zeroclaw | Target::Generic => {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_state_dir_precedence() {
        assert_eq!(
            state_dir_from(
                Some(Path::new("/custom/state")),
                Some(Path::new("/xdg")),
                Some(Path::new("/u"))
            ),
            Some(PathBuf::from("/custom/state"))
        );
        assert_eq!(
            state_dir_from(None, Some(Path::new("/xdg")), Some(Path::new("/u"))),
            Some(PathBuf::from("/xdg/koine"))
        );
        // Relative XDG_STATE_HOME is ignored per XDG spec.
        assert_eq!(
            state_dir_from(None, Some(Path::new("rel")), Some(Path::new("/u"))),
            Some(PathBuf::from("/u/.local/state/koine"))
        );
        assert_eq!(state_dir_from(None, None, None), None);
    }

    #[test]
    fn quota_file_uses_client_name() {
        assert_eq!(
            quota_file(Path::new("/state"), "antigravity"),
            PathBuf::from("/state/quota/antigravity.json")
        );
    }
}
