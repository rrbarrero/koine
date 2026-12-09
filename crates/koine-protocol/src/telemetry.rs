//! Operational events a bridge reports to koined: what happened and when,
//! never message content. koined adds what it sees from the broker.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

/// Most events in one batch.
pub const MAX_BATCH: usize = 100;

/// Longest free-text field (version, tool, client, window...), in bytes.
pub const MAX_FIELD_LEN: usize = 64;

/// Longest latency accepted, in milliseconds (one hour).
pub const MAX_LATENCY_MS: u64 = 3_600_000;

/// What a bridge sends to `POST /api/v1/telemetry`. The agent is the one the
/// token belongs to: a batch never names it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    /// The events, oldest first.
    pub events: Vec<Event>,
    /// Events the bridge dropped since its last accepted batch (queue full,
    /// koined unreachable).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub dropped: u64,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// One event, with the bridge's clock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    /// A message pushed into the client's session, or a push that failed.
    Delivery {
        /// When the push ended.
        at: DateTime<Utc>,
        /// Whether it reached the client.
        outcome: DeliveryOutcome,
        /// Why it failed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<FailureClass>,
        /// How long the push took.
        latency_ms: u64,
        /// Whether the bridge had a session bound when it pushed.
        bound: bool,
    },
    /// A model turn taken from the bridge's turn budget, or refused by it.
    Turn {
        /// When.
        at: DateTime<Utc>,
        /// What the budget did.
        outcome: TurnOutcome,
        /// Seconds until the next turn, when refused.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_after_secs: Option<u64>,
    },
    /// The bridge started serving its client.
    Start {
        /// When.
        at: DateTime<Utc>,
        /// Bridge build.
        version: String,
        /// Client behind the bridge (`codex`, `claude`...).
        target: String,
        /// Operating system.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        os: Option<String>,
        /// CPU architecture.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        arch: Option<String>,
    },
    /// The bridge stopped.
    Stop {
        /// When.
        at: DateTime<Utc>,
        /// Whether the session ended cleanly.
        clean: bool,
    },
    /// One quota window as the client reported it.
    Quota {
        /// When the bridge published it.
        at: DateTime<Utc>,
        /// Window id (`5h`, `7d`, `gemini-5h`...).
        window: String,
        /// Remaining fraction, `0.0..=1.0`.
        remaining: f64,
        /// When the window resets.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resets_at: Option<DateTime<Utc>>,
        /// When the client measured it on the host.
        measured_at: DateTime<Utc>,
        /// Key of the client account (see [`crate::quota::is_account_key`]),
        /// when the client tells which account it is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
    },
    /// A tool approval asked of the operator, and how it ended.
    Approval {
        /// When.
        at: DateTime<Utc>,
        /// Where it stands.
        outcome: ApprovalOutcome,
        /// Client tool or permission name.
        tool: String,
        /// Client that asked (`antigravity`, `codex`, `opencode`).
        client: String,
    },
    /// The bridge stopped starting turns because a quota window fell below
    /// its reserve, or started again.
    Pause {
        /// When.
        at: DateTime<Utc>,
        /// Paused or resumed.
        outcome: PauseOutcome,
        /// The window that paused the agent (on resume, the one that did).
        window: String,
        /// Its remaining fraction in the reading that decided.
        remaining: f64,
        /// The reserve plus the margin that applied to it.
        threshold: f64,
    },
    /// An administrator let the agent ignore the reserve, or that ended.
    Override {
        /// When the bridge applied the change.
        at: DateTime<Utc>,
        /// Applied, withdrawn or expired.
        outcome: OverrideOutcome,
        /// Until when it applies, when applied.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until: Option<DateTime<Utc>>,
    },
}

/// What happened to an agent's leave to ignore the quota reserve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverrideOutcome {
    /// It started, or its end changed.
    Applied,
    /// An administrator withdrew it.
    Withdrawn,
    /// Its time ran out.
    Expired,
}

/// Whether a quota pause started or ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseOutcome {
    /// A window fell below its reserve.
    Paused,
    /// A fresh reading put every window above its reserve.
    Resumed,
}

/// Whether a push reached the client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryOutcome {
    /// Pushed.
    Ok,
    /// Not pushed; the message waits in the inbox.
    Failed,
}

/// Class of a failed push.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureClass {
    /// Worth retrying (network, 5xx, 408, 429, no session found yet).
    Transient,
    /// The destination is broken (most 4xx).
    Permanent,
    /// This message alone was refused (413).
    Rejected,
    /// The local push timeout expired.
    Timeout,
}

