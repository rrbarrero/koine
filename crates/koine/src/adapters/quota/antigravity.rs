//! Antigravity `statusLine` JSON parser with a strict allowlist (no PII).

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use koine_protocol::{AgentKind, AgentQuota, QuotaWindow};
use serde::Deserialize;

/// Known Antigravity quota buckets in preferred display order:
/// `(wire_id, short_label, nominal_window_secs)`.
const KNOWN_BUCKETS: [(&str, &str, u64); 4] = [
    ("gemini-5h", "Gemini 5h", 5 * 3600),
    ("gemini-weekly", "Gemini 7d", 7 * 86_400),
    ("3p-5h", "3P 5h", 5 * 3600),
    ("3p-weekly", "3P 7d", 7 * 86_400),
];

/// Allowlisted top-level fields from `agy`'s `statusLine` JSON.
/// Fields like `cwd`, `workspace`, `conversation_id`, `session_id` and
/// `context_window` are intentionally absent and never deserialized.
/// `email` is read only to hash it into the account key, and `model` only
/// to know which buckets it spends: neither is kept.
#[derive(Debug, Deserialize)]
struct AgyStatusline {
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    model: Option<AgyModel>,
    #[serde(default)]
    plan_tier: Option<String>,
    #[serde(default)]
    quota: BTreeMap<String, AgyQuotaBucket>,
}

#[derive(Debug, Deserialize)]
struct AgyModel {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    display_name: Option<String>,
}

/// The bucket family a model spends: `gemini` for Google's models, `3p` for
/// the third-party ones (Claude, GPT). `None` when it cannot be told.
fn model_family(model: &AgyModel) -> Option<&'static str> {
    let name = [model.id.as_deref(), model.display_name.as_deref()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    if name.contains("gemini") {
        Some("gemini")
    } else if ["claude", "sonnet", "opus", "haiku", "gpt"]
        .iter()
        .any(|n| name.contains(n))
    {
        Some("3p")
    } else {
        None
    }
}

/// Whether bucket `id` belongs to another family than `family`. Buckets of
/// no known family always count.
fn other_family(id: &str, family: Option<&str>) -> bool {
    let Some(family) = family else { return false };
    ["gemini", "3p"]
        .into_iter()
        .any(|f| f != family && id.starts_with(&format!("{f}-")))
}

#[derive(Debug, Deserialize)]
struct AgyQuotaBucket {
    #[serde(default)]
    remaining_fraction: Option<f64>,
    #[serde(default)]
    reset_time: Option<String>,
    #[serde(default)]
    reset_in_seconds: Option<i64>,
    #[serde(default)]
    disabled: bool,
}

/// Parses an Antigravity `statusLine` JSON payload into a normalized [`AgentQuota`].
/// Returns `None` if the JSON is malformed or contains no valid quota windows.
pub fn parse_statusline(bytes: &[u8], now: DateTime<Utc>) -> Option<AgentQuota> {
    let input: AgyStatusline = serde_json::from_slice(bytes).ok()?;
    if input.quota.is_empty() {
        return None;
    }

    let mut windows = Vec::with_capacity(input.quota.len());

    // Emit known buckets in stable display order first.
    for (id, label, secs) in KNOWN_BUCKETS {
        if let Some(bucket) = input.quota.get(id)
            && let Some(w) = to_window(id, Some(label), Some(secs), bucket, now)
        {
            windows.push(w);
        }
    }

    // Preserve any future unknown buckets in deterministic alphabetical order.
    for (id, bucket) in &input.quota {
        if KNOWN_BUCKETS.iter().any(|(known, _, _)| known == id) {
            continue;
        }
        let secs = infer_window_secs(id);
        if let Some(w) = to_window(id, None, secs, bucket, now) {
            windows.push(w);
        }
    }

    let family = input.model.as_ref().and_then(model_family);
    for w in &mut windows {
        w.other_model = other_family(&w.id, family);
    }

    AgentQuota {
        source: AgentKind::Antigravity,
        plan: input.plan_tier,
        measured_at: now,
        windows,
        account: input
            .email
            .as_deref()
            .and_then(|email| super::account_key("antigravity", &[email])),
    }
    .normalized()
}

