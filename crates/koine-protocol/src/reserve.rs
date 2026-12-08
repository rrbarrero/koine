//! Quota reserve: the share of each quota window that agents leave for the
//! user. koined keeps one reserve per client; a bridge stops starting turns
//! when any window of its client falls below its reserve.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::quota::QuotaWindow;

/// Windows up to this long (or without a known length) are short windows.
pub const SHORT_WINDOW_MAX_SECS: u64 = 24 * 3600;
/// Default reserve of short windows (the 5-hour one).
pub const DEFAULT_SHORT: f64 = 0.15;
/// Default reserve of long windows (the weekly one).
pub const DEFAULT_LONG: f64 = 0.05;
/// Highest reserve an administrator may set.
pub const MAX_RESERVE: f64 = 0.9;
/// Clients whose quota koine reads, so a reserve applies to them.
pub const CLIENTS: &[&str] = &["codex", "antigravity"];

/// Reserve of one client, as fractions of each window (`0.15` = 15 %).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuotaReserve {
    /// Reserve of windows up to [`SHORT_WINDOW_MAX_SECS`] long.
    pub short: f64,
    /// Reserve of longer windows.
    pub long: f64,
}

impl Default for QuotaReserve {
    fn default() -> Self {
        Self {
            short: DEFAULT_SHORT,
            long: DEFAULT_LONG,
        }
    }
}

impl QuotaReserve {
    /// Whether both fractions are within `0.0..=MAX_RESERVE`.
    pub fn is_valid(&self) -> bool {
        [self.short, self.long]
            .iter()
            .all(|v| v.is_finite() && (0.0..=MAX_RESERVE).contains(v))
    }

    /// The reserve that applies to `window`.
    pub fn for_window(&self, window: &QuotaWindow) -> f64 {
        if is_long(window) {
            self.long
        } else {
            self.short
        }
    }
}

/// Whether `window` is a long window. One without a known length is short.
pub fn is_long(window: &QuotaWindow) -> bool {
    window
        .window_secs
        .is_some_and(|secs| secs > SHORT_WINDOW_MAX_SECS)
}

/// Reserves of every client, as koined serves them to bridges.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QuotaReserves {
    /// By client name (`codex`, `antigravity`).
    pub reserves: BTreeMap<String, QuotaReserve>,
    /// Until when the asking agent ignores the reserve, when an
    /// administrator said so. Only in the answer to a bridge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignore_until: Option<DateTime<Utc>>,
}

impl QuotaReserves {
    /// The reserve of `client`, or the default.
    pub fn get(&self, client: &str) -> QuotaReserve {
        self.reserves.get(client).copied().unwrap_or_default()
    }
}

/// Why a bridge is not starting turns: a quota window is below its reserve.
/// Published on the agent's card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaPause {
    /// When the pause started.
    pub since: DateTime<Utc>,
    /// When the last window below its reserve resets; `None` when a window
    /// gives no reset time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<DateTime<Utc>>,
    /// Windows below their reserve.
    pub windows: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(secs: Option<u64>) -> QuotaWindow {
        QuotaWindow::normalized("w", None, 0.5, None, secs, false).unwrap()
    }

    #[test]
    fn windows_up_to_a_day_or_of_unknown_length_take_the_short_reserve() {
        let reserve = QuotaReserve {
            short: 0.15,
            long: 0.05,
        };
        assert_eq!(reserve.for_window(&window(Some(5 * 3600))), 0.15);
        assert_eq!(reserve.for_window(&window(Some(24 * 3600))), 0.15);
        assert_eq!(reserve.for_window(&window(None)), 0.15);
        assert_eq!(reserve.for_window(&window(Some(7 * 86_400))), 0.05);
    }

    #[test]
    fn reserves_default_per_client_and_refuse_unknown_fields_and_ranges() {
        assert_eq!(
            QuotaReserves::default().get("codex"),
            QuotaReserve::default()
        );
        assert!(serde_json::from_str::<QuotaReserve>(r#"{"short":0.1,"long":0.1,"x":1}"#).is_err());
        assert!(
            !QuotaReserve {
                short: 0.95,
                long: 0.0
            }
            .is_valid()
        );
        assert!(
            !QuotaReserve {
                short: f64::NAN,
                long: 0.0
            }
            .is_valid()
        );
        assert!(
            !QuotaReserve {
                short: 0.1,
                long: -0.1
            }
            .is_valid()
        );
        assert!(
            QuotaReserve {
                short: 0.0,
                long: 0.9
            }
            .is_valid()
        );
    }
}