/// What the turn budget did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnOutcome {
    /// A push took a turn.
    Taken,
    /// The push did not start a turn: the turn went back to the budget.
    Refunded,
    /// Over the budget: the message waits in the inbox.
    Refused,
}

/// Where a tool approval stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalOutcome {
    /// Sent to the operator.
    Requested,
    /// The operator approved it.
    Approved,
    /// The operator denied it.
    Denied,
    /// No usable decision before the client stopped waiting.
    Expired,
    /// The client settled it another way and withdrew the request.
    Withdrawn,
}

/// Why koined refuses an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InvalidEvent {
    /// Its time is too far from koined's clock.
    #[error("event time out of range")]
    Time,
    /// A text field is empty, too long or has control characters.
    #[error("invalid text field")]
    Text,
    /// A number is out of range.
    #[error("value out of range")]
    Value,
}

/// `s` as a valid text field: control characters removed, cut to
/// [`MAX_FIELD_LEN`] bytes on a character boundary, `unknown` if empty.
pub fn field(s: &str) -> String {
    let mut out: String = s.chars().filter(|c| !c.is_control()).collect();
    out.truncate(out.floor_char_boundary(MAX_FIELD_LEN));
    if out.is_empty() {
        "unknown".into()
    } else {
        out
    }
}

fn text(s: &str) -> Result<(), InvalidEvent> {
    if s.is_empty() || s.len() > MAX_FIELD_LEN || s.chars().any(char::is_control) {
        return Err(InvalidEvent::Text);
    }
    Ok(())
}

