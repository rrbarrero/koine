//! SQL queries for the administrators' devices.

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::sqlite::{backend, insert_audit, parse_ts, ts};
use crate::domain::audit::AuditEvent;
use crate::domain::device::Device;
use crate::ports::StoreError;

pub(super) const MIGRATION: &str = "
CREATE TABLE devices (
    id            TEXT PRIMARY KEY,
    username      TEXT NOT NULL REFERENCES admins(username) ON DELETE CASCADE,
    name          TEXT NOT NULL,
    secret_hash   TEXT NOT NULL,
    push_token    TEXT UNIQUE,
    created_at    TEXT NOT NULL,
    last_used_at  TEXT
);
";

const COLUMNS: &str = "id, username, name, secret_hash, push_token, created_at, last_used_at";

fn row(r: &Row<'_>) -> rusqlite::Result<Device> {
    Ok(Device {
        id: r.get(0)?,
        username: r.get(1)?,
        name: r.get(2)?,
        secret_hash: r.get(3)?,
        push_token: r.get(4)?,
        created_at: parse_ts(&r.get::<_, String>(5)?)?,
        last_used_at: r
            .get::<_, Option<String>>(6)?
            .map(|t| parse_ts(&t))
            .transpose()?,
    })
}

pub(super) fn insert(c: &mut Connection, d: &Device, audit: &AuditEvent) -> Result<(), StoreError> {
    let tx = c.transaction().map_err(backend)?;
    tx.execute(
        "INSERT INTO devices (id, username, name, secret_hash, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![d.id, d.username, d.name, d.secret_hash, ts(d.created_at)],
    )
    .map_err(backend)?;
    insert_audit(&tx, audit)?;
    tx.commit().map_err(backend)
}

pub(super) fn get(c: &Connection, id: &str) -> Result<Option<Device>, StoreError> {
    c.query_row(
        &format!("SELECT {COLUMNS} FROM devices WHERE id = ?1"),
        [id],
        row,
    )
    .optional()
    .map_err(backend)
}

pub(super) fn list(c: &Connection) -> Result<Vec<Device>, StoreError> {
    let mut stmt = c
        .prepare(&format!(
            "SELECT {COLUMNS} FROM devices ORDER BY created_at DESC, id"
        ))
        .map_err(backend)?;
    let rows = stmt.query_map([], row).map_err(backend)?;
    rows.collect::<Result<_, _>>().map_err(backend)
}

pub(super) fn used(
    c: &mut Connection,
    id: &str,
    at: DateTime<Utc>,
    audit: &AuditEvent,
) -> Result<bool, StoreError> {
    let tx = c.transaction().map_err(backend)?;
    let updated = tx
        .execute(
            "UPDATE devices SET last_used_at = ?2 WHERE id = ?1",
            params![id, ts(at)],
        )
        .map_err(backend)?;
    if updated != 1 {
        return Ok(false);
    }
    insert_audit(&tx, audit)?;
    tx.commit().map_err(backend)?;
    Ok(true)
}

pub(super) fn delete(c: &mut Connection, id: &str, audit: &AuditEvent) -> Result<bool, StoreError> {
    let tx = c.transaction().map_err(backend)?;
    let deleted = tx
        .execute("DELETE FROM devices WHERE id = ?1", [id])
        .map_err(backend)?;
    if deleted != 1 {
        return Ok(false);
    }
    insert_audit(&tx, audit)?;
    tx.commit().map_err(backend)?;
    Ok(true)
}

pub(super) fn set_push_token(
    c: &mut Connection,
    id: &str,
    token: Option<&str>,
) -> Result<bool, StoreError> {
    let tx = c.transaction().map_err(backend)?;
    // An app installed again keeps its token but is a new device: the old
    // one would get everything twice.
    if let Some(token) = token {
        tx.execute(
            "UPDATE devices SET push_token = NULL WHERE push_token = ?1 AND id <> ?2",
            params![token, id],
        )
        .map_err(backend)?;
    }
    let updated = tx
        .execute(
            "UPDATE devices SET push_token = ?2 WHERE id = ?1",
            params![id, token],
        )
        .map_err(backend)?;
    if updated != 1 {
        return Ok(false);
    }
    tx.commit().map_err(backend)?;
    Ok(true)
}

pub(super) fn push_tokens(c: &Connection) -> Result<Vec<String>, StoreError> {
    let mut stmt = c
        .prepare("SELECT push_token FROM devices WHERE push_token IS NOT NULL ORDER BY id")
        .map_err(backend)?;
    let rows = stmt.query_map([], |r| r.get(0)).map_err(backend)?;
    rows.collect::<Result<_, _>>().map_err(backend)
}

pub(super) fn forget_push_token(c: &Connection, token: &str) -> Result<(), StoreError> {
    c.execute(
        "UPDATE devices SET push_token = NULL WHERE push_token = ?1",
        [token],
    )
    .map_err(backend)?;
    Ok(())
}
