//! SQL queries for the pictures administrators choose for agents.

use chrono::{DateTime, Utc};
use koine_protocol::AgentIdentity;
use rusqlite::{Connection, OptionalExtension, params};

use super::sqlite::{backend, insert_audit, invalid, ts};
use crate::domain::audit::AuditEvent;
use crate::domain::picture::Picture;
use crate::ports::StoreError;

pub(super) const MIGRATION: &str = "
CREATE TABLE agent_pictures (
    agent         TEXT PRIMARY KEY REFERENCES agents(id) ON DELETE CASCADE,
    emoji         TEXT NOT NULL,
    updated_at    TEXT NOT NULL
);
";

pub(super) fn list(c: &Connection) -> Result<Vec<Picture>, StoreError> {
    let mut stmt = c
        .prepare("SELECT agent, emoji FROM agent_pictures ORDER BY agent")
        .map_err(backend)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Picture {
                agent: AgentIdentity::parse(&r.get::<_, String>(0)?).map_err(invalid)?,
                emoji: r.get(1)?,
            })
        })
        .map_err(backend)?;
    rows.collect::<Result<_, _>>().map_err(backend)
}

/// Sets or, with `None`, removes it. `NotFound`: no such agent.
pub(super) fn set(
    c: &mut Connection,
    agent: &AgentIdentity,
    emoji: Option<&str>,
    now: DateTime<Utc>,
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
    match emoji {
        Some(emoji) => tx.execute(
            "INSERT INTO agent_pictures (agent, emoji, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(agent) DO UPDATE SET emoji = excluded.emoji, updated_at = excluded.updated_at",
            params![id, emoji, ts(now)],
        ),
        None => tx.execute("DELETE FROM agent_pictures WHERE agent = ?1", [&id]),
    }
    .map_err(backend)?;
    insert_audit(&tx, audit)?;
    tx.commit().map_err(backend)
}
