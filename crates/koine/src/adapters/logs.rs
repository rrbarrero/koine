//! What a bridge or launcher leaves behind on its host: its log, kept in a
//! file per agent with size rotation, and why its last run ended with an
//! error. Both live under the private state directory:
//! `<state>/logs/<namespace>/<agent>.log` and `<agent>.last-failure.json`.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use chrono::{DateTime, Utc};
use koine_protocol::{AgentIdentity, LastFailure};
use tracing_subscriber::fmt::MakeWriter;

/// Size at which a log file is rotated.
pub const MAX_LOG_BYTES: u64 = 1024 * 1024;
/// Log files kept per agent, the current one included: at most
/// `MAX_LOG_BYTES * LOG_FILES` on disk.
pub const LOG_FILES: usize = 3;

/// Directory holding one namespace's logs.
pub fn log_dir(state_dir: &Path, identity: &AgentIdentity) -> PathBuf {
    state_dir.join("logs").join(identity.namespace().as_str())
}

/// The agent's current log file.
pub fn log_file(state_dir: &Path, identity: &AgentIdentity) -> PathBuf {
    log_dir(state_dir, identity).join(format!("{}.log", identity.agent_id()))
}

/// The record of the agent's last failed run.
pub fn failure_file(state_dir: &Path, identity: &AgentIdentity) -> PathBuf {
    log_dir(state_dir, identity).join(format!("{}.last-failure.json", identity.agent_id()))
}

/// Creates `dir` and its missing parents, and leaves `dir` and its
/// `logs` ancestors readable only by the owner.
fn private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // `dir` itself, and up to `logs` when it is inside one.
        let up_to_logs = dir
            .ancestors()
            .position(|d| d.file_name().is_some_and(|n| n == "logs"))
            .unwrap_or(0);
        for d in dir.ancestors().take(up_to_logs + 1) {
            fs::set_permissions(d, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

fn private_file(path: &Path, append: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true);
    if append {
        options.append(true);
    } else {
        options.write(true).truncate(true);
    }
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path)?;
    // A file made before (or by hand) may be wider: narrow it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

/// A log file that moves aside to `<name>.1`, `<name>.2`... when it
/// reaches its size, keeping `files` in all.
pub struct RotatingFile {
    path: PathBuf,
    file: File,
    len: u64,
    max_bytes: u64,
    files: usize,
}

impl RotatingFile {
    /// Opens (or creates) `path` for appending, mode 0600 in a 0700
    /// directory.
    pub fn open(path: &Path, max_bytes: u64, files: usize) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            private_dir(dir)?;
        }
        let file = private_file(path, true)?;
        let len = file.metadata()?.len();
        Ok(Self {
            path: path.to_path_buf(),
            file,
            len,
            max_bytes,
            files: files.max(1),
        })
    }

    fn numbered(&self, n: usize) -> PathBuf {
        let mut name = self.path.clone().into_os_string();
        name.push(format!(".{n}"));
        PathBuf::from(name)
    }

    fn rotate(&mut self) -> io::Result<()> {
        if self.files == 1 {
            self.file = private_file(&self.path, false)?;
            self.len = 0;
            return Ok(());
        }
        let _ = fs::remove_file(self.numbered(self.files - 1));
        for n in (1..self.files - 1).rev() {
            let from = self.numbered(n);
            if from.exists() {
                fs::rename(&from, self.numbered(n + 1))?;
            }
        }
        fs::rename(&self.path, self.numbered(1))?;
        self.file = private_file(&self.path, true)?;
        self.len = 0;
        Ok(())
    }
}

impl Write for RotatingFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.len > 0 && self.len + buf.len() as u64 > self.max_bytes {
            self.rotate()?;
        }
        let n = self.file.write(buf)?;
        self.len += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// Where the tracing layer writes once the agent is known. Until then,
/// and if the file cannot be opened, lines go nowhere (stderr has them).
#[derive(Clone, Default)]
pub struct FileSink(Arc<Mutex<Option<RotatingFile>>>);

