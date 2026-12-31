//! SQL for the sessions opened from the panel, and what the operator chose
//! about the ones opened often.

use chrono::{DateTime, Utc};
use rusqlite::{Connection, params};

use super::sqlite::{backend, parse_ts, ts};
use crate::ports::{SessionLaunch, SessionSpot, StoreError};

/// Tables, filled at once with the launches the audit trail still has
/// (subject `<launcher> <client> <project>`; the machine is learnt later).
pub(super) const MIGRATION: &str = r"
CREATE TABLE session_launches (
    id          INTEGER PRIMARY KEY,
    launcher    TEXT NOT NULL,
    host        TEXT NOT NULL,
    client      TEXT NOT NULL,
    project     TEXT NOT NULL,
    at          TEXT NOT NULL
);
CREATE INDEX session_launches_at ON session_launches(at);
CREATE TABLE session_spots (
    launcher    TEXT NOT NULL,
    client      TEXT NOT NULL,
    project     TEXT NOT NULL,
    pinned_at   TEXT,
    hidden_at   TEXT,
    agent       TEXT,
    alias       TEXT,
    PRIMARY KEY (launcher, client, project)
);
INSERT INTO session_launches (launcher, host, client, project, at)
    SELECT substr(subject, 1, instr(subject, ' ') - 1), '',
           substr(rest, 1, instr(rest, ' ') - 1), substr(rest, instr(rest, ' ') + 1), at
    FROM (SELECT subject, at, substr(subject, instr(subject, ' ') + 1) AS rest
          FROM audit_events WHERE action = 'session_launched' AND instr(subject, ' ') > 0)
    WHERE instr(rest, ' ') > 0;
";

pub(super) fn record(
    c: &Connection,
    l: &SessionLaunch,
    keep_after: DateTime<Utc>,
) -> Result<(), StoreError> {
    c.execute(
        "INSERT INTO session_launches (launcher, host, client, project, at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![l.launcher, l.host, l.client, l.project, ts(l.at)],
    )
    .map_err(backend)?;
    c.execute(
        "DELETE FROM session_launches WHERE at < ?1",
        [ts(keep_after)],
    )
    .map_err(backend)?;
    Ok(())
}

pub(super) fn since(
    c: &Connection,
    since: DateTime<Utc>,
) -> Result<Vec<SessionLaunch>, StoreError> {
    let mut stmt = c
        .prepare_cached(
            "SELECT launcher, host, client, project, at FROM session_launches WHERE at >= ?1 ORDER BY at",
        )
        .map_err(backend)?;
    let rows = stmt
        .query_map([ts(since)], |r| {
            Ok(SessionLaunch {
                launcher: r.get(0)?,
                host: r.get(1)?,
                client: r.get(2)?,
                project: r.get(3)?,
                at: parse_ts(&r.get::<_, String>(4)?)?,
            })
        })
        .map_err(backend)?;
    rows.collect::<Result<_, _>>().map_err(backend)
}

pub(super) fn spots(c: &Connection) -> Result<Vec<SessionSpot>, StoreError> {
    let mut stmt = c
        .prepare_cached(
            "SELECT launcher, client, project, pinned_at, hidden_at, agent, alias FROM session_spots",
        )
        .map_err(backend)?;
    let at = |s: Option<String>| s.map(|s| parse_ts(&s)).transpose();
    let rows = stmt
        .query_map([], |r| {
            Ok(SessionSpot {
                launcher: r.get(0)?,
                client: r.get(1)?,
                project: r.get(2)?,
                pinned_at: at(r.get(3)?)?,
                hidden_at: at(r.get(4)?)?,
                agent: r.get(5)?,
                alias: r.get(6)?,
            })
        })
        .map_err(backend)?;
    rows.collect::<Result<_, _>>().map_err(backend)
}

pub(super) fn save_spot(c: &Connection, s: &SessionSpot) -> Result<(), StoreError> {
    c.execute(
        "INSERT INTO session_spots (launcher, client, project, pinned_at, hidden_at, agent, alias)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(launcher, client, project) DO UPDATE SET pinned_at = excluded.pinned_at,
            hidden_at = excluded.hidden_at, agent = excluded.agent, alias = excluded.alias",
        params![
            s.launcher,
            s.client,
            s.project,
            s.pinned_at.map(ts),
            s.hidden_at.map(ts),
            s.agent,
            s.alias
        ],
    )
    .map_err(backend)?;
    Ok(())
}
