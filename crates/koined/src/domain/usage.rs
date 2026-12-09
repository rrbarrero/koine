//! What agents spend and where they stall, worked out from the operational
//! events of a time window: quota spent per turn, time paused, failed
//! deliveries and the messages agents send each other. Pure: the rows come
//! from storage already filtered and ordered by time.
//!
//! Quota spend comes from readings, not from turns: the clients report how
//! much of each window is left, and the bridge reports when it starts a
//! turn. The drop between two readings is grouped into episodes (readings
//! that keep dropping, one after another), and an episode's drop is divided
//! among the turns koine started in it. An episode without turns is direct
//! use of the client. Agents on the same client account share its quota, so
//! their readings and turns are taken together.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Duration, Timelike, Utc};
use koine_protocol::AgentIdentity;
use serde::Serialize;

use crate::domain::telemetry::Failures;

/// Readings further apart than this tell nothing about what happened in
/// between (the bridge was down): the episode ends.
pub const MAX_GAP: Duration = Duration::minutes(15);

/// Smallest drop between two readings that counts as spend (0.1 points).
pub const MIN_DROP: f64 = 0.001;

/// Shift in a window's reset time that means a new period.
pub const RESET_TOLERANCE: Duration = Duration::seconds(60);

/// One quota window as a bridge read it.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    /// Whose bridge.
    pub agent: AgentIdentity,
    /// When.
    pub at: DateTime<Utc>,
    /// Window id.
    pub window: String,
    /// Remaining fraction.
    pub remaining: f64,
    /// When the window resets.
    pub resets_at: Option<DateTime<Utc>>,
    /// Key of the client account, when the bridge reports it.
    pub account: Option<String>,
}

/// What the turn budget did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnKind {
    /// A turn started.
    Taken,
    /// A turn that did not start went back.
    Refunded,
    /// A turn was refused (reported at most once a minute or so).
    Refused,
}

/// A turn event.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnRow {
    /// Whose.
    pub agent: AgentIdentity,
    /// When.
    pub at: DateTime<Utc>,
    /// What happened.
    pub kind: TurnKind,
}

/// A quota pause starting or ending.
#[derive(Debug, Clone, PartialEq)]
pub struct PauseRow {
    /// Whose.
    pub agent: AgentIdentity,
    /// When.
    pub at: DateTime<Utc>,
    /// Paused (else resumed).
    pub paused: bool,
    /// The window that decided.
    pub window: String,
    /// Its remaining fraction then.
    pub remaining: f64,
    /// Reserve plus margin.
    pub threshold: f64,
}

/// A push into the client.
#[derive(Debug, Clone, PartialEq)]
pub struct DeliveryRow {
    /// Whose bridge.
    pub agent: AgentIdentity,
    /// When it ended.
    pub at: DateTime<Utc>,
    /// Failure class, `None` when it reached the client.
    pub failure: Option<String>,
    /// How long it took.
    pub latency_ms: u64,
    /// Whether a session was bound.
    pub bound: bool,
}

/// A bridge starting or stopping.
#[derive(Debug, Clone, PartialEq)]
pub struct LifeRow {
    /// Whose.
    pub agent: AgentIdentity,
    /// When.
    pub at: DateTime<Utc>,
    /// `None` for a start; for a stop, whether it was clean.
    pub stop_clean: Option<bool>,
}

/// Publishes from one agent to one destination, counted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Pair {
    /// Sender.
    pub from: AgentIdentity,
    /// Recipient in the sender's namespace, or `None` for the broadcast topic.
    pub to: Option<AgentIdentity>,
    /// Let through.
    pub allowed: u64,
    /// Refused by the storm guard.
    pub denied: u64,
}

/// The events of a window, as storage gives them (each list oldest first).
#[derive(Debug, Clone, Default)]
pub struct Rows {
    /// Quota readings.
    pub readings: Vec<Reading>,
    /// Turn events.
    pub turns: Vec<TurnRow>,
    /// Pause events, plus each agent's last one before the window.
    pub pauses: Vec<PauseRow>,
    /// Deliveries.
    pub deliveries: Vec<DeliveryRow>,
    /// Starts and stops.
    pub life: Vec<LifeRow>,
    /// Publishes by sender and recipient.
    pub pairs: Vec<Pair>,
    /// Events each agent's bridge lost.
    pub lost: HashMap<AgentIdentity, u64>,
}

/// Whose quota a series of readings is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaOwner {
    /// A client account, by its key: every agent on it shares the quota.
    Account(String),
    /// One agent whose bridge does not say which account it uses.
    Agent(AgentIdentity),
}

/// Spend in percentage points of a window, and in how many episodes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct Spend {
    /// Episodes.
    pub episodes: u64,
    /// Points of the window spent in them (`0.05` = 5 points).
    pub spent: f64,
}

