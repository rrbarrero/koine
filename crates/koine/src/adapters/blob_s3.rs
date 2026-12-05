//! Attachments straight to an S3 bucket (RustFS, MinIO, AWS) for buses
//! without `koined`. Same streaming and SHA-256 rules as
//! [`super::blob_http`], but no per-recipient access control: anyone with
//! the bucket keys can read every object. Use it only on a trusted bus.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use async_trait::async_trait;
use koine_protocol::{
    AgentId, AgentIdentity, Attachment, AttachmentKey, FileName, MessageId, Sha256,
};
use rusty_s3::{Bucket, Credentials, S3Action, UrlStyle};

use super::blob_http::{CHUNK, hash_file, save_verified, unique_names};
use super::mqtt::is_loopback;
use super::secrets::Secret;
use crate::ports::BlobStore;

/// Signed URLs only need to outlive one request.
const PRESIGN: Duration = Duration::from_secs(600);

/// Where the bucket is and how to sign for it.
#[derive(Debug, Clone)]
pub struct S3Location {
    /// Endpoint URL, e.g. `https://s3.example.com`.
    pub endpoint: String,
    /// Bucket name.
    pub bucket: String,
    /// SigV4 region (RustFS and MinIO ignore it).
    pub region: String,
}

/// Blob store on a bucket shared by every agent of the bus.
pub struct S3BlobStore {
    http: reqwest::Client,
    bucket: Bucket,
    credentials: Credentials,
    owner: AgentIdentity,
    cache_dir: PathBuf,
}

impl S3BlobStore {
    /// Store uploading as `owner`. Only `https` endpoints are accepted,
    /// except on loopback.
    pub fn new(
        http: reqwest::Client,
        at: &S3Location,
        access_key: &Secret,
        secret_key: &Secret,
        owner: AgentIdentity,
        cache_dir: PathBuf,
    ) -> anyhow::Result<Self> {
        let url = reqwest::Url::parse(&at.endpoint)
            .with_context(|| format!("invalid S3 endpoint {}", at.endpoint))?;
        let loopback = url.host_str().is_some_and(is_loopback);
        if url.scheme() != "https" && !(url.scheme() == "http" && loopback) {
            bail!("the S3 endpoint must use https (plain http only on loopback)");
        }
        Ok(Self {
            http,
            bucket: Bucket::new(url, UrlStyle::Path, at.bucket.clone(), at.region.clone())
                .context("invalid S3 bucket")?,
            credentials: Credentials::new(access_key.expose(), secret_key.expose()),
            owner,
            cache_dir,
        })
    }

    async fn upload_one(
        &self,
        message_id: &MessageId,
        path: &Path,
        name: &FileName,
    ) -> anyhow::Result<Attachment> {
        let (size, sha256) = hash_file(path).await?;
        let key = AttachmentKey::new(
            self.owner.namespace().clone(),
            self.owner.agent_id().clone(),
            message_id.clone(),
            name.clone(),
        );
        let url = self
            .bucket
            .put_object(Some(&self.credentials), &key.to_string())
            .sign(PRESIGN);
        let file = tokio::fs::File::open(path)
            .await
            .with_context(|| format!("reading {}", path.display()))?;
        let resp = self
            .http
            .put(url)
            // S3 rejects chunked bodies on presigned PUTs.
            .header(reqwest::header::CONTENT_LENGTH, size)
            .body(reqwest::Body::wrap_stream(
                tokio_util::io::ReaderStream::with_capacity(file, CHUNK),
            ))
            .send()
            .await
            .context("object store unreachable")?;
        if !resp.status().is_success() {
            bail!("upload rejected: HTTP {}", resp.status().as_u16());
        }
        Ok(Attachment {
            key,
            name: name.clone(),
            size,
            sha256: Sha256::parse(sha256)?,
        })
    }
}

#[async_trait]
impl BlobStore for S3BlobStore {
    async fn upload(
        &self,
        message_id: &MessageId,
        _recipient: Option<&AgentId>,
        _group: Option<&koine_protocol::GroupName>,
        files: &[PathBuf],
    ) -> anyhow::Result<Vec<Attachment>> {
        let mut out = Vec::with_capacity(files.len());
        for (path, name) in unique_names(files)? {
            out.push(
                self.upload_one(message_id, path, &name)
                    .await
                    .with_context(|| format!("uploading {}", path.display()))?,
            );
        }
        Ok(out)
    }

    async fn fetch(&self, att: &Attachment, dest: Option<&Path>) -> anyhow::Result<(PathBuf, u64)> {
        let url = self
            .bucket
            .get_object(Some(&self.credentials), &att.key.to_string())
            .sign(PRESIGN);
        let resp = self
            .http
            .get(url)
            .send()
            .await
            .context("object store unreachable")?;
        if !resp.status().is_success() {
            bail!("download failed: HTTP {}", resp.status().as_u16());
        }
        save_verified(resp, att, dest, &self.cache_dir).await
    }
}

#[cfg(test)]
mod tests;
