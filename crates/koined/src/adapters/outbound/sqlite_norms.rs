//! SQL for the norms of groups. They change through the same [`Change`]s
//! that agents propose, whoever makes them.

use chrono::{DateTime, Utc};
use koine_protocol::Namespace;
use rusqlite::{Connection, OptionalExtension, params};

use super::sqlite::{backend, insert_audit, parse_ts, ts};
use super::sqlite_proposals::{apply, befores, begin};
use crate::domain::audit::AuditEvent;
use crate::domain::norm::{self, Norm, Origin, STALE};
use crate::domain::proposal::{Before, Change};
use crate::ports::StoreError;

/// Tables. `norm_versions` counts the changes of a group's norms, however
/// they are made: bridges read them again when it moves. It outlives the
/// group, so that another of the same name never repeats a version. `norm_review` has the last notice of
/// norms to confirm.
pub(super) const MIGRATION: &str = r"
CREATE TABLE norms (
    id           TEXT PRIMARY KEY,
    namespace    TEXT NOT NULL,
    group_name   TEXT NOT NULL,
    text         TEXT NOT NULL,
    created_at   TEXT NOT NULL,
    confirmed_at TEXT NOT NULL,
    confirmed_by TEXT NOT NULL,
    source       TEXT,
    from_agent   TEXT,
    FOREIGN KEY (namespace, group_name) REFERENCES work_groups(namespace, name) ON DELETE CASCADE
);
CREATE INDEX norms_group ON norms(namespace, group_name);
CREATE TABLE norm_versions (
    namespace    TEXT NOT NULL,
    group_name   TEXT NOT NULL,
    version      INTEGER NOT NULL,
    PRIMARY KEY (namespace, group_name)
);
CREATE TRIGGER norms_added AFTER INSERT ON norms BEGIN
    INSERT INTO norm_versions VALUES (NEW.namespace, NEW.group_name, 1)
    ON CONFLICT(namespace, group_name) DO UPDATE SET version = version + 1;
END;
CREATE TRIGGER norms_reworded AFTER UPDATE OF text ON norms BEGIN
    INSERT INTO norm_versions VALUES (NEW.namespace, NEW.group_name, 1)
    ON CONFLICT(namespace, group_name) DO UPDATE SET version = version + 1;
END;
CREATE TRIGGER norms_removed AFTER DELETE ON norms BEGIN
    INSERT INTO norm_versions VALUES (OLD.namespace, OLD.group_name, 1)
    ON CONFLICT(namespace, group_name) DO UPDATE SET version = version + 1;
END;
CREATE TABLE norm_review (
    id           INTEGER PRIMARY KEY CHECK (id = 1),
    opened_at    TEXT NOT NULL
);
";

pub(super) fn all(c: &Connection) -> Result<Vec<Norm>, StoreError> {
    let mut stmt = c
        .prepare_cached(
            "SELECT id, namespace, group_name, text, created_at, confirmed_at, confirmed_by,
                    source, from_agent
             FROM norms ORDER BY namespace, group_name, rowid",
        )
        .map_err(backend)?;
    let rows = stmt
        .query_map([], |r| {
            let ns: String = r.get(1)?;
            let norm = |namespace| -> rusqlite::Result<Norm> {
                Ok(Norm {
                    id: r.get(0)?,
                    namespace,
                    group: r.get(2)?,
                    text: r.get(3)?,
                    created_at: parse_ts(&r.get::<_, String>(4)?)?,
                    confirmed_at: parse_ts(&r.get::<_, String>(5)?)?,
                    confirmed_by: r.get(6)?,
                    origin: Origin {
                        source: r.get(7)?,
                        agent: r.get(8)?,
                    },
                })
            };
            Ok(match Namespace::parse(ns) {
                Ok(ns) => Ok(norm(ns)?),
                Err(e) => Err(backend(e)),
            })
        })
        .map_err(backend)?;
    rows.map(|r| r.map_err(backend)?).collect()
}