/// Distribution of a value.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Spread {
    /// How many samples.
    pub samples: u64,
    /// Median.
    pub p50: f64,
    /// 90th percentile.
    pub p90: f64,
    /// Largest.
    pub max: f64,
}

impl Spread {
    /// The spread of `values`, `None` if there are none.
    pub fn of(mut values: Vec<f64>) -> Option<Self> {
        if values.is_empty() {
            return None;
        }
        values.sort_by(f64::total_cmp);
        let rank = |p: f64| {
            let i = (p * values.len() as f64).ceil() as usize;
            values[i.clamp(1, values.len()) - 1]
        };
        Some(Self {
            samples: values.len() as u64,
            p50: rank(0.5),
            p90: rank(0.9),
            max: values[values.len() - 1],
        })
    }
}

/// How one quota window of one account (or agent) was spent.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QuotaUse {
    /// Whose quota.
    pub owner: QuotaOwner,
    /// The agents that read it.
    pub agents: Vec<AgentIdentity>,
    /// Window id.
    pub window: String,
    /// Readings in the window.
    pub readings: u64,
    /// Turns koine started on these agents (refunds taken off).
    pub turns: u64,
    /// Spend in episodes with turns koine started.
    pub koine: Spend,
    /// Spend in episodes without them: the client used directly.
    pub direct: Spend,
    /// Points per turn: each koine episode's spend over its turns.
    pub per_turn: Option<Spread>,
}

/// How a quota pause went.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PauseUse {
    /// Whose.
    pub agent: AgentIdentity,
    /// When it started (maybe before the window).
    pub at: DateTime<Utc>,
    /// The window that paused the agent.
    pub window: String,
    /// Reserve plus margin.
    pub threshold: f64,
    /// Remaining when it paused.
    pub remaining: f64,
    /// Lowest remaining read while paused.
    pub lowest: f64,
    /// What turns already running spent after the pause: `remaining - lowest`.
    pub spent_after: f64,
    /// When it ended, if it did.
    pub ended_at: Option<DateTime<Utc>>,
    /// How it ended: `resumed` or `stopped` (the bridge stopped or started
    /// again), or `None` while it goes on.
    pub ended: Option<&'static str>,
    /// Seconds paused within the window.
    pub paused_secs: i64,
}

/// What one agent did in the window.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct AgentUse {
    /// The agent.
    pub agent: Option<AgentIdentity>,
    /// Turns started.
    pub turns_taken: u64,
    /// Turns given back because the push did not start one.
    pub turns_refunded: u64,
    /// Refusals reported by the turn budget.
    pub turns_refused: u64,
    /// Quota pauses that started in the window.
    pub pauses: u64,
    /// Seconds paused for quota within the window.
    pub paused_secs: i64,
    /// Pushes that reached the client.
    pub delivered: u64,
    /// Pushes that failed, by class.
    pub failed: Failures,
    /// Latency of the pushes that reached the client, in milliseconds.
    pub latency_ms: Option<Spread>,
    /// Pushes made with no session bound.
    pub unbound: u64,
    /// Most failed pushes in a row.
    pub longest_failure_run: u64,
    /// Stops that were not clean.
    pub unclean_stops: u64,
    /// Events the bridge could not send.
    pub lost: u64,
    /// Messages it published that went through.
    pub sent: u64,
    /// Messages it published that the storm guard refused.
    pub denied: u64,
    /// Messages published to it.
    pub received: u64,
}

/// Everything worked out for a window.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Usage {
    /// Quota spend by account (or agent) and window.
    pub quota: Vec<QuotaUse>,
    /// Pauses in force at some point in the window.
    pub pauses: Vec<PauseUse>,
    /// Per agent.
    pub agents: Vec<AgentUse>,
    /// Messages by sender and recipient, most first.
    pub pairs: Vec<Pair>,
    /// Failed pushes by hour of the day, UTC.
    pub failures_by_hour: [u64; 24],
}