fn to_window(
    id: &str,
    label: Option<&str>,
    window_secs: Option<u64>,
    bucket: &AgyQuotaBucket,
    now: DateTime<Utc>,
) -> Option<QuotaWindow> {
    let remaining = bucket.remaining_fraction?;
    let parsed_reset = bucket
        .reset_time
        .as_deref()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.to_utc());
    // When reset_time is epoch 0 (agy sends 1970-01-01T00:00:00Z at 100%) or missing,
    // fall back to reset_in_seconds only when strictly positive and not full.
    let resets_at = match parsed_reset {
        Some(ts) if ts > DateTime::UNIX_EPOCH => Some(ts),
        _ => bucket
            .reset_in_seconds
            .filter(|&s| s > 0 && remaining < 1.0)
            .map(|s| now + Duration::seconds(s)),
    };
    QuotaWindow::normalized(
        id,
        label,
        remaining,
        resets_at,
        window_secs,
        bucket.disabled,
    )
}

fn infer_window_secs(id: &str) -> Option<u64> {
    if id.ends_with("-5h") {
        Some(5 * 3600)
    } else if id.ends_with("-weekly") || id.ends_with("-7d") {
        Some(7 * 86_400)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    #[test]
    fn parses_real_antigravity_payload_and_strips_all_pii() {
        let now = ts("2026-12-06T10:30:00Z");
        let raw = serde_json::json!({
            "email": "alice@example.com",
            "cwd": "/work/secret-project",
            "conversation_id": "conv-secret-12345",
            "session_id": "sess-secret-67890",
            "plan_tier": "Google AI Pro",
            "model": {"id": "gemini-4", "display_name": "Gemini 4"},
            "context_window": {"used_percentage": 22.5},
            "quota": {
                "3p-weekly": {
                    "remaining_fraction": 0.91,
                    "reset_time": "2026-12-12T00:00:00Z",
                    "reset_in_seconds": 480600
                },
                "gemini-5h": {
                    "remaining_fraction": 0.5225,
                    "reset_time": "2026-12-06T14:00:00Z",
                    "reset_in_seconds": 12600
                },
                "gemini-weekly": {
                    "remaining_fraction": 1.0,
                    "reset_time": "1970-01-01T00:00:00Z",
                    "reset_in_seconds": 0
                },
                "3p-5h": {
                    "remaining_fraction": 0.0,
                    "reset_time": "2026-12-06T12:00:00Z",
                    "reset_in_seconds": 5400,
                    "disabled": true
                },
                "future-5h": {
                    "remaining_fraction": 0.75,
                    "reset_in_seconds": 3600
                }
            }
        });
        let bytes = serde_json::to_vec(&raw).unwrap();
        let quota = parse_statusline(&bytes, now).unwrap();

        assert_eq!(quota.source, AgentKind::Antigravity);
        assert_eq!(quota.plan.as_deref(), Some("Google AI Pro"));
        assert_eq!(quota.measured_at, now);
        assert_eq!(quota.windows.len(), 5);

        // Stable display order: gemini-5h, gemini-weekly, 3p-5h, 3p-weekly, then unknown sorted.
        assert_eq!(quota.windows[0].id, "gemini-5h");
        assert_eq!(quota.windows[0].label.as_deref(), Some("Gemini 5h"));
        assert_eq!(quota.windows[0].remaining, 0.5225);
        assert_eq!(quota.windows[0].resets_at, Some(ts("2026-12-06T14:00:00Z")));
        assert_eq!(quota.windows[0].window_secs, Some(18_000));

        // Epoch-zero reset_time normalized to None.
        assert_eq!(quota.windows[1].id, "gemini-weekly");
        assert_eq!(quota.windows[1].remaining, 1.0);
        assert_eq!(quota.windows[1].resets_at, None);

        assert_eq!(quota.windows[2].id, "3p-5h");
        assert!(quota.windows[2].disabled);
        assert_eq!(quota.windows[2].remaining, 0.0);

        assert_eq!(quota.windows[3].id, "3p-weekly");
        assert_eq!(quota.windows[3].label.as_deref(), Some("3P 7d"));
        // On a Gemini model, the third-party buckets are another model's.
        assert!(!quota.windows[0].other_model && !quota.windows[1].other_model);
        assert!(quota.windows[2].other_model && quota.windows[3].other_model);
        assert!(!quota.windows[4].other_model);

        // Unknown future bucket falls back to reset_in_seconds and inferred duration.
        assert_eq!(quota.windows[4].id, "future-5h");
        assert_eq!(quota.windows[4].label, None);
        assert_eq!(quota.windows[4].window_secs, Some(18_000));
        assert_eq!(quota.windows[4].resets_at, Some(ts("2026-12-06T11:30:00Z")));

        // The account is a hash of the email, not the email.
        assert_eq!(
            quota.account,
            super::super::account_key("antigravity", &["alice@example.com"])
        );

        // Privacy check: none of the sensitive fields survive serialization.
        let serialized = serde_json::to_string(&quota).unwrap();
        for forbidden in [
            "alice@example.com",
            "secret-project",
            "conv-secret-12345",
            "sess-secret-67890",
            "context_window",
            "gemini-4",
        ] {
            assert!(
                !serialized.contains(forbidden),
                "leaked `{forbidden}` in {serialized}"
            );
        }
    }

    /// A statusLine with Gemini's weekly bucket nearly spent and the
    /// third-party ones full, from `model`.
    fn lamp(model: serde_json::Value) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "model": model,
            "quota": {
                "gemini-5h": {"remaining_fraction": 0.9, "reset_time": "2026-12-11T15:00:00Z"},
                "gemini-weekly": {"remaining_fraction": 0.03, "reset_time": "2026-12-13T10:09:00Z"},
                "3p-5h": {"remaining_fraction": 1.0, "reset_time": "1970-01-01T00:00:00Z"},
                "3p-weekly": {"remaining_fraction": 1.0, "reset_time": "1970-01-01T00:00:00Z"},
                "future-5h": {"remaining_fraction": 0.5, "reset_in_seconds": 3600}
            }
        }))
        .unwrap()
    }

    fn other_models(quota: &AgentQuota) -> Vec<&str> {
        quota
            .windows
            .iter()
            .filter(|w| w.other_model)
            .map(|w| w.id.as_str())
            .collect()
    }

    #[test]
    fn marks_the_buckets_of_the_models_not_in_use() {
        let now = ts("2026-12-11T12:00:00Z");
        let parse = |model| parse_statusline(&lamp(model), now).unwrap();
        let gemini = parse(serde_json::json!({"id": "gemini-4", "display_name": "Gemini 4"}));
        assert_eq!(other_models(&gemini), ["3p-5h", "3p-weekly"]);
        let sonnet = parse(
            serde_json::json!({"id": "claude-sonnet-4-6", "display_name": "Claude Sonnet 4.6"}),
        );
        assert_eq!(other_models(&sonnet), ["gemini-5h", "gemini-weekly"]);
        let gpt = parse(serde_json::json!({"display_name": "GPT-OSS 120B"}));
        assert_eq!(other_models(&gpt), ["gemini-5h", "gemini-weekly"]);
        // A model it cannot tell, or none: every bucket counts.
        assert!(other_models(&parse(serde_json::json!({"id": "mystery-1"}))).is_empty());
        assert!(other_models(&parse(serde_json::Value::Null)).is_empty());
        // Switching models changes the snapshot, so the file is rewritten.
        assert!(!gemini.semantically_similar(&sonnet, 0.001, 60));
        // The mark survives the trip through the quota file and the card.
        let back: AgentQuota =
            serde_json::from_slice(&serde_json::to_vec(&sonnet).unwrap()).unwrap();
        assert_eq!(back.normalized().unwrap(), sonnet);
    }

    /// lamp was paused for `gemini-weekly` and stayed paused after switching
    /// to Sonnet, whose buckets were full.
    #[test]
    fn switching_to_a_model_with_quota_left_ends_the_pause() {
        use crate::app::reserve::{GateSettings, QuotaGate};
        use koine_protocol::QuotaReserve;
        let gate = QuotaGate::new(
            QuotaReserve {
                short: 0.15,
                long: 0.05,
            },
            GateSettings {
                margin: 0.02,
                max_age: Duration::minutes(10),
            },
        );
        let now = ts("2026-12-11T12:00:00Z");
        let gemini = parse_statusline(&lamp(serde_json::json!({"id": "gemini-4"})), now).unwrap();
        gate.observe(&gemini, now);
        let pause = gate
            .pause_at(now)
            .expect("Gemini's weekly bucket is below the reserve");
        assert_eq!(pause.windows, ["gemini-weekly"]);

        let later = now + Duration::minutes(1);
        let sonnet =
            parse_statusline(&lamp(serde_json::json!({"id": "claude-sonnet-4-6"})), later).unwrap();
        gate.observe(&sonnet, later);
        assert_eq!(gate.pause_at(later), None);

        // Back on Gemini, the pause comes back.
        let after = later + Duration::minutes(1);
        gate.observe(
            &parse_statusline(&lamp(serde_json::json!({"id": "gemini-4"})), after).unwrap(),
            after,
        );
        assert_eq!(gate.pause_at(after).unwrap().windows, ["gemini-weekly"]);
    }

    #[test]
    fn ignores_malformed_or_empty_payloads() {
        let now = ts("2026-12-06T10:30:00Z");
        assert!(parse_statusline(b"not json", now).is_none());
        assert!(parse_statusline(br#"{"plan_tier":"Pro"}"#, now).is_none());
        assert!(parse_statusline(br#"{"quota":{}}"#, now).is_none());
    }
}
