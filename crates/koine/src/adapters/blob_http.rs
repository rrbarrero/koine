//! Attachments through `koined`'s authenticated streaming API
//! (`PUT /api/v1/attachments`, `GET /api/v1/attachments/{key}`). Files are
//! streamed in 64 KiB chunks (constant memory); downloads go to a `.part`
//! file that is renamed into place only when its SHA-256 matches.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use async_trait::async_trait;
use futures_util::StreamExt;
use koine_protocol::{AgentId, Attachment, FileName, MessageId};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::secrets::Secret;
use crate::ports::BlobStore;

/// Read size while hashing and streaming.
pub const CHUNK: usize = 64 * 1024;

/// Blob store backed by `koined`.
#[derive(Clone)]
pub struct HttpBlobStore {
    http: reqwest::Client,
    api: reqwest::Url,
    token: Secret,
    cache_dir: PathBuf,
}

impl HttpBlobStore {
    /// Store talking to `api_url` with the agent's bearer `token`; downloads
    /// without a destination go under `cache_dir`.
    pub fn new(
        http: reqwest::Client,
        api_url: &str,
        token: Secret,
        cache_dir: PathBuf,
    ) -> anyhow::Result<Self> {
        let api =
            reqwest::Url::parse(api_url).with_context(|| format!("invalid API URL {api_url}"))?;
        if api.cannot_be_a_base() {
            bail!("invalid API URL {api_url}");
        }
        Ok(Self {
            http,
            api,
            token,
            cache_dir,
        })
    }

    fn url(&self, segments: &[&str]) -> reqwest::Url {
        let mut url = self.api.clone();
        url.path_segments_mut()
            .expect("checked in new")
            .pop_if_empty()
            .extend(["api", "v1", "attachments"])
            .extend(segments);
        url
    }

    async fn upload_one(
        &self,
        message_id: &MessageId,
        recipient: Option<&AgentId>,
        group: Option<&koine_protocol::GroupName>,
        path: &Path,
        name: &FileName,
    ) -> anyhow::Result<Attachment> {
        // Hash first: the digest goes in the request headers.
        let (size, sha256) = hash_file(path).await?;
        let file = tokio::fs::File::open(path)
            .await
            .with_context(|| format!("reading {}", path.display()))?;
        let body =
            reqwest::Body::wrap_stream(tokio_util::io::ReaderStream::with_capacity(file, CHUNK));
        let mut req = self
            .http
            .put(self.url(&[]))
            .bearer_auth(self.token.expose())
            .header("X-Koine-Message-Id", message_id.as_str())
            .header("X-Koine-Filename", name.to_header_value())
            .header("X-Koine-Sha256", &sha256)
            .header("X-Koine-Declared-Size", size.to_string())
            .header(reqwest::header::CONTENT_LENGTH, size)
            .body(body);
        if let Some(to) = recipient {
            req = req.header("X-Koine-Recipient", to.as_str());
        } else if let Some(group) = group {
            req = req.header("X-Koine-Group", group.as_str());
        }
        let resp = req.send().await.context("attachment API unreachable")?;
        let status = resp.status();
        if status != reqwest::StatusCode::CREATED {
            let detail = resp.text().await.unwrap_or_default();
            bail!(
                "upload rejected: HTTP {} {}",
                status.as_u16(),
                detail.trim()
            );
        }
        let att: Attachment = resp.json().await.context("invalid upload response")?;
        if att.size != size || att.sha256.as_str() != sha256 || &att.name != name {
            bail!("the server stored a different file than the one sent");
        }
        Ok(att)
    }
}

/// Streams `path` through SHA-256. Returns its size and hex digest.
pub async fn hash_file(path: &Path) -> anyhow::Result<(u64, String)> {
    let mut file = tokio::fs::File::open(path)
        .await
        .with_context(|| format!("reading {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut size = 0u64;
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        size += n as u64;
    }
    Ok((size, hex::encode(hasher.finalize())))
}

fn file_name(path: &Path) -> anyhow::Result<FileName> {
    let raw = path
        .file_name()
        .with_context(|| format!("{} has no file name", path.display()))?
        .to_string_lossy()
        .into_owned();
    FileName::parse(raw).map_err(Into::into)
}

/// `<cache>/<key with / replaced by _>/<name>`: unique per object.
fn cache_path(cache_dir: &Path, att: &Attachment) -> PathBuf {
    cache_dir
        .join(att.key.to_string().replace('/', "_"))
        .join(att.name.as_str())
}

/// Default cache directory: `$XDG_CACHE_HOME/koine/attachments` or
/// `~/.cache/koine/attachments`.
pub fn default_cache_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .map(|base| base.join("koine").join("attachments"))
}