/// Works out the usage of the window from `since` to `until` (now) from
/// `rows`.
pub fn usage(rows: &Rows, since: DateTime<Utc>, until: DateTime<Utc>) -> Usage {
    let mut agents: BTreeMap<AgentIdentity, AgentUse> = BTreeMap::new();
    fn entry<'a>(
        agents: &'a mut BTreeMap<AgentIdentity, AgentUse>,
        id: &AgentIdentity,
    ) -> &'a mut AgentUse {
        agents.entry(id.clone()).or_insert_with(|| AgentUse {
            agent: Some(id.clone()),
            ..AgentUse::default()
        })
    }

    for t in &rows.turns {
        let a = entry(&mut agents, &t.agent);
        match t.kind {
            TurnKind::Taken => a.turns_taken += 1,
            TurnKind::Refunded => a.turns_refunded += 1,
            TurnKind::Refused => a.turns_refused += 1,
        }
    }

    let mut failures_by_hour = [0u64; 24];
    let mut latencies: HashMap<AgentIdentity, Vec<f64>> = HashMap::new();
    let mut runs: HashMap<AgentIdentity, u64> = HashMap::new();
    for d in &rows.deliveries {
        let a = entry(&mut agents, &d.agent);
        if !d.bound {
            a.unbound += 1;
        }
        let run = runs.entry(d.agent.clone()).or_default();
        match d.failure.as_deref() {
            None => {
                a.delivered += 1;
                *run = 0;
                latencies
                    .entry(d.agent.clone())
                    .or_default()
                    .push(d.latency_ms as f64);
            }
            Some(class) => {
                match class {
                    "transient" => a.failed.transient += 1,
                    "permanent" => a.failed.permanent += 1,
                    "rejected" => a.failed.rejected += 1,
                    _ => a.failed.timeout += 1,
                }
                *run += 1;
                a.longest_failure_run = a.longest_failure_run.max(*run);
                failures_by_hour[d.at.hour() as usize] += 1;
            }
        }
    }
    for (id, values) in latencies {
        entry(&mut agents, &id).latency_ms = Spread::of(values);
    }

    for l in &rows.life {
        if l.stop_clean == Some(false) {
            entry(&mut agents, &l.agent).unclean_stops += 1;
        }
    }
    for (id, lost) in &rows.lost {
        entry(&mut agents, id).lost += lost;
    }
    for p in &rows.pairs {
        let a = entry(&mut agents, &p.from);
        a.sent += p.allowed;
        a.denied += p.denied;
        if let Some(to) = &p.to {
            entry(&mut agents, to).received += p.allowed;
        }
    }

    let pauses = pauses(rows, since, until);
    for p in &pauses {
        let a = entry(&mut agents, &p.agent);
        a.paused_secs += p.paused_secs;
        if p.at >= since {
            a.pauses += 1;
        }
    }

    let mut pairs = rows.pairs.clone();
    pairs.sort_by(|a, b| {
        (b.allowed + b.denied)
            .cmp(&(a.allowed + a.denied))
            .then_with(|| a.from.cmp(&b.from))
            .then_with(|| a.to.cmp(&b.to))
    });

    Usage {
        quota: quota(rows),
        pauses,
        agents: agents.into_values().collect(),
        pairs,
        failures_by_hour,
    }
}

/// Spend by account (or agent) and window.
fn quota(rows: &Rows) -> Vec<QuotaUse> {
    let owner = |r: &Reading| match &r.account {
        Some(account) => QuotaOwner::Account(account.clone()),
        None => QuotaOwner::Agent(r.agent.clone()),
    };
    let mut series: BTreeMap<(QuotaOwner, String), Vec<&Reading>> = BTreeMap::new();
    let mut members: BTreeMap<QuotaOwner, Vec<AgentIdentity>> = BTreeMap::new();
    for r in &rows.readings {
        let o = owner(r);
        let m = members.entry(o.clone()).or_default();
        if !m.contains(&r.agent) {
            m.push(r.agent.clone());
        }
        series.entry((o, r.window.clone())).or_default().push(r);
    }
    // Turns by agent, oldest first: +1 taken, -1 refunded.
    let mut turns: HashMap<&AgentIdentity, Vec<(DateTime<Utc>, i64)>> = HashMap::new();
    for t in &rows.turns {
        let step = match t.kind {
            TurnKind::Taken => 1,
            TurnKind::Refunded => -1,
            TurnKind::Refused => continue,
        };
        turns.entry(&t.agent).or_default().push((t.at, step));
    }
    let mut out = Vec::new();
    for ((owner, window), readings) in series {
        let mut agents = members.get(&owner).cloned().unwrap_or_default();
        agents.sort();
        let mut owner_turns: Vec<(DateTime<Utc>, i64)> = agents
            .iter()
            .flat_map(|a| turns.get(a).into_iter().flatten().copied())
            .collect();
        owner_turns.sort_by_key(|(at, _)| *at);
        let turns_in = |from: DateTime<Utc>, to: DateTime<Utc>| -> u64 {
            let n: i64 = owner_turns
                .iter()
                .filter(|(at, _)| *at > from && *at <= to)
                .map(|(_, step)| step)
                .sum();
            u64::try_from(n).unwrap_or(0)
        };
        let all_turns: i64 = owner_turns.iter().map(|(_, step)| step).sum();
        let mut koine = Spend::default();
        let mut direct = Spend::default();
        let mut per_turn = Vec::new();
        for episode in episodes(&readings) {
            let n = turns_in(episode.from, episode.to);
            if n > 0 {
                koine.episodes += 1;
                koine.spent += episode.spent;
                per_turn.push(episode.spent / n as f64);
            } else {
                direct.episodes += 1;
                direct.spent += episode.spent;
            }
        }
        out.push(QuotaUse {
            owner,
            agents,
            window,
            readings: readings.len() as u64,
            turns: u64::try_from(all_turns).unwrap_or(0),
            koine,
            direct,
            per_turn: Spread::of(per_turn),
        });
    }
    out
}

