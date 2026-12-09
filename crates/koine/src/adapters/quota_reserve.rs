//! The quota reserve outside the bridge: koined's reserves over HTTP, with
//! the last ones cached on disk for when koined is down, and the pause mark
//! the client's tool hooks read.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::Context;
use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use koine_protocol::{QuotaPause, QuotaReserves};
use serde::{Deserialize, Serialize};

use super::profiles::write_private;
use super::secrets::Secret;
use crate::ports::{PauseMarker, ReserveSource};

/// `GET <api>/api/v1/quota/reserves` with the agent's token. Each answer
/// is kept in `cache`.
pub struct HttpReserves {
    http: reqwest::Client,
    url: reqwest::Url,
    token: Secret,
    cache: Option<PathBuf>,
}

impl HttpReserves {
    /// Source for koined's API at `api`.
    pub fn new(
        http: reqwest::Client,
        api: &str,
        token: Secret,
        cache: Option<PathBuf>,
    ) -> anyhow::Result<Self> {
        let mut url = reqwest::Url::parse(api)?;
        url.path_segments_mut()
            .map_err(|()| anyhow::anyhow!("invalid API URL"))?
            .pop_if_empty()
            .extend(["api", "v1", "quota", "reserves"]);
        Ok(Self {
            http,
            url,
            token,
            cache,
        })
    }
}

#[async_trait]
impl ReserveSource for HttpReserves {
    async fn fetch(&self) -> anyhow::Result<QuotaReserves> {
        let reserves: QuotaReserves = self
            .http
            .get(self.url.clone())
            .bearer_auth(self.token.expose())
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        if reserves.reserves.values().any(|r| !r.is_valid()) {
            anyhow::bail!("koined sent an invalid quota reserve");
        }
        if let Some(cache) = &self.cache
            && let Err(e) = write_private(cache, &serde_json::to_vec(&reserves)?)
        {
            tracing::debug!("could not cache the quota reserves: {e:#}");
        }
        Ok(reserves)
    }
}

/// Where the last reserves from koined are kept: `<state>/quota/reserves.json`.
pub fn cache_file(state_dir: &Path) -> PathBuf {
    state_dir.join("quota").join("reserves.json")
}

/// The reserves cached by an earlier run, if any.
pub fn cached(path: &Path) -> Option<QuotaReserves> {
    let bytes = std::fs::read(path).ok()?;
    let reserves: QuotaReserves = serde_json::from_slice(&bytes).ok()?;
    reserves
        .reserves
        .values()
        .all(koine_protocol::QuotaReserve::is_valid)
        .then_some(reserves)
}

/// File name of the pause mark, next to the approval socket.
pub const PAUSE_FILE: &str = "quota-pause.json";
/// A mark older than this is from a bridge that is gone: hooks ignore it.
/// The bridge rewrites it every [`PAUSE_REFRESH`].
pub const PAUSE_TTL: Duration = Duration::minutes(3);
/// How often the bridge rewrites the mark while paused.
pub const PAUSE_REFRESH: std::time::Duration = std::time::Duration::from_secs(60);

#[derive(Debug, Serialize, Deserialize)]
struct Mark {
    pause: QuotaPause,
    written_at: DateTime<Utc>,
    /// The group subtask the agent holds, to name it in the refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subtask: Option<String>,
}

/// The pause mark in one client directory (`<dir>/quota-pause.json`).
pub struct PauseFile {
    path: PathBuf,
}

impl PauseFile {
    /// The mark in `dir`.
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join(PAUSE_FILE),
        }
    }
}

impl PauseMarker for PauseFile {
    fn mark(&self, pause: Option<&QuotaPause>, subtask: Option<&str>) -> anyhow::Result<()> {
        match pause {
            Some(pause) => {
                let mark = Mark {
                    pause: pause.clone(),
                    written_at: Utc::now(),
                    subtask: subtask.map(str::to_owned),
                };
                write_private(&self.path, &serde_json::to_vec(&mark)?)
            }
            None => match std::fs::remove_file(&self.path) {
                Err(e) if e.kind() != ErrorKind::NotFound => {
                    Err(e).with_context(|| format!("removing {}", self.path.display()))
                }
                _ => Ok(()),
            },
        }
    }
}

/// The pause marked in `dir`, if a live bridge marked one. Read by the
/// tool hooks on every call: no network.
pub fn active_pause(dir: &Path, now: DateTime<Utc>) -> Option<QuotaPause> {
    active_mark(dir, now).map(|(pause, _)| pause)
}

/// The pause marked in `dir` and the subtask the agent holds, if any.
pub fn active_mark(dir: &Path, now: DateTime<Utc>) -> Option<(QuotaPause, Option<String>)> {
    let path = dir.join(PAUSE_FILE);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 64 * 1024 {
        return None;
    }
    let mark: Mark = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    let age = now - mark.written_at;
    (age <= PAUSE_TTL && age >= -Duration::minutes(1)).then_some((mark.pause, mark.subtask))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pause() -> QuotaPause {
        QuotaPause {
            since: Utc::now(),
            until: None,
            windows: vec!["5h".into()],
        }
    }

    #[test]
    fn hooks_see_a_fresh_mark_and_ignore_a_cleared_or_abandoned_one() {
        let dir = tempfile::tempdir().unwrap();
        let file = PauseFile::new(dir.path());
        assert_eq!(active_pause(dir.path(), Utc::now()), None);
        file.mark(Some(&pause()), Some("tk-0a1b2c3d-2")).unwrap();
        assert_eq!(
            active_mark(dir.path(), Utc::now()).unwrap().1.as_deref(),
            Some("tk-0a1b2c3d-2")
        );
        assert_eq!(
            active_pause(dir.path(), Utc::now()).unwrap().windows,
            ["5h"]
        );
        // A bridge that died without clearing it: the mark expires.
        let later = Utc::now() + PAUSE_TTL + Duration::seconds(1);
        assert_eq!(active_pause(dir.path(), later), None);
        file.mark(None, None).unwrap();
        assert_eq!(active_pause(dir.path(), Utc::now()), None);
        // Clearing twice is fine.
        file.mark(None, None).unwrap();
    }

    #[test]
    fn the_cache_keeps_only_valid_reserves() {
        let dir = tempfile::tempdir().unwrap();
        let path = cache_file(dir.path());
        assert!(cached(&path).is_none());
        write_private(&path, br#"{"reserves":{"codex":{"short":0.2,"long":0.1}}}"#).unwrap();
        assert_eq!(cached(&path).unwrap().get("codex").short, 0.2);
        write_private(&path, br#"{"reserves":{"codex":{"short":2.0,"long":0.1}}}"#).unwrap();
        assert!(cached(&path).is_none());
    }
}
