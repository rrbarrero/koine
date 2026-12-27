//! Notifications over Firebase Cloud Messaging, HTTP v1 API, signed in as
//! a service account (OAuth 2.0 JWT bearer grant).

use std::time::{Duration, Instant};

use anyhow::Context;
use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::StatusCode;
use ring::rand::SystemRandom;
use ring::rsa::KeyPair;
use ring::signature::RSA_PKCS1_SHA256;
use rustls::pki_types::PrivatePkcs8KeyDer;
use rustls::pki_types::pem::PemObject;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use super::install_crypto_provider;
use crate::domain::push::{PushNotice, VERSION};
use crate::ports::{PushError, PushSender};

const SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
/// Where access tokens come from, and the audience of the assertion.
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const FCM_URL: &str = "https://fcm.googleapis.com";
/// Life of an assertion, the longest Google takes.
const ASSERTION_SECS: i64 = 3600;
/// An access token is renewed this long before it expires.
const RENEW_BEFORE: Duration = Duration::from_secs(120);
const TIMEOUT: Duration = Duration::from_secs(10);
/// FCM asks for at least this wait after a `429` with no `Retry-After`.
const QUOTA_WAIT: Duration = Duration::from_secs(60);

/// What koined needs of a service account's JSON key.
#[derive(Deserialize)]
struct ServiceAccount {
    project_id: String,
    client_email: String,
    private_key: String,
}

struct AccessToken {
    value: String,
    renew_at: Instant,
}

/// FCM-backed [`PushSender`].
pub struct Fcm {
    http: reqwest::Client,
    key: KeyPair,
    client_email: String,
    token_url: String,
    send_url: String,
    access: Mutex<Option<AccessToken>>,
}

impl Fcm {
    /// Sender for the project of the service account in `key_json`.
    pub fn new(key_json: &str) -> anyhow::Result<Self> {
        Self::at(key_json, TOKEN_URL, FCM_URL)
    }

    fn at(key_json: &str, token_url: &str, fcm_url: &str) -> anyhow::Result<Self> {
        // Errors never quote the file: it holds a private key.
        let account: ServiceAccount = serde_json::from_str(key_json)
            .map_err(|_| anyhow::anyhow!("not the JSON key of a service account"))?;
        let project = &account.project_id;
        anyhow::ensure!(
            !project.is_empty()
                && project
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-.:".contains(&b)),
            "invalid project_id in the service account key"
        );
        let der = PrivatePkcs8KeyDer::from_pem_slice(account.private_key.as_bytes())
            .map_err(|_| anyhow::anyhow!("private_key is not a PKCS#8 PEM key"))?;
        let key = KeyPair::from_pkcs8(der.secret_pkcs8_der())
            .map_err(|_| anyhow::anyhow!("private_key is not a usable RSA key"))?;
        Ok(Self {
            http: client()?,
            key,
            send_url: format!("{fcm_url}/v1/projects/{project}/messages:send"),
            client_email: account.client_email,
            token_url: token_url.to_owned(),
            access: Mutex::default(),
        })
    }