#[async_trait]
impl BlobStore for HttpBlobStore {
    async fn upload(
        &self,
        message_id: &MessageId,
        recipient: Option<&AgentId>,
        group: Option<&koine_protocol::GroupName>,
        files: &[PathBuf],
    ) -> anyhow::Result<Vec<Attachment>> {
        let named = unique_names(files)?;
        let mut out = Vec::with_capacity(named.len());
        for (path, name) in named {
            out.push(
                self.upload_one(message_id, recipient, group, path, &name)
                    .await
                    .with_context(|| format!("uploading {}", path.display()))?,
            );
        }
        Ok(out)
    }

    async fn fetch(&self, att: &Attachment, dest: Option<&Path>) -> anyhow::Result<(PathBuf, u64)> {
        let key = att.key.to_string();
        let segments: Vec<&str> = key.split('/').collect();
        let resp = self
            .http
            .get(self.url(&segments))
            .bearer_auth(self.token.expose())
            .send()
            .await
            .context("attachment API unreachable")?;
        if !resp.status().is_success() {
            bail!("download failed: HTTP {}", resp.status().as_u16());
        }
        save_verified(resp, att, dest, &self.cache_dir).await
    }
}

/// Streams a download to `dest` (a file, a directory, or the cache when
/// `None`) through a `.part` file renamed into place only when the size
/// and SHA-256 match `att`.
pub(crate) async fn save_verified(
    resp: reqwest::Response,
    att: &Attachment,
    dest: Option<&Path>,
    cache_dir: &Path,
) -> anyhow::Result<(PathBuf, u64)> {
    let path = match dest {
        Some(d) if d.is_dir() => d.join(att.name.as_str()),
        Some(d) => d.to_path_buf(),
        None => cache_path(cache_dir, att),
    };
    let parent = path.parent().unwrap_or(Path::new("."));
    tokio::fs::create_dir_all(parent)
        .await
        .with_context(|| format!("creating {}", parent.display()))?;
    let tmp = parent.join(format!(".{}.part", uuid::Uuid::new_v4().simple()));
    let result = async {
        let mut file = tokio::fs::File::create(&tmp)
            .await
            .with_context(|| format!("creating {}", tmp.display()))?;
        let mut hasher = Sha256::new();
        let mut size = 0u64;
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.context("reading the download")?;
            hasher.update(&chunk);
            size += chunk.len() as u64;
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        file.sync_all().await?;
        let digest = hex::encode(hasher.finalize());
        if digest != att.sha256.as_str() {
            bail!(
                "sha256 mismatch for {}: expected {}, got {digest}",
                att.name,
                att.sha256
            );
        }
        if att.size != 0 && size != att.size {
            bail!(
                "size mismatch for {}: expected {}, got {size}",
                att.name,
                att.size
            );
        }
        Ok(size)
    }
    .await;
    match result {
        Ok(size) => {
            tokio::fs::rename(&tmp, &path)
                .await
                .with_context(|| format!("renaming into {}", path.display()))?;
            Ok((path, size))
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            Err(e)
        }
    }
}

/// File names of `files`, refusing two files with the same name (they
/// would get the same key).
pub(crate) fn unique_names(files: &[PathBuf]) -> anyhow::Result<Vec<(&PathBuf, FileName)>> {
    let mut names = HashSet::new();
    let mut named = Vec::with_capacity(files.len());
    for path in files {
        let name = file_name(path)?;
        if !names.insert(name.clone()) {
            bail!("duplicate attachment name `{name}`: rename one of the files");
        }
        named.push((path, name));
    }
    Ok(named)
}

#[cfg(test)]
mod tests;
