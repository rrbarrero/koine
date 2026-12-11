//! Client-agnostic quota snapshots published on [`crate::AgentCard`].

use std::collections::HashSet;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::card::AgentKind;

/// Maximum number of quota windows carried on one card.
pub const MAX_WINDOWS: usize = 16;

/// Maximum byte length of short quota text fields (`plan`, window `id` and `label`).
pub const MAX_TEXT_LEN: usize = 64;

/// Default age after which a quota snapshot is considered stale (15 minutes).
pub const DEFAULT_STALE_SECS: i64 = 15 * 60;

/// Quantization factor for [`QuotaWindow::remaining`] (4 decimal places = 0.01%).
const REMAINING_SCALE: f64 = 10_000.0;

/// Quota snapshot reported by an agent's client, independent of the client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentQuota {
    /// Client that produced this reading (e.g. `antigravity`, `claude`, `codex`).
    pub source: AgentKind,
    /// Subscription plan or tier, if exposed by the client (e.g. `"Google AI Pro"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// UTC instant when this snapshot was measured on the agent's host.
    pub measured_at: DateTime<Utc>,
    /// Rate-limit windows in stable display order (short to long).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<QuotaWindow>,
    /// Key of the client account the quota belongs to: a SHA-256 of the
    /// account, never the account (see [`is_account_key`]). Agents on the
    /// same account share its quota. Never on the agent's card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
}

/// Whether `s` is an account key: 64 lowercase hex digits.
pub fn is_account_key(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// One quota window (for example a 5-hour rolling cap or a weekly allowance).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaWindow {
    /// Stable identifier of the window (e.g. `"gemini-5h"`, `"5h"`, `"7d"`).
    pub id: String,
    /// Short human-readable label for display; falls back to [`Self::id`] if absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Remaining fraction in `0.0..=1.0` (`0.0` = exhausted, `1.0` = full).
    pub remaining: f64,
    /// UTC timestamp when the window resets, or `None` when full / no timer is active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<DateTime<Utc>>,
    /// Nominal duration of the window in seconds, if known (e.g. `18000`, `604800`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_secs: Option<u64>,
    /// Whether the client reports this window as disabled.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
    /// Whether the window counts other models than the one the client uses
    /// now (Antigravity keeps one for Gemini and one for the others). It
    /// is shown, but does not pause the agent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub other_model: bool,
}

impl QuotaWindow {
    /// Builds a normalized window, clamping and quantizing `remaining`, dropping
    /// epoch-zero `resets_at`, and sanitizing text fields. Returns `None` if
    /// `id` is empty after sanitization or `remaining` is not finite.
    pub fn normalized(
        id: &str,
        label: Option<&str>,
        remaining: f64,
        resets_at: Option<DateTime<Utc>>,
        window_secs: Option<u64>,
        disabled: bool,
    ) -> Option<Self> {
        let id = sanitize_text(id)?;
        let label = label.and_then(sanitize_text);
        let remaining = quantize_remaining(remaining)?;
        let resets_at = normalize_reset(resets_at);
        let window_secs = window_secs.filter(|&s| s > 0);
        Some(Self {
            id,
            label,
            remaining,
            resets_at,
            window_secs,
            disabled,
            other_model: false,
        })
    }

    /// Whether this window satisfies all wire invariants.
    pub fn is_valid(&self) -> bool {
        is_valid_text(&self.id)
            && self.label.as_deref().is_none_or(is_valid_text)
            && self.remaining.is_finite()
            && (0.0..=1.0).contains(&self.remaining)
            && self.resets_at.is_none_or(|t| t > DateTime::UNIX_EPOCH)
            && self.window_secs.is_none_or(|s| s > 0)
    }

    /// Whether the window's reset timestamp has passed while remaining quota was
    /// below 100%, indicating the reading is awaiting a fresh measurement.
    pub fn reset_passed(&self, now: DateTime<Utc>) -> bool {
        !self.disabled && self.remaining < 1.0 && self.resets_at.is_some_and(|t| t <= now)
    }

    /// Compares two windows allowing a small tolerance on `remaining` and `resets_at`.
    pub fn semantically_similar(
        &self,
        other: &Self,
        remaining_epsilon: f64,
        reset_tolerance_secs: i64,
    ) -> bool {
        self.id == other.id
            && self.label == other.label
            && self.disabled == other.disabled
            && self.other_model == other.other_model
            && self.window_secs == other.window_secs
            && (self.remaining - other.remaining).abs() < remaining_epsilon
            && match (self.resets_at, other.resets_at) {
                (None, None) => true,
                (Some(a), Some(b)) => {
                    a.signed_duration_since(b).num_seconds().abs() < reset_tolerance_secs
                }
                _ => false,
            }
    }
}

