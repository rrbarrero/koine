//! The sessions the operator opens most from the panel, to open them again
//! in one tap, named by the agent last seen in each.

use std::collections::HashMap;

use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};

use super::Operator;
use super::launch::is_launcher;
use crate::ports::{SessionLaunch, SessionSpot, StoreError};

/// How long launches are kept, and counted.
pub const KEEP_DAYS: i64 = 90;
/// An opening counts half after this many days.
pub const HALF_LIFE_DAYS: f64 = 14.0;
/// Most rows the list has.
pub const MAX_SPOTS: usize = 6;
/// Under this much history, the list says since when it counts.
const YOUNG: Duration = Duration::days(14);

/// What the operator changes about one row.
#[derive(Debug, serde::Deserialize)]
pub struct SpotChange {
    /// The launcher's identity.
    pub launcher: String,
    /// Client.
    pub client: String,
    /// Project folder.
    pub project: String,
    /// Pin it to the top, or not.
    #[serde(default)]
    pub pinned: Option<bool>,
    /// Take it off the list until it is opened again.
    #[serde(default)]
    pub hidden: Option<bool>,
}

type Key = (String, String, String);

/// What the launches say of one session.
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    /// Each opening counts 0.5^(days/14).
    pub score: f64,
    /// How many times.
    pub opened: usize,
    /// The last time.
    pub last: DateTime<Utc>,
    /// Its machine, as last known.
    pub host: String,
}

/// The rows in order at `now`: pinned first, in the order they were
/// pinned, then by score; those taken off left out until opened again
/// after; at most [`MAX_SPOTS`].
pub fn rank(
    launches: &[SessionLaunch],
    spots: Vec<SessionSpot>,
    now: DateTime<Utc>,
) -> Vec<(Key, Seen, SessionSpot)> {
    let mut spots: HashMap<Key, SessionSpot> = spots
        .into_iter()
        .map(|s| (key(&s.launcher, &s.client, &s.project), s))
        .collect();
    let mut seen: HashMap<Key, Seen> = HashMap::new();
    for l in launches {
        let age = (now - l.at).num_seconds().max(0) as f64 / 86_400.0;
        let e = seen
            .entry(key(&l.launcher, &l.client, &l.project))
            .or_insert(Seen {
                score: 0.0,
                opened: 0,
                last: l.at,
                host: String::new(),
            });
        e.score += 0.5_f64.powf(age / HALF_LIFE_DAYS);
        e.opened += 1;
        e.last = e.last.max(l.at);
        if !l.host.is_empty() {
            e.host.clone_from(&l.host);
        }
    }
    let mut rows: Vec<(Key, Seen, SessionSpot)> = seen
        .into_iter()
        .filter_map(|(k, s)| {
            let spot = spots.remove(&k).unwrap_or_else(|| SessionSpot {
                launcher: k.0.clone(),
                client: k.1.clone(),
                project: k.2.clone(),
                ..SessionSpot::default()
            });
            // Taken off: back once opened again after.
            (spot.hidden_at.is_none_or(|at| s.last > at)).then_some((k, s, spot))
        })
        .collect();
    rows.sort_by(|a, b| match (a.2.pinned_at, b.2.pinned_at) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => {
            b.1.score
                .total_cmp(&a.1.score)
                .then_with(|| b.1.last.cmp(&a.1.last))
        }
    });
    rows.truncate(MAX_SPOTS);
    rows
}

fn key(launcher: &str, client: &str, project: &str) -> Key {
    (launcher.to_owned(), client.to_owned(), project.to_owned())
}

impl Operator {
    /// Keeps a session opened from the panel.
    pub(super) fn session_launched(&self, launcher: &str, host: &str, client: &str, project: &str) {
        let now = self.clock.now();
        let launch = SessionLaunch {
            launcher: launcher.to_owned(),
            host: host.to_owned(),
            client: client.to_owned(),
            project: project.to_owned(),
            at: now,
        };
        if let Err(e) = self
            .store
            .record_session_launch(&launch, now - Duration::days(KEEP_DAYS))
        {
            tracing::warn!("could not keep the session opened: {e}");
        }
    }

