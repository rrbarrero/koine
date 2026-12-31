//! Deletes what the E2E suites leave in the development stack: the
//! namespaces they create (`e2e-`, `wiz-` or `machine-` and eight hex
//! digits), with their machines and agents. `make test-e2e` runs it after
//! the suites, whatever their result; the data volume stays.
//!
//! On a stack that is thrown away afterwards (CI, koine-check), with
//! `KOINE_E2E_CLEANUP=one`, it deletes one of them the same way, one with a
//! machine if there is one, so that deleting stays tested, and leaves the
//! rest to `make dev-down`.
//!
//! ```sh
//! make test-e2e
//! ```

// Only the admin session is used here.
#[allow(dead_code)]
mod common;

use std::path::Path;
use std::time::Duration;

use koine::adapters::tls::{client_config, http_client, install_crypto_provider};
use serde_json::Value;

// API, from where the stack is (build.rs).
include!(concat!(env!("OUT_DIR"), "/stack.rs"));

/// Whether `name` is a namespace an E2E suite created.
fn created_by_a_suite(name: &str) -> bool {
    ["e2e-", "wiz-", "machine-"].iter().any(|prefix| {
        name.strip_prefix(prefix).is_some_and(|rest| {
            rest.len() == 8 && rest.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
    })
}

#[test]
fn only_the_suites_namespaces_are_deleted() {
    for name in ["e2e-0a1b2c3d", "wiz-ffffffff", "machine-01234567"] {
        assert!(created_by_a_suite(name), "{name}");
    }
    for name in [
        "default",
        "e2e",
        "e2e-0a1b2c3",
        "e2e-0a1b2c3d4",
        "e2e-0A1B2C3D",
        "team-0a1b2c3d",
        "xe2e-0a1b2c3d",
    ] {
        assert!(!created_by_a_suite(name), "{name}");
    }
}

struct Admin {
    http: reqwest::Client,
    cookie: String,
    csrf: String,
}

impl Admin {
    async fn get(&self, path: &str) -> Vec<Value> {
        let r = self
            .http
            .get(format!("{API}{path}"))
            .header("cookie", &self.cookie)
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "{path}: {}", r.status());
        r.json().await.unwrap()
    }

    async fn send(&self, method: reqwest::Method, path: &str) {
        let r = self.request(method, path, None).await;
        assert!(r.status().is_success(), "{path}: {}", r.status());
    }

    async fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> reqwest::Response {
        let mut r = self
            .http
            .request(method, format!("{API}{path}"))
            .header("cookie", &self.cookie)
            .header("x-koine-csrf", &self.csrf);
        if let Some(body) = body {
            r = r.json(body);
        }
        r.send().await.unwrap()
    }

    /// Disables a machine, cutting the agents of it still connected: the
    /// bus names them on the first attempt.
    async fn disable_machine(&self, id: &str) {
        let path = format!("/api/v1/admin/machines/{id}/disable");
        let first = self.request(reqwest::Method::POST, &path, None).await;
        if first.status() != reqwest::StatusCode::CONFLICT {
            assert!(first.status().is_success(), "{path}: {}", first.status());
            return;
        }
        let refused: Value = first.json().await.unwrap();
        let online: Vec<&Value> = refused["online"]
            .as_array()
            .unwrap_or_else(|| panic!("{path}: {refused}"))
            .iter()
            .map(|a| &a["id"])
            .collect();
        let again = self
            .request(
                reqwest::Method::POST,
                &path,
                Some(&serde_json::json!({ "disconnect": online })),
            )
            .await;
        assert!(again.status().is_success(), "{path}: {}", again.status());
    }

    /// The enabled entries of `list` in one of `namespaces`, by `id`.
    async fn enabled_in(&self, list: &str, namespaces: &[String]) -> Vec<String> {
        self.get(list)
            .await
            .into_iter()
            .filter(|e| {
                e["enabled"] == true
                    && e["namespace"]
                        .as_str()
                        .is_some_and(|n| namespaces.iter().any(|ns| ns == n))
            })
            .map(|e| e["id"].as_str().unwrap().to_owned())
            .collect()
    }
}

#[tokio::test]
#[ignore = "needs the docker compose dev stack (make test-e2e)"]
async fn delete_what_the_suites_created() {
    install_crypto_provider();
    let ca = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/.dev-certs/ca.pem");
    let http = http_client(&client_config(Some(&ca)).unwrap(), Duration::from_secs(30)).unwrap();
    let (cookie, csrf) = common::admin_session(&http, API).await;
    let admin = Admin { http, cookie, csrf };

    let all: Vec<String> = admin
        .get("/api/v1/admin/namespaces")
        .await
        .into_iter()
        .filter_map(|n| n["name"].as_str().map(str::to_owned))
        .filter(|n| created_by_a_suite(n))
        .collect();
    let namespaces = if std::env::var("KOINE_E2E_CLEANUP").as_deref() == Ok("one") {
        let machines = admin.get("/api/v1/admin/machines").await;
        let with_machine = all.iter().find(|ns| {
            machines
                .iter()
                .any(|m| m["enabled"] == true && m["namespace"] == ns.as_str())
        });
        with_machine.or(all.first()).cloned().into_iter().collect()
    } else {
        all.clone()
    };

    // A namespace is deleted once nothing in it is enabled; disabling a
    // machine disables its agents.
    for id in admin
        .enabled_in("/api/v1/admin/machines", &namespaces)
        .await
    {
        admin.disable_machine(&id).await;
    }
    for id in admin.enabled_in("/api/v1/admin/agents", &namespaces).await {
        admin
            .send(
                reqwest::Method::POST,
                &format!("/api/v1/admin/agents/{id}/disable"),
            )
            .await;
    }
    for ns in &namespaces {
        admin
            .send(
                reqwest::Method::DELETE,
                &format!("/api/v1/admin/namespaces/{ns}"),
            )
            .await;
    }
    let left: Vec<String> = admin
        .get("/api/v1/admin/namespaces")
        .await
        .into_iter()
        .filter_map(|n| n["name"].as_str().map(str::to_owned))
        .collect();
    for ns in &namespaces {
        assert!(!left.contains(ns), "{ns} is still there");
    }
    println!(
        "deleted {} of the suites' {} namespaces",
        namespaces.len(),
        all.len()
    );
}
