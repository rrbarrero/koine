//! SQL queries for the labels administrators give hosts in the panel.

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::sqlite::{backend, insert_audit, parse_ts, ts};
use crate::domain::audit::AuditEvent;
use crate::domain::host_label::HostLabel;
use crate::ports::StoreError;

pub(super) const MIGRATION: &str = "
CREATE TABLE host_labels (
    host          TEXT PRIMARY KEY,
    label         TEXT NOT NULL,
    updated_at    TEXT NOT NULL
);
";

pub(super) fn list(c: &Connection) -> Result<Vec<HostLabel>, StoreError> {
    let mut stmt = c
        .prepare("SELECT host, label, updated_at FROM host_labels ORDER BY host")
        .map_err(backend)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(HostLabel {
                host: r.get(0)?,
                label: r.get(1)?,
                updated_at: parse_ts(&r.get::<_, String>(2)?)?,
            })
        })
        .map_err(backend)?;
    rows.collect::<Result<_, _>>().map_err(backend)
}

pub(super) fn set(
    c: &mut Connection,
    host: &str,
    label: Option<&str>,
    now: DateTime<Utc>,
    audit: &AuditEvent,
) -> Result<bool, StoreError> {
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(backend)?;
    let current: Option<String> = tx
        .query_row(
            "SELECT label FROM host_labels WHERE host = ?1",
            [host],
            |r| r.get(0),
        )
        .optional()
        .map_err(backend)?;
    if current.as_deref() == label {
        return Ok(false);
    }
    match label {
        Some(label) => tx.execute(
            "INSERT INTO host_labels (host, label, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(host) DO UPDATE SET label = excluded.label, updated_at = excluded.updated_at",
            params![host, label, ts(now)],
        ),
        None => tx.execute("DELETE FROM host_labels WHERE host = ?1", [host]),
    }
    .map_err(backend)?;
    insert_audit(&tx, audit)?;
    tx.commit().map_err(backend)?;
    Ok(true)
}