    /// The sessions opened most, pinned first, then by how often, the recent
    /// ones weighing more; each named by the agent last seen there, with
    /// whether its machine is connected and whether it is open now.
    pub fn frequent_sessions(&self) -> Result<Value, StoreError> {
        let now = self.clock.now();
        let launches = self
            .store
            .session_launches(now - Duration::days(KEEP_DAYS))?;
        let rows = rank(&launches, self.store.session_spots()?, now);
        let cards = self.live.snapshot();
        let mut out = Vec::new();
        for ((launcher, client, project), s, mut spot) in rows {
            let launcher_card = cards
                .iter()
                .find(|c| c.identity().to_string() == launcher && is_launcher(c));
            let host = launcher_card
                .map(|c| c.host.clone())
                .filter(|h| !h.is_empty())
                .or_else(|| Some(s.host.clone()).filter(|h| !h.is_empty()))
                .unwrap_or_else(|| self.host_of_launcher(&launcher, &cards));
            let online = launcher_card.is_some_and(|c| c.online);
            let session = launcher_card
                .and_then(|c| c.launcher.as_ref())
                .and_then(|i| {
                    i.sessions
                        .iter()
                        .find(|x| x.client == client && x.project == project)
                })
                .filter(|_| online);
            // The agent last seen at that machine, client and folder.
            let here = cards
                .iter()
                .filter(|c| {
                    !host.is_empty()
                        && c.host == host
                        && c.kind.as_str() == client
                        && c.cwd == project
                })
                .max_by_key(|c| c.since);
            if let Some(card) = here {
                let agent = card.identity().to_string();
                let alias = card.alias.as_ref().map(ToString::to_string);
                if spot.agent.as_ref() != Some(&agent) || spot.alias != alias {
                    spot.agent = Some(agent);
                    spot.alias = alias;
                    if let Err(e) = self.store.save_session_spot(&spot) {
                        tracing::warn!("could not keep the agent of a session: {e}");
                    }
                }
            }
            let folder = project
                .rsplit('/')
                .find(|p| !p.is_empty())
                .unwrap_or(&project)
                .to_owned();
            let name = spot
                .alias
                .clone()
                .or_else(|| {
                    spot.agent
                        .as_ref()
                        .map(|a| a.split_once(':').map_or(a.clone(), |(_, id)| id.to_owned()))
                })
                .unwrap_or(folder);
            out.push(json!({
                "launcher": launcher, "host": host, "client": client, "project": project,
                "name": name, "agent": spot.agent, "online": online,
                "session": session, "pinned": spot.pinned_at.is_some(),
                "opened": s.opened, "last_at": s.last,
            }));
        }
        let first = launches.iter().map(|l| l.at).min();
        let since = first.filter(|f| now - *f < YOUNG);
        Ok(json!({ "spots": out, "since": since, "counting": first.is_none() }))
    }

    /// The machine of a launcher not seen since koined started: that of the
    /// cards kept of other agents its machine created, else the machine's
    /// name; empty if none is known.
    fn host_of_launcher(&self, launcher: &str, cards: &[koine_protocol::AgentCard]) -> String {
        let Ok(identity) = koine_protocol::AgentIdentity::parse(launcher) else {
            return String::new();
        };
        let Ok(Some(agent)) = self.store.agent(&identity) else {
            return String::new();
        };
        let Some(machine) = agent.machine else {
            return String::new();
        };
        let prefix = format!("{machine}-");
        cards
            .iter()
            .filter(|c| {
                &c.namespace == identity.namespace()
                    && c.id.as_str().starts_with(&prefix)
                    && !c.host.is_empty()
                    && c.launcher.is_none()
            })
            .max_by_key(|c| c.since)
            .map_or_else(|| machine.to_string(), |c| c.host.clone())
    }

