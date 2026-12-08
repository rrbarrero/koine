//! Quota reserves in SQLite: one row per client.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use koine_protocol::{AgentIdentity, QuotaReserve};
use rusqlite::{Connection, params};

use super::sqlite::backend;
use crate::ports::StoreError;

/// Table.
pub(super) const MIGRATION: &str = r"
CREATE TABLE quota_reserves (
    client      TEXT PRIMARY KEY,
    short       REAL NOT NULL,
    long        REAL NOT NULL,
    updated_at  TEXT NOT NULL,
    updated_by  TEXT NOT NULL
);
";

/// Agents an administrator lets ignore the reserve, until `until_ms`.
pub(super) const OVERRIDES_MIGRATION: &str = r"
CREATE TABLE quota_overrides (
    namespace   TEXT NOT NULL,
    agent       TEXT NOT NULL,
    until_ms    INTEGER NOT NULL,
    set_at      TEXT NOT NULL,
    set_by      TEXT NOT NULL,
    PRIMARY KEY (namespace, agent)
);
";

pub(super) fn all(c: &mut Connection) -> Result<BTreeMap<String, QuotaReserve>, StoreError> {
    let mut stmt = c
        .prepare_cached("SELECT client, short, long FROM quota_reserves")
        .map_err(backend)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                QuotaReserve {
                    short: row.get(1)?,
                    long: row.get(2)?,
                },
            ))
        })
        .map_err(backend)?;
    rows.collect::<Result<_, _>>().map_err(backend)
}

pub(super) fn set(
    c: &mut Connection,
    client: &str,
    reserve: QuotaReserve,
    at: DateTime<Utc>,
    by: &str,
) -> Result<(), StoreError> {
    c.execute(
        "INSERT INTO quota_reserves (client, short, long, updated_at, updated_by)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(client) DO UPDATE SET short = ?2, long = ?3, updated_at = ?4, updated_by = ?5",
        params![client, reserve.short, reserve.long, at.to_rfc3339(), by],
    )
    .map_err(backend)?;
    Ok(())
}

/// Overrides still running at `now`, by agent.
pub(super) fn overrides(
    c: &mut Connection,
    now: DateTime<Utc>,
) -> Result<Vec<(AgentIdentity, DateTime<Utc>)>, StoreError> {
    let mut stmt = c
        .prepare_cached(
            "SELECT namespace, agent, until_ms FROM quota_overrides WHERE until_ms > ?1
             ORDER BY namespace, agent",
        )
        .map_err(backend)?;
    let rows = stmt
        .query_map([now.timestamp_millis()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .map_err(backend)?;
    let mut out = Vec::new();
    for row in rows {
        let (ns, agent, until) = row.map_err(backend)?;
        let identity = AgentIdentity::parse(&format!("{ns}:{agent}")).map_err(backend)?;
        let until = DateTime::from_timestamp_millis(until)
            .ok_or_else(|| backend("override time out of range"))?;
        out.push((identity, until));
    }
    Ok(out)
}

pub(super) fn set_override(
    c: &mut Connection,
    agent: &AgentIdentity,
    until: DateTime<Utc>,
    at: DateTime<Utc>,
    by: &str,
) -> Result<(), StoreError> {
    c.execute(
        "INSERT INTO quota_overrides (namespace, agent, until_ms, set_at, set_by)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(namespace, agent) DO UPDATE SET until_ms = ?3, set_at = ?4, set_by = ?5",
        params![
            agent.namespace().as_str(),
            agent.agent_id().as_str(),
            until.timestamp_millis(),
            at.to_rfc3339(),
            by
        ],
    )
    .map_err(backend)?;
    Ok(())
}

/// Removes `agent`'s override; whether one was still running at `now`.
pub(super) fn clear_override(
    c: &mut Connection,
    agent: &AgentIdentity,
    now: DateTime<Utc>,
) -> Result<bool, StoreError> {
    let tx = c.transaction().map_err(backend)?;
    let running = tx
        .query_row(
            "SELECT COUNT(*) FROM quota_overrides WHERE namespace = ?1 AND agent = ?2 AND until_ms > ?3",
            params![
                agent.namespace().as_str(),
                agent.agent_id().as_str(),
                now.timestamp_millis()
            ],
            |row| row.get::<_, i64>(0),
        )
        .map_err(backend)?
        > 0;
    tx.execute(
        "DELETE FROM quota_overrides WHERE namespace = ?1 AND agent = ?2",
        params![agent.namespace().as_str(), agent.agent_id().as_str()],
    )
    .map_err(backend)?;
    tx.commit().map_err(backend)?;
    Ok(running)
}
