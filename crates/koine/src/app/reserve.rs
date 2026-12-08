//! The quota reserve brake. While any quota window of the client is below
//! its reserve plus a margin, the bridge starts no turns for incoming
//! messages: they wait in the inbox, as over the turn budget. The
//! operator's messages always go through.
//!
//! Rules:
//! - Any window below its threshold pauses, from a fresh or a stale reading.
//!   A stale reading's window whose reset time has passed is ignored: its
//!   value is no longer true.
//! - Only a fresh reading with every window above its threshold resumes. A
//!   reading is fresh when it was measured at most `max_age` ago.

use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Utc};
use koine_protocol::reserve::{QuotaPause, QuotaReserve};
use koine_protocol::telemetry::{Event, PauseOutcome, field};
use koine_protocol::{AgentQuota, QuotaWindow};
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::app::telemetry::Telemetry;
use crate::ports::{BusPort, PauseMarker, ReserveSource};

/// Points above the reserve where the brake starts: what a turn already
/// running may still spend.
pub const DEFAULT_MARGIN: f64 = 0.02;
/// Codex reports every minute: a reading older than this is stale.
pub const CODEX_MAX_AGE: Duration = Duration::minutes(5);
/// Antigravity reports when it repaints its status line.
pub const ANTIGRAVITY_MAX_AGE: Duration = Duration::minutes(10);

/// Settings of the brake that do not come from koined.
#[derive(Debug, Clone, Copy)]
pub struct GateSettings {
    /// Fraction added to each window's reserve.
    pub margin: f64,
    /// Oldest reading that can resume.
    pub max_age: Duration,
}

#[derive(Debug)]
struct State {
    reserve: QuotaReserve,
    last: Option<AgentQuota>,
    pause: Option<QuotaPause>,
}

/// Decides whether the bridge may start turns. Cheap to clone.
#[derive(Clone)]
pub struct QuotaGate {
    settings: GateSettings,
    state: Arc<Mutex<State>>,
    changes: Arc<watch::Sender<Option<QuotaPause>>>,
    telemetry: Telemetry,
}

impl QuotaGate {
    /// A gate with `reserve` until koined says otherwise.
    pub fn new(reserve: QuotaReserve, settings: GateSettings) -> Self {
        Self {
            settings,
            state: Arc::new(Mutex::new(State {
                reserve,
                last: None,
                pause: None,
            })),
            changes: Arc::new(watch::channel(None).0),
            telemetry: Telemetry::disabled(),
        }
    }

    /// Reports pauses and resumes to `telemetry`.
    #[must_use]
    pub fn with_telemetry(mut self, telemetry: Telemetry) -> Self {
        self.telemetry = telemetry;
        self
    }

    /// The current pause, if any.
    pub fn pause(&self) -> Option<QuotaPause> {
        self.lock().pause.clone()
    }

    /// Follows the pause as it starts, changes and ends.
    pub fn subscribe(&self) -> watch::Receiver<Option<QuotaPause>> {
        self.changes.subscribe()
    }

    /// The reserve in force.
    pub fn reserve(&self) -> QuotaReserve {
        self.lock().reserve
    }

    /// Takes a reading from the client. An older one than the last is
    /// ignored.
    pub fn observe(&self, quota: &AgentQuota, now: DateTime<Utc>) {
        let mut state = self.lock();
        if state
            .last
            .as_ref()
            .is_some_and(|last| quota.measured_at < last.measured_at)
        {
            return;
        }
        state.last = Some(quota.clone());
        self.decide(&mut state, now);
    }

    /// Applies a reserve from koined to the last reading.
    pub fn set_reserve(&self, reserve: QuotaReserve, now: DateTime<Utc>) {
        let mut state = self.lock();
        if state.reserve == reserve {
            return;
        }
        state.reserve = reserve;
        self.decide(&mut state, now);
    }