    /// The signed JWT that is exchanged for an access token.
    fn assertion(&self, now: i64) -> Result<String, PushError> {
        let part = |v: &Value| URL_SAFE_NO_PAD.encode(v.to_string());
        let mut jwt = format!(
            "{}.{}",
            part(&json!({"alg": "RS256", "typ": "JWT"})),
            part(&json!({
                "iss": self.client_email, "scope": SCOPE, "aud": self.token_url,
                "iat": now, "exp": now + ASSERTION_SECS,
            }))
        );
        let mut signature = vec![0; self.key.public().modulus_len()];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                jwt.as_bytes(),
                &mut signature,
            )
            .map_err(|_| PushError::Refused("could not sign the token request".into()))?;
        jwt.push('.');
        jwt.push_str(&URL_SAFE_NO_PAD.encode(signature));
        Ok(jwt)
    }

    /// A valid access token, asking for one when needed.
    async fn access_token(&self) -> Result<String, PushError> {
        #[derive(Deserialize)]
        struct Granted {
            access_token: String,
            expires_in: u64,
        }
        // Held while asking: every device of a notice waits for the same one.
        let mut access = self.access.lock().await;
        if let Some(t) = access.as_ref().filter(|t| t.renew_at > Instant::now()) {
            return Ok(t.value.clone());
        }
        let assertion = self.assertion(chrono::Utc::now().timestamp())?;
        // The assertion is base64url with dots: nothing to escape.
        let body = format!(
            "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion={assertion}"
        );
        let asked = Instant::now();
        let resp = self
            .http
            .post(&self.token_url)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .map_err(|e| unreachable("the token endpoint", e))?;
        let status = resp.status();
        if !status.is_success() {
            let reason = format!("the token endpoint answered {status}");
            return Err(if status.is_server_error() {
                PushError::Retry {
                    reason,
                    after: None,
                }
            } else {
                PushError::Refused(format!("{reason}; check the service account key"))
            });
        }
        let granted: Granted = resp
            .json()
            .await
            .map_err(|e| unreachable("the token endpoint", e))?;
        let life = Duration::from_secs(granted.expires_in).saturating_sub(RENEW_BEFORE);
        *access = Some(AccessToken {
            value: granted.access_token.clone(),
            renew_at: asked + life,
        });
        Ok(granted.access_token)
    }

    /// Drops `used` so the next send asks for another.
    async fn forget_access(&self, used: &str) {
        let mut access = self.access.lock().await;
        if access.as_ref().is_some_and(|t| t.value == used) {
            *access = None;
        }
    }
}

/// HTTPS client trusting the Mozilla roots built in: the image needs no
/// certificate store.
fn client() -> anyhow::Result<reqwest::Client> {
    install_crypto_provider();
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let tls = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    reqwest::Client::builder()
        .use_preconfigured_tls(tls)
        .timeout(TIMEOUT)
        // The bearer token goes to Google and nowhere else.
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("failed to build the HTTP client")
}

fn unreachable(what: &str, e: reqwest::Error) -> PushError {
    PushError::Retry {
        reason: format!("{what} did not answer: {}", e.without_url()),
        after: None,
    }
}

/// The request body. Values are strings: FCM takes no others in `data`.
fn payload(token: &str, notice: &PushNotice, ttl_secs: u64) -> Value {
    json!({"message": {
        "token": token,
        "data": {"v": VERSION, "type": notice.kind.as_str(), "id": notice.id},
        "android": {
            "priority": if notice.kind.urgent() { "HIGH" } else { "NORMAL" },
            "ttl": format!("{ttl_secs}s"),
        },
    }})
}

/// What an FCM error answer means. Its message is left out: it can quote
/// the request.
fn refusal(status: StatusCode, after: Option<Duration>, body: &Value) -> PushError {
    let code = body["error"]["details"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|d| d["errorCode"].as_str())
        .or_else(|| body["error"]["status"].as_str())
        .filter(|c| c.bytes().all(|b| b.is_ascii_uppercase() || b == b'_'))
        .unwrap_or("no error code");
    if code == "UNREGISTERED" {
        return PushError::Unregistered;
    }
    let reason = format!("FCM answered {status} ({code})");
    if status == StatusCode::TOO_MANY_REQUESTS {
        return PushError::Retry {
            reason,
            after: Some(after.unwrap_or(QUOTA_WAIT)),
        };
    }
    if status.is_server_error() || status == StatusCode::UNAUTHORIZED {
        return PushError::Retry { reason, after };
    }
    PushError::Refused(reason)
}

#[async_trait]
impl PushSender for Fcm {
    async fn send(&self, token: &str, notice: &PushNotice, ttl_secs: u64) -> Result<(), PushError> {
        let access = self.access_token().await?;
        let resp = self
            .http
            .post(&self.send_url)
            .bearer_auth(&access)
            .json(&payload(token, notice, ttl_secs))
            .send()
            .await
            .map_err(|e| unreachable("FCM", e))?;
        let status = resp.status();
        if status.is_success() {
            return Ok(());
        }
        if status == StatusCode::UNAUTHORIZED {
            self.forget_access(&access).await;
        }
        let after = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse().ok())
            .map(Duration::from_secs);
        let body = resp.json().await.unwrap_or(Value::Null);
        Err(refusal(status, after, &body))
    }
}

#[cfg(test)]
mod tests;
