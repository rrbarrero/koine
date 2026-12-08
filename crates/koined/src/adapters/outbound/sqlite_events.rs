//! Operational events in SQLite: times as Unix milliseconds, so ranges and
//! retention are plain integer comparisons.

use chrono::{DateTime, Utc};
use koine_protocol::AgentIdentity;
use rusqlite::{Connection, Row, params_from_iter, types::Value as SqlValue};

use super::sqlite::backend;
use crate::domain::telemetry::{EventQuery, Source, StoredEvent};
use crate::ports::StoreError;

/// Table and indexes.
pub(super) const MIGRATION: &str = r"
CREATE TABLE telemetry_events (
    id            INTEGER PRIMARY KEY,
    at_ms         INTEGER NOT NULL,
    received_ms   INTEGER NOT NULL,
    namespace     TEXT NOT NULL,
    agent         TEXT NOT NULL,
    source        TEXT NOT NULL,
    kind          TEXT NOT NULL,
    data          TEXT NOT NULL
);
CREATE INDEX telemetry_events_agent ON telemetry_events(namespace, agent, id);
CREATE INDEX telemetry_events_at ON telemetry_events(at_ms);
";

fn ms(t: DateTime<Utc>) -> i64 {
    t.timestamp_millis()
}

fn from_ms(ms: i64) -> rusqlite::Result<DateTime<Utc>> {
    DateTime::from_timestamp_millis(ms).ok_or(rusqlite::Error::IntegralValueOutOfRange(0, ms))
}

pub(super) fn append(c: &mut Connection, events: &[StoredEvent]) -> Result<(), StoreError> {
    let tx = c.transaction().map_err(backend)?;
    {
        let mut insert = tx
            .prepare_cached(
                "INSERT INTO telemetry_events
                 (at_ms, received_ms, namespace, agent, source, kind, data)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )
            .map_err(backend)?;
        for e in events {
            insert
                .execute(rusqlite::params![
                    ms(e.at),
                    ms(e.received_at),
                    e.agent.namespace().as_str(),
                    e.agent.agent_id().as_str(),
                    e.source.as_str(),
                    e.kind,
                    e.data.to_string(),
                ])
                .map_err(backend)?;
        }
    }
    tx.commit().map_err(backend)
}

fn row(r: &Row<'_>) -> rusqlite::Result<StoredEvent> {
    let ns: String = r.get(3)?;
    let agent: String = r.get(4)?;
    let source: String = r.get(5)?;
    let data: String = r.get(7)?;
    let bad = |e: String| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, e.into())
    };
    Ok(StoredEvent {
        id: r.get(0)?,
        at: from_ms(r.get(1)?)?,
        received_at: from_ms(r.get(2)?)?,
        agent: AgentIdentity::parse(&format!("{ns}:{agent}")).map_err(|e| bad(e.to_string()))?,
        source: Source::parse(&source).ok_or_else(|| bad(format!("source {source}")))?,
        kind: r.get(6)?,
        data: serde_json::from_str(&data).map_err(|e| bad(e.to_string()))?,
    })
}

pub(super) fn query(c: &Connection, q: &EventQuery) -> Result<Vec<StoredEvent>, StoreError> {
    let mut sql = String::from(
        "SELECT id, at_ms, received_ms, namespace, agent, source, kind, data
         FROM telemetry_events WHERE 1 = 1",
    );
    let mut args: Vec<SqlValue> = Vec::new();
    if let Some(agent) = &q.agent {
        sql.push_str(" AND namespace = ? AND agent = ?");
        args.push(agent.namespace().as_str().to_owned().into());
        args.push(agent.agent_id().as_str().to_owned().into());
    }
    if let Some(kind) = &q.kind {
        sql.push_str(" AND kind = ?");
        args.push(kind.clone().into());
    }
    if let Some(since) = q.since {
        sql.push_str(" AND at_ms >= ?");
        args.push(ms(since).into());
    }
    if let Some(until) = q.until {
        sql.push_str(" AND at_ms < ?");
        args.push(ms(until).into());
    }
    if let Some(before) = q.before_id {
        sql.push_str(" AND id < ?");
        args.push(before.into());
    }
    sql.push_str(" ORDER BY id DESC LIMIT ?");
    args.push(i64::from(q.limit).into());
    let mut stmt = c.prepare(&sql).map_err(backend)?;
    stmt.query_map(params_from_iter(args), row)
        .map_err(backend)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(backend)
}

pub(super) fn prune(c: &Connection, before: DateTime<Utc>, keep: u64) -> Result<u64, StoreError> {
    let old = c
        .execute(
            "DELETE FROM telemetry_events WHERE at_ms < ?1",
            [ms(before)],
        )
        .map_err(backend)?;
    let keep = i64::try_from(keep).unwrap_or(i64::MAX);
    let over = c
        .execute(
            "DELETE FROM telemetry_events WHERE id <= (SELECT MAX(id) FROM telemetry_events) - ?1",
            [keep],
        )
        .map_err(backend)?;
    Ok((old + over) as u64)
}
