//! Secrets read from files. They are never taken from the command line,
//! and a file other users can read is refused.

use std::fmt;
use std::path::Path;

use anyhow::{Context, bail};

/// A secret string whose `Debug` and `Display` never show it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wraps `value`.
    pub fn new(value: String) -> Self {
        Self(value)
    }

    /// The secret itself.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

/// Fails if `path` is readable or writable by group or others.
pub fn check_private(path: &Path) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)
            .with_context(|| format!("cannot read {}", path.display()))?
            .permissions()
            .mode();
        if mode & 0o077 != 0 {
            bail!(
                "{} must not be accessible by group or others (chmod 600)",
                path.display()
            );
        }
    }
    Ok(())
}

/// Reads a one-line secret from a private file.
pub fn read_secret_file(path: &Path) -> anyhow::Result<Secret> {
    check_private(path)?;
    let value = std::fs::read_to_string(path)
        .with_context(|| format!("cannot read {}", path.display()))?
        .trim()
        .to_owned();
    if value.is_empty() || value.contains(char::is_whitespace) {
        bail!("{} must contain one secret on one line", path.display());
    }
    Ok(Secret(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, mode: u32, content: &str) -> std::path::PathBuf {
        let path = dir.join(format!("secret-{mode:o}"));
        std::fs::write(&path, content).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        path
    }

    #[test]
    fn reads_a_private_file() {
        let dir = tempfile::tempdir().unwrap();
        let s = read_secret_file(&write(dir.path(), 0o600, "koi_abc.def\n")).unwrap();
        assert_eq!(s.expose(), "koi_abc.def");
        assert_eq!(format!("{s:?}"), "Secret(***)");
    }

    #[cfg(unix)]
    #[test]
    fn refuses_files_others_can_read() {
        let dir = tempfile::tempdir().unwrap();
        for mode in [0o644, 0o640, 0o604, 0o660] {
            let err = read_secret_file(&write(dir.path(), mode, "x")).unwrap_err();
            assert!(err.to_string().contains("chmod 600"), "{mode:o}: {err}");
        }
    }

    #[test]
    fn refuses_empty_or_multi_word_content() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_secret_file(&write(dir.path(), 0o600, "  \n")).is_err());
        assert!(read_secret_file(&write(dir.path(), 0o400, "a b")).is_err());
    }
}
