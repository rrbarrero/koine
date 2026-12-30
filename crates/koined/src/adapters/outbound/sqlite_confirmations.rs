//! SQL for the record of confirmations.

use chrono::{DateTime, Utc};
use koine_protocol::AgentIdentity;
use koine_protocol::confirmation::Left;
use rusqlite::{Connection, OptionalExtension, params};

use super::sqlite::{backend, parse_ts, ts};
use crate::domain::confirmation::{Confirmation, ConfirmationReader};
use crate::ports::{StoreError, UnseenConfirmations};

/// Tables. `confirmation_quiet` says from when an agent's confirmations
/// that stay in its client are told, and whether the operator hid that.
pub(super) const MIGRATION: &str = r"
CREATE TABLE confirmations (
    id          TEXT PRIMARY KEY,
    agent       TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    at          TEXT NOT NULL,
    not_managed INTEGER NOT NULL DEFAULT 0,
    doc         TEXT NOT NULL
);
CREATE INDEX confirmations_at ON confirmations(at);
CREATE INDEX confirmations_agent ON confirmations(agent, at);
CREATE TABLE confirmation_quiet (
    agent       TEXT PRIMARY KEY REFERENCES agents(id) ON DELETE CASCADE,
    since       TEXT NOT NULL,
    hidden      INTEGER NOT NULL
);
";

/// The agents the operator let read the whole record.
pub(super) const READERS_MIGRATION: &str = r"
CREATE TABLE confirmation_readers (
    agent       TEXT PRIMARY KEY REFERENCES agents(id) ON DELETE CASCADE,
    since       TEXT NOT NULL,
    granted_by  TEXT NOT NULL
);
";

pub(super) fn grant_reader(c: &Connection, r: &ConfirmationReader) -> Result<(), StoreError> {
    c.execute(
        "INSERT INTO confirmation_readers (agent, since, granted_by)
         SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM agents WHERE id = ?1)
         ON CONFLICT(agent) DO NOTHING",
        params![r.agent, ts(r.since), r.by],
    )
    .map_err(backend)?;
    Ok(())
}

pub(super) fn remove_reader(c: &Connection, agent: &str) -> Result<bool, StoreError> {
    Ok(
        c.execute("DELETE FROM confirmation_readers WHERE agent = ?1", [agent])
            .map_err(backend)?
            > 0,
    )
}

pub(super) fn readers(c: &Connection) -> Result<Vec<ConfirmationReader>, StoreError> {
    let mut stmt = c
        .prepare_cached("SELECT agent, since, granted_by FROM confirmation_readers ORDER BY since")
        .map_err(backend)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(ConfirmationReader {
                agent: r.get(0)?,
                since: parse_ts(&r.get::<_, String>(1)?)?,
                by: r.get(2)?,
            })
        })
        .map_err(backend)?;
    rows.collect::<Result<_, _>>().map_err(backend)
}

pub(super) fn save(c: &Connection, new: &Confirmation) -> Result<(), StoreError> {
    let doc = serde_json::to_string(new).map_err(backend)?;
    c.execute(
        "INSERT INTO confirmations (id, agent, at, not_managed, doc)
         SELECT ?1, ?2, ?3, ?4, ?5 WHERE EXISTS (SELECT 1 FROM agents WHERE id = ?2)
         ON CONFLICT(id) DO UPDATE SET doc = excluded.doc, not_managed = excluded.not_managed
         WHERE agent = excluded.agent",
        params![
            new.id,
            new.agent,
            ts(new.at),
            new.left == Some(Left::NotManaged),
            doc
        ],
    )
    .map_err(backend)?;
    Ok(())
}

pub(super) fn get(c: &Connection, id: &str) -> Result<Option<Confirmation>, StoreError> {
    c.query_row("SELECT doc FROM confirmations WHERE id = ?1", [id], |r| {
        r.get::<_, String>(0)
    })
    .optional()
    .map_err(backend)?
    .map(|doc| serde_json::from_str(&doc).map_err(backend))
    .transpose()
}

pub(super) fn since(
    c: &Connection,
    since: DateTime<Utc>,
    agent: Option<&str>,
    waiting: bool,
) -> Result<Vec<Confirmation>, StoreError> {
    let mut stmt = c
        .prepare_cached(
            "SELECT doc FROM confirmations WHERE at >= ?1 AND (?2 IS NULL OR agent = ?2)
             AND (NOT ?3 OR json_extract(doc, '$.outcome') = 'waiting')
             ORDER BY at DESC, id",
        )
        .map_err(backend)?;
    let docs = stmt
        .query_map(params![ts(since), agent, waiting], |r| {
            r.get::<_, String>(0)
        })
        .map_err(backend)?;
    docs.map(|d| serde_json::from_str(&d.map_err(backend)?).map_err(backend))
        .collect()
}

pub(super) fn prune(c: &Connection, before: DateTime<Utc>, max: u32) -> Result<(), StoreError> {
    c.execute("DELETE FROM confirmations WHERE at < ?1", [ts(before)])
        .map_err(backend)?;
    c.execute(
        "DELETE FROM confirmations WHERE id IN
            (SELECT id FROM confirmations ORDER BY at DESC, id LIMIT -1 OFFSET ?1)",
        [max],
    )
    .map_err(backend)?;
    Ok(())
}

/// Tells an agent's from `since` on, or hides them.
pub(super) fn quiet(
    c: &Connection,
    agent: &AgentIdentity,
    since: DateTime<Utc>,
    hidden: bool,
) -> Result<(), StoreError> {
    c.execute(
        "INSERT INTO confirmation_quiet (agent, since, hidden)
         SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM agents WHERE id = ?1)
         ON CONFLICT(agent) DO UPDATE SET since = excluded.since, hidden = excluded.hidden",
        params![agent.to_string(), ts(since), hidden],
    )
    .map_err(backend)?;
    Ok(())
}

pub(super) fn unseen(
    c: &Connection,
    since: DateTime<Utc>,
) -> Result<Vec<UnseenConfirmations>, StoreError> {
    let mut stmt = c
        .prepare_cached(
            "SELECT c.agent, COUNT(*), MIN(c.at), MAX(c.at) FROM confirmations c
             JOIN agents a ON a.id = c.agent AND a.enabled = 1
             LEFT JOIN confirmation_quiet q ON q.agent = c.agent
             WHERE c.not_managed = 1 AND c.at >= ?1
               AND (q.agent IS NULL OR (q.hidden = 0 AND c.at > q.since))
             GROUP BY c.agent ORDER BY c.agent",
        )
        .map_err(backend)?;
    let rows = stmt
        .query_map([ts(since)], |r| {
            Ok(UnseenConfirmations {
                agent: r.get(0)?,
                count: r.get(1)?,
                first: parse_ts(&r.get::<_, String>(2)?)?,
                last: parse_ts(&r.get::<_, String>(3)?)?,
            })
        })
        .map_err(backend)?;
    rows.collect::<Result<_, _>>().map_err(backend)
}
