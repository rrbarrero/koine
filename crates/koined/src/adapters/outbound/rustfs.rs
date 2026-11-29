//! Object store over the S3 API of RustFS (internal network only), with
//! short-lived presigned requests and streaming bodies.

use std::time::Duration;

use anyhow::{Context, bail};
use async_trait::async_trait;
use futures_util::TryStreamExt;
use rusty_s3::{Bucket, Credentials, S3Action, UrlStyle};

use crate::ports::{ByteStream, ObjectStore};

/// Signed URLs only need to outlive the request.
const PRESIGN: Duration = Duration::from_secs(600);
/// SigV4 needs a region; RustFS ignores it.
const REGION: &str = "us-east-1";

/// RustFS-backed [`ObjectStore`].
pub struct RustFs {
    http: reqwest::Client,
    bucket: Bucket,
    credentials: Credentials,
}

impl RustFs {
    /// Store in `bucket` at `endpoint` with the given keys.
    pub fn new(
        endpoint: &str,
        bucket: &str,
        access_key: String,
        secret_key: String,
    ) -> anyhow::Result<Self> {
        let url = reqwest::Url::parse(endpoint)
            .with_context(|| format!("invalid S3 endpoint {endpoint}"))?;
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(900))
                .build()?,
            bucket: Bucket::new(url, UrlStyle::Path, bucket.to_owned(), REGION)
                .context("invalid S3 bucket")?,
            credentials: Credentials::new(access_key, secret_key),
        })
    }
}

#[async_trait]
impl ObjectStore for RustFs {
    async fn put(&self, key: &str, size: u64, body: ByteStream) -> anyhow::Result<()> {
        let url = self
            .bucket
            .put_object(Some(&self.credentials), key)
            .sign(PRESIGN);
        let resp = self
            .http
            .put(url)
            // A known length gives a fixed-size body; S3 rejects chunked PUTs
            // on presigned URLs.
            .header(reqwest::header::CONTENT_LENGTH, size)
            .body(reqwest::Body::wrap_stream(body))
            .send()
            .await
            .context("object store unreachable")?;
        if !resp.status().is_success() {
            bail!(
                "object store refused the upload: HTTP {}",
                resp.status().as_u16()
            );
        }
        Ok(())
    }

    async fn get(&self, key: &str) -> anyhow::Result<ByteStream> {
        let url = self
            .bucket
            .get_object(Some(&self.credentials), key)
            .sign(PRESIGN);
        let resp = self
            .http
            .get(url)
            .send()
            .await
            .context("object store unreachable")?;
        if !resp.status().is_success() {
            bail!(
                "object store download failed: HTTP {}",
                resp.status().as_u16()
            );
        }
        Ok(Box::pin(resp.bytes_stream().map_err(std::io::Error::other)))
    }

    async fn delete(&self, key: &str) -> anyhow::Result<()> {
        let url = self
            .bucket
            .delete_object(Some(&self.credentials), key)
            .sign(PRESIGN);
        let resp = self
            .http
            .delete(url)
            .send()
            .await
            .context("object store unreachable")?;
        if !resp.status().is_success() && resp.status() != reqwest::StatusCode::NOT_FOUND {
            bail!(
                "object store delete failed: HTTP {}",
                resp.status().as_u16()
            );
        }
        Ok(())
    }
}