    /// Pins a row, takes it off the list, or puts it back.
    pub fn change_session_spot(&self, change: &SpotChange) -> Result<(), StoreError> {
        let now = self.clock.now();
        let mut spot = self
            .store
            .session_spots()?
            .into_iter()
            .find(|s| {
                s.launcher == change.launcher
                    && s.client == change.client
                    && s.project == change.project
            })
            .unwrap_or_else(|| SessionSpot {
                launcher: change.launcher.clone(),
                client: change.client.clone(),
                project: change.project.clone(),
                ..SessionSpot::default()
            });
        if let Some(pinned) = change.pinned {
            spot.pinned_at = pinned.then(|| spot.pinned_at.unwrap_or(now));
        }
        if let Some(hidden) = change.hidden {
            spot.hidden_at = hidden.then_some(now);
            if hidden {
                spot.pinned_at = None;
            }
        }
        self.store.save_session_spot(&spot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened(project: &str, at: DateTime<Utc>) -> SessionLaunch {
        SessionLaunch {
            launcher: "team:station-launcher".into(),
            host: "station".into(),
            client: "codex".into(),
            project: project.into(),
            at,
        }
    }

    fn spot(project: &str) -> SessionSpot {
        SessionSpot {
            launcher: "team:station-launcher".into(),
            client: "codex".into(),
            project: project.into(),
            ..SessionSpot::default()
        }
    }

    fn order(rows: &[(Key, Seen, SessionSpot)]) -> Vec<&str> {
        rows.iter().map(|(k, _, _)| k.2.as_str()).collect()
    }

    #[test]
    fn recent_openings_weigh_more_than_many_old_ones() {
        let now = DateTime::parse_from_rfc3339("2027-02-15T10:00:00Z")
            .unwrap()
            .to_utc();
        let mut launches: Vec<SessionLaunch> = (0..10)
            .map(|i| opened("/w/old", now - Duration::days(45) + Duration::hours(i)))
            .collect();
        launches.extend((0..3).map(|i| opened("/w/new", now - Duration::days(i + 1))));
        let rows = rank(&launches, Vec::new(), now);
        // Ten at 45 days count about 10 × 0.5^(45/14) ≈ 1.1; three this week ≈ 2.7.
        assert_eq!(order(&rows), ["/w/new", "/w/old"]);
        assert!((rows[1].1.score - 1.08).abs() < 0.02, "{}", rows[1].1.score);
        assert_eq!(rows[1].1.opened, 10);
        // Two months on, with nothing new, the old one has all but faded.
        let later = rank(&launches, Vec::new(), now + Duration::days(60));
        assert!(later[1].1.score < 0.06, "{}", later[1].1.score);
    }

    #[test]
    fn pinned_go_first_and_hidden_come_back_only_when_opened_again() {
        let now = DateTime::parse_from_rfc3339("2027-02-15T10:00:00Z")
            .unwrap()
            .to_utc();
        let mut launches: Vec<SessionLaunch> = (0..5)
            .map(|i| opened("/w/a", now - Duration::hours(i)))
            .collect();
        launches.push(opened("/w/b", now - Duration::days(20)));
        launches.push(opened("/w/c", now - Duration::days(2)));
        let mut b = spot("/w/b");
        b.pinned_at = Some(now - Duration::days(1));
        let mut c = spot("/w/c");
        c.hidden_at = Some(now - Duration::days(1));
        let rows = rank(&launches, vec![b.clone(), c.clone()], now);
        assert_eq!(
            order(&rows),
            ["/w/b", "/w/a"],
            "pinned first, hidden left out"
        );
        launches.push(opened("/w/c", now));
        let rows = rank(&launches, vec![b, c], now);
        assert_eq!(order(&rows), ["/w/b", "/w/a", "/w/c"], "opened again after");
        let many: Vec<SessionLaunch> = (0..9).map(|i| opened(&format!("/w/{i}"), now)).collect();
        assert_eq!(
            rank(&many, Vec::new(), now).len(),
            MAX_SPOTS,
            "never more than six"
        );
    }
}