impl FileSink {
    fn lock(&self) -> MutexGuard<'_, Option<RotatingFile>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// One write to a [`FileSink`].
pub struct SinkWriter(FileSink);

impl Write for SinkWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // Logging never fails the bridge: a full disk drops lines.
        if let Some(file) = self.0.lock().as_mut() {
            let _ = file.write_all(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(file) = self.0.lock().as_mut() {
            let _ = file.flush();
        }
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for FileSink {
    type Writer = SinkWriter;

    fn make_writer(&'a self) -> Self::Writer {
        SinkWriter(self.clone())
    }
}

/// Removes what must not leave the process in an error text: URL
/// credentials, koine tokens and long opaque strings (keys, other
/// tokens). The home directory becomes `~`. Lines are joined and the
/// result is cut to [`LastFailure::MAX_ERROR_CHARS`].
pub fn sanitize(text: &str, home: Option<&str>) -> String {
    let mut text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some(home) = home.filter(|h| h.len() > 1) {
        text = text.replace(home.trim_end_matches('/'), "~");
    }
    let words: Vec<String> = text.split(' ').map(redact_word).collect();
    let mut failure = LastFailure {
        at: DateTime::UNIX_EPOCH,
        error: words.join(" "),
    };
    failure.truncate();
    failure.error
}

fn redact_word(word: &str) -> String {
    let mut word = word.to_owned();
    // scheme://user:secret@host → scheme://***@host
    if let Some(start) = word.find("://").map(|i| i + 3) {
        let end = word[start..].find('/').map_or(word.len(), |i| start + i);
        if let Some(at) = word[start..end].rfind('@') {
            word.replace_range(start..start + at, "***");
        }
    }
    // Runs of token characters: koine tokens (`koi_...`) and any part long
    // enough to be a key or a token (24+ characters between dots).
    let is_token_char = |c: char| c.is_ascii_alphanumeric() || "_-+=.".contains(c);
    let mut out = String::with_capacity(word.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        let opaque = run.split('.').any(|part| part.len() >= 24);
        if run.starts_with("koi_") || opaque {
            out.push_str("[redacted]");
        } else {
            out.push_str(run);
        }
        run.clear();
    };
    for c in word.chars() {
        if is_token_char(c) {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// Writes the failure record, mode 0600.
pub fn record_failure(path: &Path, failure: &LastFailure) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        private_dir(dir)?;
    }
    let mut tmp = path.to_path_buf().into_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut file = private_file(&tmp, false)?;
    file.write_all(&serde_json::to_vec(failure)?)?;
    file.sync_all()?;
    fs::rename(&tmp, path)
}

/// Reads the failure record, if there is a valid one.
pub fn read_failure(path: &Path) -> Option<LastFailure> {
    let mut failure: LastFailure = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    failure.truncate();
    Some(failure)
}

/// Removes the failure record.
pub fn clear_failure(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The log file and failure record of one running bridge or launcher.
#[derive(Clone, Default)]
pub struct Journal {
    sink: FileSink,
    failure: Arc<Mutex<Option<PathBuf>>>,
}

impl Journal {
    /// The writer to hand to the tracing layer.
    pub fn sink(&self) -> FileSink {
        self.sink.clone()
    }

    /// Starts logging to the agent's file and returns why its previous run
    /// failed, if it did. Problems with the files are logged, not fatal.
    pub fn attach(&self, state_dir: &Path, identity: &AgentIdentity) -> Option<LastFailure> {
        let log = log_file(state_dir, identity);
        match RotatingFile::open(&log, MAX_LOG_BYTES, LOG_FILES) {
            Ok(file) => *self.sink.lock() = Some(file),
            Err(e) => tracing::warn!("cannot write the log file {}: {e}", log.display()),
        }
        let path = failure_file(state_dir, identity);
        let previous = read_failure(&path);
        *self
            .failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(path);
        previous
    }

    /// Records how the run ended: the error, or a clean end that clears the
    /// previous record. Does nothing before [`Self::attach`].
    pub fn finish(&self, result: &anyhow::Result<()>, now: DateTime<Utc>) {
        let path = self
            .failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let Some(path) = path else { return };
        let outcome = match result {
            Ok(()) => clear_failure(&path),
            Err(e) => {
                let home = std::env::var("HOME").ok();
                record_failure(
                    &path,
                    &LastFailure {
                        at: now,
                        error: sanitize(&format!("{e:#}"), home.as_deref()),
                    },
                )
            }
        };
        if let Err(e) = outcome {
            tracing::warn!("cannot update {}: {e}", path.display());
        }
    }
}

#[cfg(test)]
mod tests;