impl AgentQuota {
    /// Normalizes `self`: sanitizes `plan` and each window, deduplicates window
    /// IDs (keeping the first), and caps at [`MAX_WINDOWS`]. Returns `None` if
    /// no valid windows remain.
    pub fn normalized(self) -> Option<Self> {
        let plan = self.plan.as_deref().and_then(sanitize_text);
        let mut seen = HashSet::new();
        let mut windows = Vec::with_capacity(self.windows.len().min(MAX_WINDOWS));
        for w in self.windows {
            if windows.len() >= MAX_WINDOWS {
                break;
            }
            if let Some(norm) = QuotaWindow::normalized(
                &w.id,
                w.label.as_deref(),
                w.remaining,
                w.resets_at,
                w.window_secs,
                w.disabled,
            ) && seen.insert(norm.id.clone())
            {
                windows.push(QuotaWindow {
                    other_model: w.other_model,
                    ..norm
                });
            }
        }
        if windows.is_empty() {
            return None;
        }
        Some(Self {
            source: self.source,
            plan,
            measured_at: self.measured_at,
            windows,
            account: self.account.filter(|a| is_account_key(a)),
        })
    }

    /// Whether this snapshot satisfies all wire invariants.
    pub fn is_valid(&self) -> bool {
        if self.windows.is_empty() || self.windows.len() > MAX_WINDOWS {
            return false;
        }
        if !self.plan.as_deref().is_none_or(is_valid_text)
            || !self.account.as_deref().is_none_or(is_account_key)
        {
            return false;
        }
        let mut seen = HashSet::with_capacity(self.windows.len());
        self.windows
            .iter()
            .all(|w| w.is_valid() && seen.insert(w.id.as_str()))
    }

    /// The snapshot as the agent's card shows it: without the account.
    pub fn for_card(mut self) -> Self {
        self.account = None;
        self
    }

    /// Whether this reading is older than `max_age` relative to `now`.
    pub fn is_stale(&self, now: DateTime<Utc>, max_age: Duration) -> bool {
        now.signed_duration_since(self.measured_at) > max_age
    }

    /// Whether two snapshots represent the same quota state (ignoring `measured_at`)
    /// within the given tolerances on `remaining` and `resets_at`.
    pub fn semantically_similar(
        &self,
        other: &Self,
        remaining_epsilon: f64,
        reset_tolerance_secs: i64,
    ) -> bool {
        self.source == other.source
            && self.plan == other.plan
            && self.account == other.account
            && self.windows.len() == other.windows.len()
            && self
                .windows
                .iter()
                .zip(&other.windows)
                .all(|(a, b)| a.semantically_similar(b, remaining_epsilon, reset_tolerance_secs))
    }
}

fn sanitize_text(raw: &str) -> Option<String> {
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    let end = trimmed.floor_char_boundary(MAX_TEXT_LEN);
    let bounded = trimmed[..end].trim_end();
    (!bounded.is_empty()).then(|| bounded.to_owned())
}

