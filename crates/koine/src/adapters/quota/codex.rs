//! Read ChatGPT quota from the Codex app-server's local control socket.

use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use koine_protocol::{AgentKind, AgentQuota, QuotaWindow};
use reqwest::Url;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::adapters::targets::codex::Rpc;
use crate::ports::QuotaProvider;

const POLL_INTERVAL: Duration = Duration::from_secs(60);
const READ_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_BACKOFF: Duration = Duration::from_secs(300);

pub(super) struct CodexQuotaProvider {
    home: PathBuf,
    cwd: String,
}

impl CodexQuotaProvider {
    pub(super) fn new(home: PathBuf, cwd: String) -> Self {
        Self { home, cwd }
    }

    async fn read(&self) -> anyhow::Result<Option<AgentQuota>> {
        let mut rpc = Rpc::connect(&self.home).await?;

        // The account RPC may ignore project and thread provider settings.
        // Confirm that both the app-server and this project's loaded threads
        // use the first-party provider before attributing the account quota.
        let global = rpc.call("config/read", json!({})).await?;
        let project = rpc.call("config/read", json!({"cwd": self.cwd})).await?;
        if !is_openai_config(&global["config"]) || !is_openai_config(&project["config"]) {
            return Ok(None);
        }
        let mut project_threads = rpc
            .loaded_threads()
            .await?
            .into_iter()
            .filter(|(_, thread)| thread["cwd"] == self.cwd)
            .peekable();
        if project_threads.peek().is_none()
            || !project_threads.all(|(_, thread)| thread["modelProvider"] == "openai")
        {
            return Ok(None);
        }

        let reply = rpc
            .call(
                "account/rateLimits/read",
                json!({"excludeResetCreditDetails": true}),
            )
            .await?;
        // Which account the quota is of, to group agents that share it. A
        // client without the method still reports its quota.
        let account = rpc
            .call("account/read", json!({}))
            .await
            .ok()
            .and_then(|reply| account(&reply));
        Ok(snapshot(&reply, Utc::now()).map(|quota| AgentQuota { account, ..quota }))
    }
}

#[async_trait]
impl QuotaProvider for CodexQuotaProvider {
    async fn run(self: Box<Self>, tx: mpsc::Sender<AgentQuota>) {
        let mut delay = Duration::ZERO;
        let mut backoff = POLL_INTERVAL;
        loop {
            tokio::select! {
                () = tx.closed() => break,
                () = tokio::time::sleep(delay) => {}
            }
            let interval = if let Ok(Ok(Some(quota))) =
                tokio::time::timeout(READ_TIMEOUT, self.read()).await
            {
                if tx.send(quota).await.is_err() {
                    break;
                }
                backoff = POLL_INTERVAL;
                POLL_INTERVAL
            } else {
                // Missing/unsupported sockets, other providers and API-key
                // authentication are normal. Never log the raw RPC response.
                let retry = backoff;
                backoff = (backoff * 2).min(MAX_BACKOFF);
                retry
            };
            let jitter = Duration::from_millis(u64::from(getrandom::u32().unwrap_or(0) % 5000));
            delay = (interval + jitter).min(MAX_BACKOFF);
        }
    }
}

fn is_openai_config(config: &Value) -> bool {
    config.is_object()
        && (config["model_provider"].is_null() || config["model_provider"] == "openai")
        && config["model_providers"]["openai"].is_null()
        && is_first_party_url(&config["openai_base_url"], &["api.openai.com"])
        && is_first_party_url(
            &config["chatgpt_base_url"],
            &["chatgpt.com", "chat.openai.com"],
        )
}

fn is_first_party_url(value: &Value, hosts: &[&str]) -> bool {
    value.is_null()
        || value
            .as_str()
            .and_then(|value| Url::parse(value).ok())
            .is_some_and(|url| {
                url.scheme() == "https"
                    && url.port_or_known_default() == Some(443)
                    && url.host_str().is_some_and(|host| hosts.contains(&host))
            })
}

