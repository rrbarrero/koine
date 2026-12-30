//! What an agent may be stuck on, as its bridge tells koined.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::MessageId;

/// How often a bridge repeats its report while something waits, in seconds.
pub const REPEAT_SECS: u64 = 60;
/// Without a report for this long, koined forgets the agent's waits.
pub const FORGET_SECS: i64 = 150;
/// Most waits in a report.
pub const MAX_WAITS: usize = 16;

/// On a card: messages the agent does not read for a while.
pub const WATCH_UNREAD: &str = "unread";
/// On a card: only messages that could not be delivered, as the client does
/// not say what it read.
pub const WATCH_UNDELIVERED: &str = "undelivered";

/// On a card: commands and questions that wait in the client's terminal.
pub const WATCH_TERMINAL: &str = "terminal";

/// What the bridge noticed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitKind {
    /// A tool call neither ends nor asks the panel: its client may be
    /// asking in its terminal.
    Terminal,
    /// It has not read its messages for a while.
    Unread,
    /// Its session is open but koine is not connected in it: it can neither
    /// ask nor hear. koined notices this one by itself.
    Stopped,
    /// From a newer bridge.
    #[serde(other)]
    Unknown,
}

/// One thing that waits, from when it is noticed until it ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wait {
    /// The same while it lasts.
    pub id: MessageId,
    /// What was noticed.
    pub kind: WaitKind,
    /// Since when.
    pub since: DateTime<Utc>,
    /// The tool called.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// Its command, with known shapes of secrets covered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Messages not read.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub count: u32,
    /// The operator approved this call in the panel, and its client asks
    /// again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub approved: bool,
    /// Likely a long command: shown in the panel, not notified.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    /// koined already knew of it: after a restart of koined, it is not
    /// news.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub announced: bool,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde asks for a reference
fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// All that waits now; empty when nothing does.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitReport {
    /// In no particular order.
    pub waits: Vec<Wait>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_from_a_newer_bridge_is_read() {
        let report: WaitReport = serde_json::from_str(
            r#"{"waits":[{"id":"w1","kind":"later","since":"2026-01-01T00:00:00Z","more":1}],"x":2}"#,
        )
        .unwrap();
        let wait = &report.waits[0];
        assert_eq!((wait.kind, wait.count), (WaitKind::Unknown, 0));
        assert!(!wait.announced && wait.command.is_none());
    }
}