fn is_valid_text(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_TEXT_LEN
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

fn quantize_remaining(raw: f64) -> Option<f64> {
    if !raw.is_finite() {
        return None;
    }
    let clamped = raw.clamp(0.0, 1.0);
    let rounded = (clamped * REMAINING_SCALE).round() / REMAINING_SCALE;
    Some(if rounded == 0.0 { 0.0 } else { rounded })
}

fn normalize_reset(ts: Option<DateTime<Utc>>) -> Option<DateTime<Utc>> {
    ts.filter(|&t| t > DateTime::UNIX_EPOCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    #[test]
    fn normalizes_bounds_epoch_reset_and_text() {
        let w = QuotaWindow::normalized(
            "  gemini-5h\n ",
            Some(" Gemini 5h "),
            1.42,
            Some(DateTime::UNIX_EPOCH),
            Some(18_000),
            false,
        )
        .unwrap();
        assert_eq!(w.id, "gemini-5h");
        assert_eq!(w.label.as_deref(), Some("Gemini 5h"));
        assert_eq!(w.remaining, 1.0);
        assert_eq!(w.resets_at, None);
        assert_eq!(w.window_secs, Some(18_000));
        assert!(w.is_valid());

        let low = QuotaWindow::normalized("w", None, -0.5, None, Some(0), false).unwrap();
        assert_eq!(low.remaining, 0.0);
        assert_eq!(low.window_secs, None);

        assert!(QuotaWindow::normalized("w", None, f64::NAN, None, None, false).is_none());
        assert!(QuotaWindow::normalized("w", None, f64::INFINITY, None, None, false).is_none());
        assert!(QuotaWindow::normalized("   \t\n", None, 0.5, None, None, false).is_none());
    }

    #[test]
    fn enforces_window_count_and_uniqueness_limits() {
        let mut windows = Vec::new();
        for i in 0..20 {
            windows.push(QuotaWindow {
                id: format!("w-{i}"),
                label: None,
                remaining: 0.5,
                resets_at: None,
                window_secs: None,
                disabled: false,
                other_model: false,
            });
        }
        let quota = AgentQuota {
            source: AgentKind::Antigravity,
            plan: Some("x".repeat(100)),
            measured_at: ts("2026-12-06T10:00:00Z"),
            windows,
            account: None,
        };
        assert!(!quota.is_valid());
        let norm = quota.normalized().unwrap();
        assert_eq!(norm.windows.len(), MAX_WINDOWS);
        assert_eq!(norm.plan.as_deref().unwrap().len(), MAX_TEXT_LEN);
        assert!(norm.is_valid());

        // Duplicate ids are rejected by is_valid and deduplicated by normalized.
        let dup = AgentQuota {
            source: AgentKind::Claude,
            plan: None,
            measured_at: ts("2026-12-06T10:00:00Z"),
            windows: vec![
                QuotaWindow::normalized("5h", None, 0.8, None, None, false).unwrap(),
                QuotaWindow::normalized("5h", None, 0.2, None, None, false).unwrap(),
            ],
            account: None,
        };
        assert!(!dup.is_valid());
        let dedup = dup.normalized().unwrap();
        assert_eq!(dedup.windows.len(), 1);
        assert_eq!(dedup.windows[0].remaining, 0.8);
    }

    #[test]
    fn staleness_and_reset_passed_depend_on_clock() {
        let measured = ts("2026-12-06T10:00:00Z");
        let w = QuotaWindow::normalized(
            "5h",
            None,
            0.5,
            Some(ts("2026-12-06T10:10:00Z")),
            Some(18_000),
            false,
        )
        .unwrap();
        let quota = AgentQuota {
            source: AgentKind::Antigravity,
            plan: Some("Google AI Pro".into()),
            measured_at: measured,
            windows: vec![w],
            account: None,
        };
        let max_age = Duration::seconds(DEFAULT_STALE_SECS);
        assert!(!quota.is_stale(ts("2026-12-06T10:15:00Z"), max_age));
        assert!(quota.is_stale(ts("2026-12-06T10:15:01Z"), max_age));

        assert!(!quota.windows[0].reset_passed(ts("2026-12-06T10:09:59Z")));
        assert!(quota.windows[0].reset_passed(ts("2026-12-06T10:10:00Z")));

        let full = QuotaWindow::normalized(
            "5h",
            None,
            1.0,
            Some(ts("2026-12-06T10:10:00Z")),
            None,
            false,
        )
        .unwrap();
        assert!(!full.reset_passed(ts("2026-12-06T10:11:00Z")));
    }

    #[test]
    fn semantic_similarity_uses_tolerances() {
        let mk = |rem: f64, reset: &str, measured: &str| AgentQuota {
            source: AgentKind::Antigravity,
            plan: Some("Google AI Pro".into()),
            measured_at: ts(measured),
            windows: vec![
                QuotaWindow::normalized(
                    "gemini-5h",
                    Some("Gemini 5h"),
                    rem,
                    Some(ts(reset)),
                    Some(18_000),
                    false,
                )
                .unwrap(),
            ],
            account: None,
        };
        let a = mk(0.750, "2026-12-06T15:00:00Z", "2026-12-06T10:00:00Z");
        let b = mk(0.752, "2026-12-06T15:00:30Z", "2026-12-06T10:02:00Z");
        assert!(a.semantically_similar(&b, 0.005, 60));

        let c = mk(0.740, "2026-12-06T15:00:00Z", "2026-12-06T10:02:00Z");
        assert!(!a.semantically_similar(&c, 0.005, 60));

        let d = mk(0.750, "2026-12-06T15:02:00Z", "2026-12-06T10:02:00Z");
        assert!(!a.semantically_similar(&d, 0.005, 60));
    }

    #[test]
    fn wire_json_omits_optional_fields_and_round_trips() {
        let quota = AgentQuota {
            source: AgentKind::Antigravity,
            plan: None,
            measured_at: ts("2026-12-06T10:00:00Z"),
            windows: vec![QuotaWindow::normalized("5h", None, 0.625, None, None, false).unwrap()],
            account: None,
        };
        let json = serde_json::to_value(&quota).unwrap();
        assert!(json.get("plan").is_none());
        let w = &json["windows"][0];
        for absent in ["label", "resets_at", "window_secs", "disabled"] {
            assert!(w.get(absent).is_none(), "{absent} present in {w}");
        }
        assert_eq!(serde_json::from_value::<AgentQuota>(json).unwrap(), quota);
    }
}
