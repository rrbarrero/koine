//! SQL queries for the commands approved beforehand.

use chrono::{DateTime, Utc};
use koine_protocol::AgentIdentity;
use rusqlite::{Connection, OptionalExtension, params};

use super::sqlite::{backend, insert_audit, invalid, parse_ts, ts};
use crate::domain::allow_rule::{AllowRule, Cover, MAX_RULES};
use crate::domain::audit::AuditEvent;
use crate::ports::StoreError;

pub(super) const MIGRATION: &str = "
CREATE TABLE allow_rules (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    agent         TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    prefix        TEXT NOT NULL,
    exact         INTEGER NOT NULL,
    cwd           TEXT NOT NULL,
    by            TEXT NOT NULL,
    created_at    TEXT NOT NULL,
    used          INTEGER NOT NULL DEFAULT 0,
    last_used_at  TEXT,
    UNIQUE (agent, prefix, exact, cwd)
);
";

/// Every rule, by agent and the order they were made.
pub(super) fn list(c: &Connection) -> Result<Vec<AllowRule>, StoreError> {
    let mut stmt = c
        .prepare(
            "SELECT id, agent, prefix, by, created_at, used, last_used_at, exact, cwd
             FROM allow_rules ORDER BY agent, id",
        )
        .map_err(backend)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(AllowRule {
                id: r.get(0)?,
                agent: AgentIdentity::parse(&r.get::<_, String>(1)?).map_err(invalid)?,
                prefix: r.get(2)?,
                exact: r.get(7)?,
                cwd: r.get(8)?,
                by: r.get(3)?,
                created_at: parse_ts(&r.get::<_, String>(4)?)?,
                used: r.get::<_, i64>(5)?.unsigned_abs(),
                last_used_at: r
                    .get::<_, Option<String>>(6)?
                    .map(|t| parse_ts(&t))
                    .transpose()?,
            })
        })
        .map_err(backend)?;
    rows.collect::<Result<_, _>>().map_err(backend)
}

/// Adds one; the same again changes nothing. `NotFound`: no such agent.
/// `Conflict`: it has the most allowed.
pub(super) fn add(
    c: &mut Connection,
    agent: &AgentIdentity,
    cover: &Cover,
    audit: &AuditEvent,
) -> Result<(), StoreError> {
    let tx = c.transaction().map_err(backend)?;
    let id = agent.to_string();
    let found = tx
        .query_row("SELECT 1 FROM agents WHERE id = ?1", [&id], |_| Ok(()))
        .optional()
        .map_err(backend)?;
    if found.is_none() {
        return Err(StoreError::NotFound(format!("agent {agent}")));
    }
    let count: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM allow_rules WHERE agent = ?1 AND NOT (prefix = ?2 AND exact = ?3 AND cwd = ?4)",
            params![id, cover.prefix, cover.exact, cover.cwd],
            |r| r.get(0),
        )
        .map_err(backend)?;
    if count >= MAX_RULES as i64 {
        return Err(StoreError::Conflict(format!(
            "{agent} already has {MAX_RULES} rules"
        )));
    }
    let added = tx
        .execute(
            "INSERT OR IGNORE INTO allow_rules (agent, prefix, exact, cwd, by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, cover.prefix, cover.exact, cover.cwd, audit.actor, ts(audit.at)],
        )
        .map_err(backend)?;
    if added == 1 {
        insert_audit(&tx, audit)?;
    }
    tx.commit().map_err(backend)
}

/// Removes one; `false` if there was none.
pub(super) fn remove(c: &mut Connection, id: i64, audit: &AuditEvent) -> Result<bool, StoreError> {
    let tx = c.transaction().map_err(backend)?;
    let removed = tx
        .execute("DELETE FROM allow_rules WHERE id = ?1", [id])
        .map_err(backend)?;
    if removed == 1 {
        insert_audit(&tx, audit)?;
    }
    tx.commit().map_err(backend)?;
    Ok(removed == 1)
}

/// Counts one more command it approved.
pub(super) fn used(c: &Connection, id: i64, now: DateTime<Utc>) -> Result<(), StoreError> {
    c.execute(
        "UPDATE allow_rules SET used = used + 1, last_used_at = ?2 WHERE id = ?1",
        params![id, ts(now)],
    )
    .map_err(backend)?;
    Ok(())
}