    /// What the agent sees in `session_status`: its quota, the reserve and
    /// the pause.
    pub fn status(&self, now: DateTime<Utc>) -> Value {
        let state = self.lock();
        let fresh = state
            .last
            .as_ref()
            .map(|q| !q.is_stale(now, self.settings.max_age));
        json!({
            "reading": state.last,
            "fresh": fresh,
            "reserve": state.reserve,
            "margin": self.settings.margin,
            "paused": state.pause,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("quota gate")
    }

    fn threshold(&self, reserve: &QuotaReserve, window: &QuotaWindow) -> f64 {
        (reserve.for_window(window) + self.settings.margin).min(1.0)
    }

    fn decide(&self, state: &mut State, now: DateTime<Utc>) {
        let Some(quota) = &state.last else { return };
        let stale = quota.is_stale(now, self.settings.max_age);
        let low: Vec<(&QuotaWindow, f64)> = quota
            .windows
            .iter()
            .filter(|w| !w.disabled)
            .filter(|w| !(stale && w.resets_at.is_some_and(|r| r <= now)))
            .map(|w| (w, self.threshold(&state.reserve, w)))
            .filter(|(w, threshold)| w.remaining < *threshold)
            .collect();
        if let Some((first, threshold)) = low.first() {
            let until = low
                .iter()
                .map(|(w, _)| w.resets_at)
                .collect::<Option<Vec<_>>>()
                .and_then(|resets| resets.into_iter().max());
            let windows: Vec<String> = low.iter().map(|(w, _)| w.id.clone()).collect();
            match &mut state.pause {
                Some(pause) => {
                    pause.until = until;
                    pause.windows = windows;
                }
                None => {
                    self.record(PauseOutcome::Paused, first, *threshold, now);
                    state.pause = Some(QuotaPause {
                        since: now,
                        until,
                        windows,
                    });
                }
            }
        } else if !stale && let Some(pause) = state.pause.take() {
            let window = pause
                .windows
                .iter()
                .find_map(|id| quota.windows.iter().find(|w| &w.id == id))
                .or_else(|| quota.windows.first());
            if let Some(window) = window {
                let threshold = self.threshold(&state.reserve, window);
                self.record(PauseOutcome::Resumed, window, threshold, now);
            }
        }
        let pause = state.pause.clone();
        self.changes.send_if_modified(|current| {
            let changed = *current != pause;
            *current = pause;
            changed
        });
    }

    fn record(
        &self,
        outcome: PauseOutcome,
        window: &QuotaWindow,
        threshold: f64,
        at: DateTime<Utc>,
    ) {
        tracing::info!(
            ?outcome,
            window = %window.id,
            remaining = window.remaining,
            threshold,
            "quota reserve"
        );
        self.telemetry.record(Event::Pause {
            at,
            outcome,
            window: field(&window.id),
            remaining: window.remaining,
            threshold,
        });
    }
}

/// How often the bridge asks koined for the reserves.
pub const RESERVE_REFRESH: std::time::Duration = std::time::Duration::from_secs(300);

/// Keeps `gate`'s reserve in step with koined's for `client`: now and every
/// `every`. While koined does not answer, the last reserve stays.
pub async fn follow_reserves(
    gate: QuotaGate,
    source: Arc<dyn ReserveSource>,
    client: String,
    every: std::time::Duration,
) {
    loop {
        match source.fetch().await {
            Ok(reserves) => gate.set_reserve(reserves.get(&client), Utc::now()),
            Err(e) => tracing::debug!("quota reserves not refreshed: {e:#}"),
        }
        tokio::time::sleep(every).await;
    }
}

/// Publishes each change of the pause on the card and marks it for the
/// client's tool hooks, rewriting the mark every `refresh` while paused.
pub async fn publish_pauses(
    gate: QuotaGate,
    bus: Arc<dyn BusPort>,
    marker: Option<Arc<dyn PauseMarker>>,
    refresh: std::time::Duration,
) {
    let mark = |pause: Option<&QuotaPause>| {
        if let Some(marker) = &marker
            && let Err(e) = marker.mark(pause)
        {
            tracing::warn!("could not mark the quota pause for the tool hooks: {e:#}");
        }
    };
    let mut rx = gate.subscribe();
    let mut current = rx.borrow_and_update().clone();
    mark(current.as_ref());
    loop {
        tokio::select! {
            changed = rx.changed() => {
                if changed.is_err() {
                    return;
                }
                current = rx.borrow_and_update().clone();
                mark(current.as_ref());
                if let Err(e) = bus.update_pause(current.clone()).await {
                    tracing::warn!("could not publish the quota pause on the card: {e:#}");
                }
            }
            () = tokio::time::sleep(refresh), if current.is_some() => mark(current.as_ref()),
        }
    }
}

/// How the pause reads to the agent and the operator, in the host's time.
pub fn describe(pause: &QuotaPause, now: DateTime<Utc>) -> String {
    let windows = pause.windows.join(", ");
    match pause.until {
        Some(until) => format!(
            "paused for quota until {}: {windows} below the reserve",
            local_time(until, now)
        ),
        None => format!("paused for quota: {windows} below the reserve"),
    }
}

/// Why a tool hook refuses a tool while the agent is paused.
pub fn tool_refusal(pause: &QuotaPause, now: DateTime<Utc>) -> String {
    format!(
        "koine: {}, kept for the user. Tools are refused until then: stop here, \
         and say where you left the work if someone is waiting for it.",
        describe(pause, now)
    )
}

/// `HH:MM` in the host's time zone, with the day when it is not today.
pub fn local_time(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let at = at.with_timezone(&chrono::Local);
    if at.date_naive() == now.with_timezone(&chrono::Local).date_naive() {
        at.format("%H:%M").to_string()
    } else {
        at.format("%a %d %b %H:%M").to_string()
    }
}

#[cfg(test)]
mod tests;