/// The key of the ChatGPT account in an `account/read` reply: its user id
/// (else its email) and workspace, hashed. Never the values themselves.
fn account(reply: &Value) -> Option<String> {
    let account = &reply["account"];
    if account["type"] != "chatgpt" {
        return None;
    }
    let who = reply["userId"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .or_else(|| account["email"].as_str())?;
    let workspace = account["workspaceName"].as_str().unwrap_or_default();
    super::account_key("codex", &[who, workspace])
}

fn snapshot(reply: &Value, measured_at: DateTime<Utc>) -> Option<AgentQuota> {
    let quota = reply["rateLimitsByLimitId"]
        .get("codex")
        .filter(|value| !value.is_null())
        .unwrap_or(&reply["rateLimits"]);
    let mut windows: Vec<_> = [
        ("primary", "Primary", &quota["primary"]),
        ("secondary", "Secondary", &quota["secondary"]),
    ]
    .into_iter()
    .filter_map(|(role, label, value)| window(role, label, value))
    .collect();
    windows.sort_by_key(|window| window.window_secs.unwrap_or(u64::MAX));
    AgentQuota {
        source: AgentKind::Codex,
        plan: quota["planType"].as_str().map(str::to_owned),
        measured_at,
        windows,
        account: None,
    }
    .normalized()
}

fn window(role: &str, fallback_label: &str, value: &Value) -> Option<QuotaWindow> {
    let remaining = 1.0 - value["usedPercent"].as_f64()? / 100.0;
    let resets_at = value["resetsAt"]
        .as_i64()
        .and_then(|ts| DateTime::from_timestamp(ts, 0));
    let duration = value["windowDurationMins"]
        .as_u64()
        .and_then(|minutes| minutes.checked_mul(60))
        .filter(|seconds| *seconds > 0);
    let (id, label) = match duration.map(|seconds| seconds / 60) {
        Some(300) => ("5h".into(), "5h".into()),
        Some(10080) => ("7d".into(), "7d".into()),
        Some(minutes) => (format!("codex-{minutes}m"), format!("{minutes}m")),
        None => (format!("codex-{role}"), fallback_label.into()),
    };
    QuotaWindow::normalized(&id, Some(&label), remaining, resets_at, duration, false)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use futures_util::{SinkExt, StreamExt};
    use tokio::net::UnixListener;
    use tokio_tungstenite::tungstenite::Message;

    use super::*;

    const PROJECT: &str = "/project";

    fn rpc_fixture() -> Value {
        serde_json::from_str(include_str!("fixtures/codex-rate-limits.json")).unwrap()
    }

    #[test]
    fn the_account_is_a_hash_of_the_user_and_workspace_never_the_values() {
        let reply = json!({
            "account": {"type": "chatgpt", "email": "dev@example.com", "planType": "pro",
                        "workspaceName": "Team"},
            "userId": "user-123",
            "requiresOpenaiAuth": true,
        });
        let key = account(&reply).unwrap();
        assert_eq!(
            Some(key.clone()),
            super::super::account_key("codex", &["user-123", "Team"])
        );
        assert!(!key.contains("user-123") && !key.contains("dev@example.com"));
        let no_id = json!({"account": {"type": "chatgpt", "email": "dev@example.com",
                                        "planType": "pro"}, "requiresOpenaiAuth": true});
        assert_eq!(
            account(&no_id),
            super::super::account_key("codex", &["dev@example.com"])
        );
        for other in [
            json!({"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}),
            json!({"account": null, "requiresOpenaiAuth": true}),
            json!({"account": {"type": "chatgpt", "email": null, "planType": "pro"},
                   "requiresOpenaiAuth": true}),
        ] {
            assert_eq!(account(&other), None, "{other}");
        }
    }

    #[test]
    fn maps_the_captured_rpc_response() {
        // The second capture provides an independent reference for window
        // units and values. The rollout format is used only in this test.
        let captured_event: Value =
            serde_json::from_str(include_str!("fixtures/codex-token-count.json")).unwrap();
        let expected = &captured_event["payload"]["rate_limits"];
        let measured_at = captured_event["timestamp"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        let quota = snapshot(&rpc_fixture()["result"], measured_at).unwrap();
        assert_eq!(quota.source, AgentKind::Codex);
        assert_eq!(quota.measured_at, measured_at);
        assert_eq!(quota.plan.as_deref(), expected["plan_type"].as_str());
        assert_eq!(quota.windows.len(), 2);
        for (window, (role, id)) in quota
            .windows
            .iter()
            .zip([("primary", "5h"), ("secondary", "7d")])
        {
            assert_eq!(window.id, id);
            assert_eq!(window.label.as_deref(), Some(id));
            let captured = &expected[role];
            let remaining = 1.0 - captured["used_percent"].as_f64().unwrap() / 100.0;
            assert!((window.remaining - remaining).abs() < 1e-12);
            assert_eq!(
                window.window_secs,
                captured["window_minutes"]
                    .as_u64()
                    .map(|minutes| minutes * 60)
            );
            assert_eq!(
                window.resets_at.map(|ts| ts.timestamp()),
                captured["resets_at"].as_i64()
            );
        }
    }

    #[test]
    fn prefers_codex_bucket_and_handles_optional_and_fractional_values() {
        let now = Utc::now();
        let mut reply = rpc_fixture()["result"].clone();
        reply["rateLimitsByLimitId"] = json!({
            "codex": {
                "primary": {"usedPercent": 12.5, "windowDurationMins": 45},
                "secondary": {"usedPercent": 100.25}
            },
            "other": {"primary": {"usedPercent": 42, "windowDurationMins": 60}}
        });
        let quota = snapshot(&reply, now).unwrap();
        assert_eq!(quota.plan, None);
        assert_eq!(quota.windows[0].id, "codex-45m");
        assert_eq!(quota.windows[0].label.as_deref(), Some("45m"));
        assert_eq!(quota.windows[0].remaining, 0.875);
        assert_eq!(quota.windows[0].window_secs, Some(2700));
        assert_eq!(quota.windows[0].resets_at, None);
        assert_eq!(quota.windows[1].id, "codex-secondary");
        assert_eq!(quota.windows[1].remaining, 0.0);
        assert_eq!(quota.windows[1].window_secs, None);
        assert_eq!(quota.windows[1].resets_at, None);

        reply["rateLimitsByLimitId"]["codex"] = json!({"primary": {"usedPercent": null}});
        assert!(snapshot(&reply, now).is_none());
        reply["rateLimitsByLimitId"]["codex"] = Value::Null;
        assert_eq!(snapshot(&reply, now).unwrap().windows[0].id, "5h");
    }

    #[test]
    fn rejects_custom_configuration_for_the_account_read() {
        assert!(is_openai_config(&json!({"model_provider": "openai",
            "chatgpt_base_url": "https://chatgpt.com/backend-api/"
        })));
        for config in [
            json!(null),
            json!({"model_provider": "proxy"}),
            json!({"model_providers": {"openai": {"base_url": "https://example.test/"}}}),
            json!({"chatgpt_base_url": "https://chatgpt.com.example.test/"}),
            json!({"openai_base_url": "http://api.openai.com/v1"}),
        ] {
            assert!(!is_openai_config(&config));
        }
    }

    fn serve(
        home: &Path,
        thread_provider: &str,
        quota_response: Option<Value>,
    ) -> tokio::task::JoinHandle<()> {
        let dir = home.join("app-server-control");
        std::fs::create_dir(&dir).unwrap();
        let listener = UnixListener::bind(dir.join("app-server-control.sock")).unwrap();
        let mut exchange = vec![
            ("initialize", None, Some(json!({"result": {}}))),
            ("initialized", None, None),
            (
                "config/read",
                Some(json!({})),
                Some(json!({"result": {"config": {}}})),
            ),
            (
                "config/read",
                Some(json!({"cwd": PROJECT})),
                Some(json!({"result": {"config": {"model_provider": "openai"}}})),
            ),
            (
                "thread/loaded/list",
                Some(json!({})),
                Some(json!({"result": {"data": ["test-thread"], "nextCursor": null}})),
            ),
            (
                "thread/read",
                Some(json!({"threadId": "test-thread"})),
                Some(
                    json!({"result": {"thread": {"cwd": PROJECT, "modelProvider": thread_provider}}}),
                ),
            ),
        ];
        if let Some(response) = quota_response {
            exchange.push((
                "account/rateLimits/read",
                Some(json!({"excludeResetCreditDetails": true})),
                Some(response),
            ));
        }
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            for (method, params, response) in exchange {
                let request = socket.next().await.unwrap().unwrap().into_text().unwrap();
                let request: Value = serde_json::from_str(&request).unwrap();
                assert_eq!(request["method"], method);
                if let Some(expected) = params {
                    assert_eq!(request["params"], expected);
                }
                if let Some(mut response) = response {
                    response["id"] = request["id"].clone();
                    socket
                        .send(Message::Text(response.to_string().into()))
                        .await
                        .unwrap();
                }
            }
        })
    }

    #[tokio::test]
    async fn provider_reads_the_control_socket_and_emits_quota() {
        let home = tempfile::tempdir().unwrap();
        let server = serve(home.path(), "openai", Some(rpc_fixture()));
        let provider = Box::new(CodexQuotaProvider::new(
            home.path().to_owned(),
            PROJECT.into(),
        ));
        let (tx, mut rx) = mpsc::channel(1);
        let task = tokio::spawn(provider.run(tx));
        let quota = tokio::time::timeout(READ_TIMEOUT, rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(quota.windows[0].id, "5h");
        assert_eq!(quota.windows[1].id, "7d");
        drop(rx);
        task.await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn provider_leaves_quota_absent_for_api_keys_and_ambiguous_providers() {
        for (provider_name, response) in [
            (
                "openai",
                Some(json!({"error": {
                    "code": -32600,
                    "message": "chatgpt authentication required to read rate limits"
                }})),
            ),
            ("custom", None),
        ] {
            let home = tempfile::tempdir().unwrap();
            let server = serve(home.path(), provider_name, response);
            let provider = Box::new(CodexQuotaProvider::new(
                home.path().to_owned(),
                PROJECT.into(),
            ));
            let (tx, mut rx) = mpsc::channel(1);
            let task = tokio::spawn(provider.run(tx));
            tokio::time::timeout(READ_TIMEOUT, server)
                .await
                .unwrap()
                .unwrap();
            assert!(
                tokio::time::timeout(Duration::from_millis(50), rx.recv())
                    .await
                    .is_err()
            );
            drop(rx);
            task.await.unwrap();
        }
    }
}
