//! Private file-backed quota storage (`<state>/quota/<client>.json`, mode `0600`)
//! and a polling [`QuotaProvider`] that checks file `mtime` before reading.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::Context;
use async_trait::async_trait;
use koine_protocol::AgentQuota;
use tokio::sync::mpsc;

use crate::adapters::profiles::write_private;
use crate::adapters::secrets::check_private;
use crate::app::quota::{HEARTBEAT_INTERVAL_SECS, REMAINING_EPSILON, RESET_TOLERANCE_SECS};
use crate::ports::QuotaProvider;

/// Writes `quota` atomically to `path` (mode `0600` in a `0700` dir) only when
/// the file does not exist yet, its contents differ semantically from `quota`,
/// or at least [`HEARTBEAT_INTERVAL_SECS`] have passed since the previous write.
/// Returns `Ok(true)` if the file was written, `Ok(false)` if skipped.
pub fn write_quota_if_changed(path: &Path, quota: &AgentQuota) -> anyhow::Result<bool> {
    let Some(norm) = quota.clone().normalized() else {
        return Ok(false);
    };
    if let Ok(Some(existing)) = read_quota_file(path) {
        let similar = existing.semantically_similar(&norm, REMAINING_EPSILON, RESET_TOLERANCE_SECS);
        let age = norm
            .measured_at
            .signed_duration_since(existing.measured_at)
            .num_seconds();
        if similar && age < HEARTBEAT_INTERVAL_SECS {
            return Ok(false);
        }
    }
    let mut bytes = serde_json::to_vec(&norm)?;
    bytes.push(b'\n');
    write_private(path, &bytes)?;
    Ok(true)
}

/// Reads and validates a private quota snapshot file. Returns `Ok(None)` when
/// the file does not exist yet.
pub fn read_quota_file(path: &Path) -> anyhow::Result<Option<AgentQuota>> {
    match path.symlink_metadata() {
        Ok(meta) if meta.file_type().is_symlink() => {
            anyhow::bail!("{} must not be a symlink", path.display());
        }
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("inspecting {}", path.display())),
    }
    check_private(path)?;
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let quota: AgentQuota =
        serde_json::from_slice(&bytes).with_context(|| format!("parsing {}", path.display()))?;
    if !quota.is_valid() {
        anyhow::bail!("{} contains an invalid quota snapshot", path.display());
    }
    Ok(Some(quota))
}

/// File stamp used to avoid re-reading unchanged files on every poll tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: SystemTime,
    len: u64,
}

fn stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
    Some(FileStamp {
        modified: meta.modified().ok()?,
        len: meta.len(),
    })
}

/// Polls a private per-client quota JSON file whenever its `mtime` changes.
pub struct FileQuotaProvider {
    path: PathBuf,
    poll_interval: Duration,
}

impl FileQuotaProvider {
    /// Creates a provider reading `path` every `poll_interval`.
    pub fn new(path: PathBuf, poll_interval: Duration) -> Self {
        Self {
            path,
            poll_interval,
        }
    }
}

#[async_trait]
impl QuotaProvider for FileQuotaProvider {
    async fn run(self: Box<Self>, tx: mpsc::Sender<AgentQuota>) {
        let mut last_stamp: Option<FileStamp> = None;
        let mut tick = tokio::time::interval(self.poll_interval);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            let current = stamp(&self.path);
            if current.is_none() || current == last_stamp {
                continue;
            }
            match read_quota_file(&self.path) {
                Ok(Some(quota)) => {
                    last_stamp = current;
                    if tx.send(quota).await.is_err() {
                        break;
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::debug!(path = %self.path.display(), "ignoring quota file: {e:#}");
                    // Remember the broken stamp so we do not spam logs every tick until it changes.
                    last_stamp = current;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, Utc};
    use koine_protocol::{AgentKind, QuotaWindow};

    use super::*;

    fn ts(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    fn quota(remaining: f64, measured: &str) -> AgentQuota {
        AgentQuota {
            source: AgentKind::Antigravity,
            plan: Some("Google AI Pro".into()),
            measured_at: ts(measured),
            windows: vec![
                QuotaWindow::normalized(
                    "gemini-5h",
                    Some("Gemini 5h"),
                    remaining,
                    Some(ts("2026-12-06T15:00:00Z")),
                    Some(18_000),
                    false,
                )
                .unwrap(),
            ],
            account: None,
        }
    }

    #[test]
    fn writes_atomically_with_private_permissions_and_skips_unchanged() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("quota/antigravity.json");

        let q1 = quota(0.80, "2026-12-06T10:00:00Z");
        assert!(write_quota_if_changed(&path, &q1).unwrap());
        assert_eq!(read_quota_file(&path).unwrap(), Some(q1));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                std::fs::metadata(path.parent().unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }

        // Tiny change within heartbeat skips writing.
        let q2 = quota(0.799, "2026-12-06T10:01:00Z");
        assert!(!write_quota_if_changed(&path, &q2).unwrap());

        // Significant change writes.
        let q3 = quota(0.70, "2026-12-06T10:01:30Z");
        assert!(write_quota_if_changed(&path, &q3).unwrap());
        assert_eq!(read_quota_file(&path).unwrap(), Some(q3));

        // Unchanged after heartbeat interval refreshes measured_at.
        let q4 = quota(0.70, "2026-12-06T10:07:00Z");
        assert!(write_quota_if_changed(&path, &q4).unwrap());
        assert_eq!(read_quota_file(&path).unwrap(), Some(q4));
    }

    #[cfg(unix)]
    #[test]
    fn refuses_world_readable_or_symlink_quota_file() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("quota/antigravity.json");
        write_quota_if_changed(&path, &quota(0.5, "2026-12-06T10:00:00Z")).unwrap();

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_quota_file(&path).is_err());

        let link = tmp.path().join("quota/link.json");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(read_quota_file(&link).is_err());
    }

    #[tokio::test]
    async fn provider_emits_initial_and_updated_snapshots() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("quota/antigravity.json");
        write_quota_if_changed(&path, &quota(0.90, "2026-12-06T10:00:00Z")).unwrap();

        let provider = Box::new(FileQuotaProvider::new(
            path.clone(),
            Duration::from_millis(25),
        ));
        let (tx, mut rx) = mpsc::channel(8);
        let task = tokio::spawn(provider.run(tx));

        let first = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first.windows[0].remaining, 0.90);

        // Sleep briefly so filesystem mtime advances on filesystems with coarse granularity,
        // then write a new snapshot (length also changes because measured_at/remaining differ).
        tokio::time::sleep(Duration::from_millis(20)).await;
        write_quota_if_changed(&path, &quota(0.6525, "2026-12-06T10:02:00Z")).unwrap();

        let second = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(second.windows[0].remaining, 0.6525);

        task.abort();
    }
}
