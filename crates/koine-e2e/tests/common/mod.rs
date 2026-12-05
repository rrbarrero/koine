//! Signing in to the panel of the development stack, shared by the E2E
//! test binaries.

use std::time::Duration;

use koined::domain::totp::{self, TotpSecret};
use serde_json::{Value, json};
use tokio::sync::Mutex;

/// The CLI built by `make test-e2e`.
pub fn koine_bin() -> std::path::PathBuf {
    std::env::var_os("KOINE_BIN")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/koine")
        })
}

/// The development administrator (see `deploy/docker-compose.dev.yml`).
const USERNAME: &str = "admin";
const PASSWORD: &str = "dev-admin-password";
const TOTP_SECRET: &str = "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP";

/// `(cookie, csrf)` of this test binary's session. Each code works only
/// once, so the tests share one session instead of signing in each time.
static SESSION: Mutex<Option<(String, String)>> = Mutex::const_new(None);

/// The shared admin session, signing in (password, then code) when there
/// is none or it ended (koined restarted).
pub async fn admin_session(http: &reqwest::Client, api: &str) -> (String, String) {
    let mut session = SESSION.lock().await;
    if let Some((cookie, csrf)) = session.as_ref() {
        let r = http
            .get(format!("{api}/api/v1/auth/session"))
            .header("cookie", cookie)
            .send()
            .await
            .expect("koined is up (make dev-up)");
        if r.status().is_success() {
            return (cookie.clone(), csrf.clone());
        }
    }
    let fresh = sign_in(http, api).await;
    *session = Some(fresh.clone());
    fresh
}

async fn sign_in(http: &reqwest::Client, api: &str) -> (String, String) {
    let secret = TotpSecret::parse_base32(TOTP_SECRET).unwrap();
    for _ in 0..3 {
        let r = http
            .post(format!("{api}/api/v1/auth/login"))
            .json(&json!({"username": USERNAME, "password": PASSWORD}))
            .send()
            .await
            .expect("koined is up (make dev-up)");
        assert!(r.status().is_success(), "login: {}", r.status());
        let body: Value = r.json().await.unwrap();
        assert_eq!(body["step"], "code", "{body}");
        let ticket = body["ticket"].as_str().unwrap();
        // The current step's code, or the next one's if another binary
        // just used it.
        let now = totp::step(chrono::Utc::now());
        for step in [now, now + 1] {
            let r = http
                .post(format!("{api}/api/v1/auth/totp"))
                .json(&json!({"ticket": ticket, "code": secret.code(step)}))
                .send()
                .await
                .unwrap();
            if r.status().is_success() {
                let cookie = r.headers()["set-cookie"].to_str().unwrap();
                let cookie = cookie.split(';').next().unwrap().to_owned();
                let body: Value = r.json().await.unwrap();
                return (cookie, body["csrf"].as_str().unwrap().to_owned());
            }
        }
        tokio::time::sleep(Duration::from_secs(totp::STEP_SECS.unsigned_abs())).await;
    }
    panic!("could not sign in with the development second factor");
}
