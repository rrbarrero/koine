//! The quota reserve brake. While any quota window of the client is below
//! its reserve plus a margin, the bridge starts no turns for incoming
//! messages: they wait in the inbox, as over the turn budget. The
//! operator's messages always go through.
//!
//! Rules:
//! - Any window below its threshold pauses, from a fresh or a stale reading.
//!   Disabled windows and those of models the client is not using do not
//!   count.
//!   A stale reading's window whose reset time has passed is ignored: its
//!   value is no longer true.
//! - Only a fresh reading with every window above its threshold resumes. A
//!   reading is fresh when it was measured at most `max_age` ago.
//! - An administrator may let the agent ignore the reserve until a given
//!   time: meanwhile there is no pause, for turns, hooks or the card.

use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Utc};
use koine_protocol::reserve::{QuotaPause, QuotaReserve};
use koine_protocol::telemetry::{Event, OverrideOutcome, PauseOutcome, field};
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
    /// The pause the readings call for, overridden or not.
    pause: Option<QuotaPause>,
    /// Until when an administrator lets the agent ignore the reserve.
    ignore_until: Option<DateTime<Utc>>,
}

impl State {
    /// The pause in force at `now`: none while the reserve is ignored.
    fn effective(&self, now: DateTime<Utc>) -> Option<QuotaPause> {
        if self.ignore_until.is_some_and(|until| now < until) {
            None
        } else {
            self.pause.clone()
        }
    }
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
                ignore_until: None,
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

    /// The pause in force, if any.
    pub fn pause(&self) -> Option<QuotaPause> {
        self.pause_at(Utc::now())
    }

    /// The pause in force at `now`.
    pub fn pause_at(&self, now: DateTime<Utc>) -> Option<QuotaPause> {
        self.lock().effective(now)
    }

    /// Whether the bridge should ask koined often: paused (an override may
    /// come) or overridden (it may be withdrawn).
    pub fn watching(&self, now: DateTime<Utc>) -> bool {
        let state = self.lock();
        state.pause.is_some() || state.ignore_until.is_some_and(|u| now < u)
    }

    /// Applies koined's word on ignoring the reserve: until when, or not.
    pub fn set_ignore_until(&self, until: Option<DateTime<Utc>>, now: DateTime<Utc>) {
        let mut state = self.lock();
        let until = until.filter(|u| now < *u);
        if state.ignore_until == until {
            return;
        }
        let was_active = state.ignore_until.is_some_and(|u| now < u);
        state.ignore_until = until;
        match until {
            Some(_) => self.record_override(OverrideOutcome::Applied, until, now),
            None if was_active => self.record_override(OverrideOutcome::Withdrawn, None, now),
            None => {}
        }
        self.publish(&state, now);
    }