/// Readings that kept dropping, one after another.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Episode {
    /// Turns after this count: the start of the reading interval before the
    /// first drop, when that interval was quiet (a turn may start some time
    /// before its first reading shows it).
    from: DateTime<Utc>,
    /// The last reading.
    to: DateTime<Utc>,
    /// Points dropped.
    spent: f64,
}

/// The episodes of one window's readings, oldest first.
fn episodes(readings: &[&Reading]) -> Vec<Episode> {
    let mut out = Vec::new();
    let mut current: Option<Episode> = None;
    // Start of the last quiet interval that ended where the next drop starts.
    let mut quiet_from: Option<DateTime<Utc>> = None;
    for pair in readings.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let broken = b.at - a.at > MAX_GAP
            || a.resets_at.is_some_and(|reset| b.at >= reset)
            || match (a.resets_at, b.resets_at) {
                (Some(x), Some(y)) => (x - y).abs() > RESET_TOLERANCE,
                (Some(_), None) => true,
                _ => false,
            };
        let drop = a.remaining - b.remaining;
        if broken || drop < MIN_DROP {
            out.extend(current.take());
            quiet_from = (!broken).then_some(a.at);
            continue;
        }
        match &mut current {
            Some(e) => {
                e.to = b.at;
                e.spent += drop;
            }
            None => {
                current = Some(Episode {
                    from: quiet_from.unwrap_or(a.at),
                    to: b.at,
                    spent: drop,
                });
            }
        }
        quiet_from = None;
    }
    out.extend(current);
    out
}

/// Pauses in force at some point in `[since, until)`. A pause lasts until
/// the agent resumes or its bridge stops or starts again; a second pause
/// while paused (another window) is the same pause.
fn pauses(rows: &Rows, since: DateTime<Utc>, until: DateTime<Utc>) -> Vec<PauseUse> {
    enum Mark<'a> {
        Pause(&'a PauseRow),
        Life,
    }
    let mut marks: BTreeMap<&AgentIdentity, Vec<(DateTime<Utc>, Mark<'_>)>> = BTreeMap::new();
    for p in &rows.pauses {
        marks
            .entry(&p.agent)
            .or_default()
            .push((p.at, Mark::Pause(p)));
    }
    for l in &rows.life {
        marks.entry(&l.agent).or_default().push((l.at, Mark::Life));
    }
    // When and how each pause ended, if it did.
    type End = Option<(DateTime<Utc>, &'static str)>;
    let mut spans: Vec<(&PauseRow, End)> = Vec::new();
    for m in marks.values_mut() {
        m.sort_by_key(|(at, _)| *at);
        let mut open: Option<&PauseRow> = None;
        for (at, mark) in m.iter() {
            match mark {
                Mark::Pause(p) if p.paused => {
                    open.get_or_insert(p);
                }
                Mark::Pause(_) => {
                    if let Some(p) = open.take() {
                        spans.push((p, Some((*at, "resumed"))));
                    }
                }
                Mark::Life => {
                    if let Some(p) = open.take() {
                        spans.push((p, Some((*at, "stopped"))));
                    }
                }
            }
        }
        if let Some(p) = open {
            spans.push((p, None));
        }
    }
    let mut out = Vec::new();
    for (p, end) in spans {
        let end = end.filter(|(at, _)| *at < until);
        let stop = end.map_or(until, |(at, _)| at);
        if stop < since || p.at >= until {
            continue;
        }
        let lowest = rows
            .readings
            .iter()
            .filter(|r| r.agent == p.agent && r.window == p.window)
            .filter(|r| r.at >= p.at && r.at <= stop)
            .map(|r| r.remaining)
            .fold(p.remaining, f64::min);
        out.push(PauseUse {
            agent: p.agent.clone(),
            at: p.at,
            window: p.window.clone(),
            threshold: p.threshold,
            remaining: p.remaining,
            lowest,
            spent_after: (p.remaining - lowest).max(0.0),
            ended_at: end.map(|(at, _)| at),
            ended: end.map(|(_, how)| how),
            paused_secs: (stop - p.at.max(since)).num_seconds().max(0),
        });
    }
    out.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.agent.cmp(&b.agent)));
    out
}

#[cfg(test)]
mod tests;
