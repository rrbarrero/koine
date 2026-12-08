//! Quota reserves in SQLite: one row per client.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use koine_protocol::QuotaReserve;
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