/// The id and text of each norm of a group.
fn of_group(
    c: &Connection,
    ns: &Namespace,
    group: &str,
) -> Result<Vec<(String, String)>, StoreError> {
    let mut stmt = c
        .prepare_cached(
            "SELECT id, text FROM norms WHERE namespace = ?1 AND group_name = ?2 ORDER BY rowid",
        )
        .map_err(backend)?;
    let rows = stmt
        .query_map(params![ns.as_str(), group], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(backend)?;
    rows.collect::<Result<_, _>>().map_err(backend)
}

/// The text of norm `id` of a group, for what a change replaces.
pub(super) fn text_of(
    c: &Connection,
    ns: &Namespace,
    group: &str,
    id: &str,
) -> Result<Option<String>, StoreError> {
    c.query_row(
        "SELECT text FROM norms WHERE id = ?1 AND namespace = ?2 AND group_name = ?3",
        params![id, ns.as_str(), group],
        |r| r.get(0),
    )
    .optional()
    .map_err(backend)
}

/// Marks the changes that, together, a group's norms cannot take.
pub(super) fn check(
    c: &Connection,
    ns: &Namespace,
    changes: &[Change],
    befores: &mut [Before],
) -> Result<(), StoreError> {
    let mut groups: Vec<&str> = changes
        .iter()
        .filter(|c| c.is_norm())
        .filter_map(Change::group)
        .collect();
    groups.sort_unstable();
    groups.dedup();
    for group in groups {
        let of = |change: &Change| change.is_norm() && change.group() == Some(group);
        let mut now = of_group(c, ns, group)?;
        let (mut reworded, mut added) = (Vec::new(), Vec::new());
        for change in changes.iter().filter(|c| of(c)) {
            match change {
                Change::AddNorm { text, .. } => added.push(text.as_str()),
                Change::RewordNorm { norm, text, .. } => {
                    // Its own new text is not the same as another's.
                    if now.iter().any(|(id, t)| id == norm && t != text) {
                        now.retain(|(id, _)| id != norm);
                        reworded.push(text.as_str());
                    }
                }
                Change::RemoveNorm { norm, .. } => now.retain(|(id, _)| id != norm),
                _ => {}
            }
        }
        let now: Vec<&str> = now.iter().map(|(_, t)| t.as_str()).collect();
        let Some(why) = norm::refusal(group, &now, &reworded, &added) else {
            continue;
        };
        for (change, before) in changes.iter().zip(befores.iter_mut()) {
            if of(change)
                && !matches!(change, Change::RemoveNorm { .. })
                && before.problem.is_none()
            {
                before.problem = Some(why.clone());
            }
        }
    }
    Ok(())
}

pub(super) fn insert(
    c: &Connection,
    ns: &Namespace,
    group: &str,
    text: &str,
    origin: &Origin,
    audit: &AuditEvent,
) -> Result<String, StoreError> {
    let id = norm::new_id();
    c.execute(
        "INSERT INTO norms (id, namespace, group_name, text, created_at, confirmed_at,
                            confirmed_by, source, from_agent)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7, ?8)",
        params![
            id,
            ns.as_str(),
            group,
            text,
            ts(audit.at),
            audit.actor,
            origin.source,
            origin.agent
        ],
    )
    .map_err(backend)?;
    Ok(id)
}

pub(super) fn reword(
    c: &Connection,
    ns: &Namespace,
    group: &str,
    id: &str,
    text: &str,
    origin: &Origin,
    audit: &AuditEvent,
) -> Result<(), StoreError> {
    c.execute(
        "UPDATE norms SET text = ?4, confirmed_at = ?5, confirmed_by = ?6, source = ?7,
                          from_agent = ?8
         WHERE id = ?1 AND namespace = ?2 AND group_name = ?3",
        params![
            id,
            ns.as_str(),
            group,
            text,
            ts(audit.at),
            audit.actor,
            origin.source,
            origin.agent
        ],
    )
    .map_err(backend)?;
    Ok(())
}

pub(super) fn remove(
    c: &Connection,
    ns: &Namespace,
    group: &str,
    id: &str,
) -> Result<(), StoreError> {
    c.execute(
        "DELETE FROM norms WHERE id = ?1 AND namespace = ?2 AND group_name = ?3",
        params![id, ns.as_str(), group],
    )
    .map_err(backend)?;
    Ok(())
}

/// The operator's own changes, all or none. `Err` says why not.
pub(super) fn change(
    c: &mut Connection,
    ns: &Namespace,
    changes: &[Change],
    origin: &Origin,
    audit: &AuditEvent,
) -> Result<Result<Vec<Norm>, String>, StoreError> {
    let tx = begin(c)?;
    if let Some(why) = befores(&tx, ns, changes)?
        .into_iter()
        .find_map(|b| b.problem)
    {
        return Ok(Err(why));
    }
    let was: Vec<String> = all(&tx)?.into_iter().map(|n| n.id).collect();
    for change in changes {
        apply(&tx, ns, change, origin, audit)?;
    }
    let mut new = all(&tx)?;
    new.retain(|n| !was.contains(&n.id));
    tx.commit().map_err(backend)?;
    Ok(Ok(new))
}

/// Confirms the norms of `seen` (id and text). `false`, and none is, if any
/// says something else by now.
pub(super) fn confirm(
    c: &mut Connection,
    seen: &[(String, String)],
    audit: &AuditEvent,
) -> Result<bool, StoreError> {
    let tx = begin(c)?;
    for (id, text) in seen {
        let n = tx
            .execute(
                "UPDATE norms SET confirmed_at = ?3, confirmed_by = ?4 WHERE id = ?1 AND text = ?2",
                params![id, text, ts(audit.at), audit.actor],
            )
            .map_err(backend)?;
        if n == 0 {
            return Ok(false);
        }
    }
    insert_audit(&tx, audit)?;
    tx.commit().map_err(backend)?;
    Ok(true)
}

/// When the last notice of norms to confirm was opened, opening one if it
/// is time and there is something to confirm.
pub(super) fn review(
    c: &mut Connection,
    now: DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>, StoreError> {
    let tx = begin(c)?;
    let last: Option<DateTime<Utc>> = tx
        .query_row("SELECT opened_at FROM norm_review", [], |r| {
            parse_ts(&r.get::<_, String>(0)?)
        })
        .optional()
        .map_err(backend)?;
    if last.is_some_and(|at| at + STALE > now)
        || !all(&tx)?.iter().any(|n| n.confirmed_at + STALE <= now)
    {
        return Ok(last);
    }
    tx.execute(
        "INSERT INTO norm_review (id, opened_at) VALUES (1, ?1)
         ON CONFLICT(id) DO UPDATE SET opened_at = excluded.opened_at",
        [ts(now)],
    )
    .map_err(backend)?;
    tx.commit().map_err(backend)?;
    Ok(Some(now))
}