    /// Ends an override whose time ran out.
    pub fn tick(&self, now: DateTime<Utc>) {
        let mut state = self.lock();
        if state.ignore_until.is_some_and(|u| now >= u) {
            state.ignore_until = None;
            self.record_override(OverrideOutcome::Expired, None, now);
            self.publish(&state, now);
        }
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
            "paused": state.effective(now),
            "ignoring_reserve_until": state.ignore_until.filter(|u| now < *u),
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
            .filter(|w| !w.disabled && !w.other_model)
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
            // The window that let it resume: one that paused it, or, after a
            // switch of model, one of the model in use.
            let counts = |w: &&QuotaWindow| !w.disabled && !w.other_model;
            let window = pause
                .windows
                .iter()
                .find_map(|id| quota.windows.iter().filter(counts).find(|w| &w.id == id))
                .or_else(|| quota.windows.iter().find(counts))
                .or_else(|| quota.windows.first());
            if let Some(window) = window {
                let threshold = self.threshold(&state.reserve, window);
                self.record(PauseOutcome::Resumed, window, threshold, now);
            }
        }
        self.publish(state, now);
    }

    /// Tells the subscribers the pause in force, if it changed.
    fn publish(&self, state: &State, now: DateTime<Utc>) {
        let pause = state.effective(now);
        self.changes.send_if_modified(|current| {
            let changed = *current != pause;
            *current = pause;
            changed
        });
    }

    fn record_override(
        &self,
        outcome: OverrideOutcome,
        until: Option<DateTime<Utc>>,
        at: DateTime<Utc>,
    ) {
        tracing::info!(?outcome, ?until, "quota reserve override");
        self.telemetry
            .record(Event::Override { at, outcome, until });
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
/// How often while paused or overridden, so an override, or its end, takes
/// effect soon.
pub const RESERVE_REFRESH_WATCHING: std::time::Duration = std::time::Duration::from_secs(30);

/// Keeps `gate` in step with koined for `client`: the reserve and the
/// agent's override, asked every `every`, or every `watching` while paused
/// or overridden. While koined does not answer, the last answer stays; an
/// override still ends at its time.
pub async fn follow_reserves(
    gate: QuotaGate,
    source: Arc<dyn ReserveSource>,
    client: String,
    every: std::time::Duration,
    watching: std::time::Duration,
) {
    loop {
        match source.fetch().await {
            Ok(reserves) => {
                let now = Utc::now();
                gate.set_reserve(reserves.get(&client), now);
                gate.set_ignore_until(reserves.ignore_until, now);
            }
            Err(e) => tracing::debug!("quota reserves not refreshed: {e:#}"),
        }
        gate.tick(Utc::now());
        let wait = if gate.watching(Utc::now()) {
            watching
        } else {
            every
        };
        tokio::time::sleep(wait).await;
    }
}

/// Publishes each change of the pause on the card and marks it for the
/// client's tool hooks, rewriting the mark every `refresh` while paused.
pub async fn publish_pauses(
    gate: QuotaGate,
    bus: Arc<dyn BusPort>,
    marker: Option<Arc<dyn PauseMarker>>,
    refresh: std::time::Duration,
    tasks: Option<Arc<dyn crate::ports::TaskApi>>,
) {
    let mark = |pause: Option<&QuotaPause>, subtask: Option<&str>| {
        if let Some(marker) = &marker
            && let Err(e) = marker.mark(pause, subtask)
        {
            tracing::warn!("could not mark the quota pause for the tool hooks: {e:#}");
        }
    };
    // The pause is marked and published at once. The subtask, which needs
    // koined, is looked up in the background (again at every refresh), so
    // koined never delays a pause or a resume; an answer that arrives after
    // the resume is dropped. On no answer the last subtask stays.
    type Lookup = tokio::task::JoinHandle<Result<Option<String>, ()>>;
    let start = || -> Lookup {
        let tasks = tasks.clone();
        tokio::spawn(async move { my_subtask(tasks.as_deref()).await })
    };
    let mut rx = gate.subscribe();
    let mut current = rx.borrow_and_update().clone();
    let mut subtask: Option<String> = None;
    let mut lookup: Option<Lookup> = None;
    mark(current.as_ref(), None);
    if current.is_some() {
        lookup = Some(start());
    }
    loop {
        tokio::select! {
            biased;
            changed = rx.changed() => {
                if changed.is_err() {
                    return;
                }
                current = rx.borrow_and_update().clone();
                if current.is_none() {
                    subtask = None;
                    if let Some(l) = lookup.take() {
                        l.abort();
                    }
                }
                mark(current.as_ref(), subtask.as_deref());
                if let Err(e) = bus.update_pause(current.clone()).await {
                    tracing::warn!("could not publish the quota pause on the card: {e:#}");
                }
                if current.is_some() && lookup.is_none() {
                    lookup = Some(start());
                }
            }
            found = async { lookup.as_mut().expect("guarded").await }, if lookup.is_some() => {
                lookup = None;
                if let Ok(Ok(found)) = found {
                    subtask = found;
                }
                if current.is_some() {
                    mark(current.as_ref(), subtask.as_deref());
                }
            }
            () = tokio::time::sleep(refresh), if current.is_some() => {
                mark(current.as_ref(), subtask.as_deref());
                if lookup.is_none() {
                    lookup = Some(start());
                }
            }
        }
    }
}

/// The group subtask the agent holds, as koined lists it (`None` without
/// one); `Err` without koined or when it does not answer in a few seconds.
async fn my_subtask(tasks: Option<&dyn crate::ports::TaskApi>) -> Result<Option<String>, ()> {
    let tasks = tasks.ok_or(())?;
    let listed = tokio::time::timeout(std::time::Duration::from_secs(5), tasks.get(&["tasks"]))
        .await
        .map_err(drop)?
        .map_err(drop)?;
    Ok(listed["tasks"].as_array().and_then(|all| {
        all.iter()
            .find_map(|t| t["your_subtask"].as_str().map(str::to_owned))
    }))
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

/// Why a tool hook refuses a tool while the agent is paused, naming the
/// group subtask it holds, if any.
pub fn tool_refusal(pause: &QuotaPause, subtask: Option<&str>, now: DateTime<Utc>) -> String {
    match subtask {
        Some(id) => format!(
            "koine: {}, kept for the user. Tools are refused until then, except koine's own. \
             Subtask {id} is paused with you: record where you left it with report_progress \
             (say what is not committed: it cannot travel), or give it back with \
             hand_off_subtask so the coordinator can pass it on. Then stop here.",
            describe(pause, now)
        ),
        None => format!(
            "koine: {}, kept for the user. Tools are refused until then: stop here, \
             and say where you left the work if someone is waiting for it.",
            describe(pause, now)
        ),
    }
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
