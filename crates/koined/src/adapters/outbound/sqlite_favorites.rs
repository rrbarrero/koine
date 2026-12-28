//! SQL queries for the operator's favorite chats.

use chrono::{DateTime, Utc};
use koine_protocol::{AgentIdentity, GroupName, Namespace};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::sqlite::{backend, invalid, ts};
use crate::domain::favorite::{Favorite, MAX_FAVORITES};
use crate::ports::StoreError;

// A favorite goes with its agent or group.
pub(super) const MIGRATION: &str = "
CREATE TABLE favorite_agents (
    agent         TEXT PRIMARY KEY REFERENCES agents(id) ON DELETE CASCADE,
    added_at      TEXT NOT NULL
);
CREATE TABLE favorite_groups (
    namespace     TEXT NOT NULL,
    group_name    TEXT NOT NULL,
    added_at      TEXT NOT NULL,
    PRIMARY KEY (namespace, group_name),
    FOREIGN KEY (namespace, group_name) REFERENCES work_groups(namespace, name) ON DELETE CASCADE
);
";

pub(super) fn list(c: &Connection) -> Result<Vec<Favorite>, StoreError> {
    let mut stmt = c
        .prepare(
            "SELECT NULL, agent, added_at FROM favorite_agents
             UNION ALL SELECT namespace, group_name, added_at FROM favorite_groups
             ORDER BY 3, 1, 2",
        )
        .map_err(backend)?;
    let rows = stmt
        .query_map([], |r| {
            let namespace: Option<String> = r.get(0)?;
            let name: String = r.get(1)?;
            Ok(match namespace {
                None => Favorite::Agent(AgentIdentity::parse(&name).map_err(invalid)?),
                Some(ns) => Favorite::Group(
                    Namespace::parse(ns).map_err(invalid)?,
                    GroupName::parse(name).map_err(invalid)?,
                ),
            })
        })
        .map_err(backend)?;
    rows.collect::<Result<_, _>>().map_err(backend)
}

pub(super) fn add(
    c: &mut Connection,
    chat: &Favorite,
    now: DateTime<Utc>,
) -> Result<bool, StoreError> {
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(backend)?;
    let (exists, already) = match chat {
        Favorite::Agent(id) => tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM agents WHERE id = ?1),
                    EXISTS(SELECT 1 FROM favorite_agents WHERE agent = ?1)",
            [id.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        ),
        Favorite::Group(ns, name) => tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM work_groups WHERE namespace = ?1 AND name = ?2),
                    EXISTS(SELECT 1 FROM favorite_groups WHERE namespace = ?1 AND group_name = ?2)",
            [ns.as_str(), name.as_str()],
            |r| Ok((r.get::<_, bool>(0)?, r.get::<_, bool>(1)?)),
        ),
    }
    .map_err(backend)?;
    if !exists {
        return Err(StoreError::NotFound(format!("{} {chat}", chat.kind())));
    }
    if already {
        return Ok(false);
    }
    let full: Option<i64> = tx
        .query_row(
            "SELECT 1 WHERE (SELECT COUNT(*) FROM favorite_agents)
                          + (SELECT COUNT(*) FROM favorite_groups) >= ?1",
            [i64::try_from(MAX_FAVORITES).unwrap_or(i64::MAX)],
            |r| r.get(0),
        )
        .optional()
        .map_err(backend)?;
    if full.is_some() {
        return Err(StoreError::Conflict(format!("{MAX_FAVORITES} favorites")));
    }
    match chat {
        Favorite::Agent(id) => tx.execute(
            "INSERT INTO favorite_agents (agent, added_at) VALUES (?1, ?2)",
            params![id.to_string(), ts(now)],
        ),
        Favorite::Group(ns, name) => tx.execute(
            "INSERT INTO favorite_groups (namespace, group_name, added_at) VALUES (?1, ?2, ?3)",
            params![ns.as_str(), name.as_str(), ts(now)],
        ),
    }
    .map_err(backend)?;
    tx.commit().map_err(backend)?;
    Ok(true)
}

pub(super) fn remove(c: &Connection, chat: &Favorite) -> Result<bool, StoreError> {
    let n = match chat {
        Favorite::Agent(id) => c.execute(
            "DELETE FROM favorite_agents WHERE agent = ?1",
            [id.to_string()],
        ),
        Favorite::Group(ns, name) => c.execute(
            "DELETE FROM favorite_groups WHERE namespace = ?1 AND group_name = ?2",
            [ns.as_str(), name.as_str()],
        ),
    }
    .map_err(backend)?;
    Ok(n > 0)
}