impl Event {
    /// The event's type name, as on the wire.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Delivery { .. } => "delivery",
            Self::Turn { .. } => "turn",
            Self::Start { .. } => "start",
            Self::Stop { .. } => "stop",
            Self::Quota { .. } => "quota",
            Self::Approval { .. } => "approval",
            Self::Pause { .. } => "pause",
            Self::Override { .. } => "override",
        }
    }

    /// When it happened, by the bridge's clock.
    pub fn at(&self) -> DateTime<Utc> {
        match self {
            Self::Delivery { at, .. }
            | Self::Turn { at, .. }
            | Self::Start { at, .. }
            | Self::Stop { at, .. }
            | Self::Quota { at, .. }
            | Self::Approval { at, .. }
            | Self::Pause { at, .. }
            | Self::Override { at, .. } => *at,
        }
    }

    /// Checks the fields serde cannot: lengths, ranges and a time within a
    /// day before `now` (and an hour after, for clock skew).
    pub fn validate(&self, now: DateTime<Utc>) -> Result<(), InvalidEvent> {
        let in_range =
            |t: DateTime<Utc>| t >= now - Duration::days(1) && t <= now + Duration::hours(1);
        if !in_range(self.at()) {
            return Err(InvalidEvent::Time);
        }
        match self {
            Self::Delivery {
                outcome,
                reason,
                latency_ms,
                ..
            } => {
                let consistent = match outcome {
                    DeliveryOutcome::Ok => reason.is_none(),
                    DeliveryOutcome::Failed => reason.is_some(),
                };
                if !consistent || *latency_ms > MAX_LATENCY_MS {
                    return Err(InvalidEvent::Value);
                }
            }
            Self::Turn {
                outcome,
                retry_after_secs,
                ..
            } => {
                let consistent = match outcome {
                    TurnOutcome::Refused => retry_after_secs.is_some_and(|s| s <= 86_400),
                    _ => retry_after_secs.is_none(),
                };
                if !consistent {
                    return Err(InvalidEvent::Value);
                }
            }
            Self::Start {
                version,
                target,
                os,
                arch,
                ..
            } => {
                text(version)?;
                text(target)?;
                os.as_deref().map(text).transpose()?;
                arch.as_deref().map(text).transpose()?;
            }
            Self::Stop { .. } | Self::Override { .. } => {}
            Self::Quota {
                window,
                remaining,
                resets_at,
                measured_at,
                account,
                ..
            } => {
                text(window)?;
                if !account.as_deref().is_none_or(crate::quota::is_account_key) {
                    return Err(InvalidEvent::Text);
                }
                if !(0.0..=1.0).contains(remaining) {
                    return Err(InvalidEvent::Value);
                }
                if !in_range(*measured_at) {
                    return Err(InvalidEvent::Time);
                }
                if resets_at.is_some_and(|r| r > now + Duration::days(31)) {
                    return Err(InvalidEvent::Time);
                }
            }
            Self::Approval { tool, client, .. } => {
                text(tool)?;
                text(client)?;
            }
            Self::Pause {
                window,
                remaining,
                threshold,
                ..
            } => {
                text(window)?;
                if ![remaining, threshold]
                    .iter()
                    .all(|v| (0.0..=1.0).contains(*v))
                {
                    return Err(InvalidEvent::Value);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        "2026-12-08T12:00:00Z".parse().unwrap()
    }

    #[test]
    fn events_round_trip_with_their_type_tag() {
        let events = vec![
            Event::Delivery {
                at: now(),
                outcome: DeliveryOutcome::Failed,
                reason: Some(FailureClass::Timeout),
                latency_ms: 30_000,
                bound: false,
            },
            Event::Turn {
                at: now(),
                outcome: TurnOutcome::Refused,
                retry_after_secs: Some(120),
            },
            Event::Quota {
                at: now(),
                window: "5h".into(),
                remaining: 0.42,
                resets_at: Some(now() + Duration::hours(2)),
                measured_at: now() - Duration::seconds(30),
                account: Some("ab".repeat(32)),
            },
            Event::Approval {
                at: now(),
                outcome: ApprovalOutcome::Withdrawn,
                tool: "run_command".into(),
                client: "antigravity".into(),
            },
        ];
        let batch = Batch { events, dropped: 3 };
        let json = serde_json::to_value(&batch).unwrap();
        assert_eq!(json["events"][0]["type"], "delivery");
        assert_eq!(json["events"][0]["reason"], "timeout");
        assert_eq!(json["events"][1]["outcome"], "refused");
        assert_eq!(serde_json::from_value::<Batch>(json).unwrap(), batch);
    }

    #[test]
    fn unknown_types_and_fields_are_refused() {
        let at = "2026-12-08T12:00:00Z";
        for bad in [
            format!(r#"{{"events":[{{"type":"keylog","at":"{at}"}}]}}"#),
            format!(r#"{{"events":[{{"type":"stop","at":"{at}","clean":true,"text":"hi"}}]}}"#),
            r#"{"events":[],"agent":"default:other"}"#.to_string(),
            format!(
                r#"{{"events":[{{"type":"delivery","at":"{at}","outcome":"lost","latency_ms":1,"bound":true}}]}}"#
            ),
        ] {
            assert!(serde_json::from_str::<Batch>(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn field_makes_any_text_valid() {
        assert_eq!(field(""), "unknown");
        assert_eq!(field("run\n_command"), "run_command");
        let long = field(&"é".repeat(MAX_FIELD_LEN));
        assert!(long.len() <= MAX_FIELD_LEN && text(&long).is_ok());
    }

    #[test]
    fn validation_checks_times_texts_and_ranges() {
        let ok = Event::Stop {
            at: now(),
            clean: true,
        };
        assert_eq!(ok.validate(now()), Ok(()));
        let old = Event::Stop {
            at: now() - Duration::days(2),
            clean: true,
        };
        assert_eq!(old.validate(now()), Err(InvalidEvent::Time));
        let quota = |remaining: f64, account: Option<String>| Event::Quota {
            at: now(),
            window: "5h".into(),
            remaining,
            resets_at: None,
            measured_at: now(),
            account,
        };
        assert_eq!(quota(1.5, None).validate(now()), Err(InvalidEvent::Value));
        assert_eq!(
            quota(f64::NAN, None).validate(now()),
            Err(InvalidEvent::Value)
        );
        assert_eq!(quota(0.5, Some("0f".repeat(32))).validate(now()), Ok(()));
        for account in [
            "alice@example.com".to_owned(),
            "AB".repeat(32),
            "ab".repeat(31),
        ] {
            assert_eq!(
                quota(0.5, Some(account)).validate(now()),
                Err(InvalidEvent::Text)
            );
        }
        let approval = Event::Approval {
            at: now(),
            outcome: ApprovalOutcome::Requested,
            tool: "x".repeat(MAX_FIELD_LEN + 1),
            client: "codex".into(),
        };
        assert_eq!(approval.validate(now()), Err(InvalidEvent::Text));
        let inconsistent = Event::Delivery {
            at: now(),
            outcome: DeliveryOutcome::Ok,
            reason: Some(FailureClass::Transient),
            latency_ms: 5,
            bound: true,
        };
        assert_eq!(inconsistent.validate(now()), Err(InvalidEvent::Value));
    }
}
