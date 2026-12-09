//! Group tasks in SQLite: each task whole as JSON (it changes one step at a
//! time, under one writer), plus who coordinates each group and what each
//! agent may do.

use koine_protocol::{AgentId, AgentIdentity, GroupName, Namespace};
use rusqlite::{Connection, OptionalExtension, params};

use super::sqlite::{backend, ts};
use crate::domain::task::{Coordinators, Task, state_name};
use crate::ports::StoreError;

/// Tables.
pub(super) const MIGRATION: &str = r"
CREATE TABLE tasks (
    id          TEXT PRIMARY KEY,
    namespace   TEXT NOT NULL REFERENCES namespaces(name) ON DELETE CASCADE,
    group_name  TEXT NOT NULL,
    state       TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    doc         TEXT NOT NULL
);
CREATE INDEX tasks_group ON tasks(namespace, group_name);
CREATE TABLE group_coordinators (
    namespace   TEXT NOT NULL,
    group_name  TEXT NOT NULL,
    coordinator TEXT,
    substitute  TEXT,
    PRIMARY KEY (namespace, group_name),
    FOREIGN KEY (namespace, group_name) REFERENCES work_groups(namespace, name) ON DELETE CASCADE
);
CREATE TABLE agent_capabilities (
    agent       TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    capability  TEXT NOT NULL,
    PRIMARY KEY (agent, capability)
);
";

fn decode(doc: &str) -> Result<Task, StoreError> {
    serde_json::from_str(doc).map_err(backend)
}

pub(super) fn all(c: &mut Connection) -> Result<Vec<Task>, StoreError> {
    let mut stmt = c
        .prepare_cached("SELECT doc FROM tasks ORDER BY id")
        .map_err(backend)?;
    let docs = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(backend)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(backend)?;
    docs.iter().map(|d| decode(d)).collect()
}

pub(super) fn get(c: &mut Connection, id: &str) -> Result<Option<Task>, StoreError> {
    c.query_row("SELECT doc FROM tasks WHERE id = ?1", [id], |row| {
        row.get::<_, String>(0)
    })
    .optional()
    .map_err(backend)?
    .map(|d| decode(&d))
    .transpose()
}

pub(super) fn save(c: &mut Connection, task: &Task) -> Result<(), StoreError> {
    let doc = serde_json::to_string(task).map_err(backend)?;
    c.execute(
        "INSERT INTO tasks (id, namespace, group_name, state, updated_at, doc)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(id) DO UPDATE SET state = ?4, updated_at = ?5, doc = ?6",
        params![
            task.id,
            task.namespace.as_str(),
            task.group.as_str(),
            state_name(task.state),
            ts(task.updated_at),
            doc
        ],
    )
    .map_err(|e| match &e {
        rusqlite::Error::SqliteFailure(f, _)
            if f.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            StoreError::NotFound(format!("namespace {}", task.namespace))
        }
        _ => backend(e),
    })?;
    Ok(())
}

pub(super) fn coordinators(
    c: &mut Connection,
) -> Result<Vec<(Namespace, GroupName, Coordinators)>, StoreError> {
    let mut stmt = c
        .prepare_cached(
            "SELECT namespace, group_name, coordinator, substitute FROM group_coordinators
             ORDER BY namespace, group_name",
        )
        .map_err(backend)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(backend)?;
    let mut out = Vec::new();
    for row in rows {
        let (ns, group, coordinator, substitute) = row.map_err(backend)?;
        let id = |s: Option<String>| s.map(AgentId::parse).transpose().map_err(backend);
        out.push((
            Namespace::parse(&ns).map_err(backend)?,
            GroupName::parse(&group).map_err(backend)?,
            Coordinators {
                coordinator: id(coordinator)?,
                substitute: id(substitute)?,
            },
        ));
    }
    Ok(out)
}

pub(super) fn set_coordinators(
    c: &mut Connection,
    ns: &Namespace,
    group: &GroupName,
    who: &Coordinators,
) -> Result<(), StoreError> {
    c.execute(
        "INSERT INTO group_coordinators (namespace, group_name, coordinator, substitute)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(namespace, group_name) DO UPDATE SET coordinator = ?3, substitute = ?4",
        params![
            ns.as_str(),
            group.as_str(),
            who.coordinator.as_ref().map(AgentId::as_str),
            who.substitute.as_ref().map(AgentId::as_str)
        ],
    )
    .map_err(|e| match &e {
        rusqlite::Error::SqliteFailure(f, _)
            if f.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            StoreError::NotFound(format!("group {ns}:{group}"))
        }
        _ => backend(e),
    })?;
    Ok(())
}

pub(super) fn capabilities(
    c: &mut Connection,
) -> Result<Vec<(AgentIdentity, Vec<String>)>, StoreError> {
    let mut stmt = c
        .prepare_cached(
            "SELECT agent, capability FROM agent_capabilities ORDER BY agent, capability",
        )
        .map_err(backend)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(backend)?;
    let mut out: Vec<(AgentIdentity, Vec<String>)> = Vec::new();
    for row in rows {
        let (agent, capability) = row.map_err(backend)?;
        let agent = AgentIdentity::parse(&agent).map_err(backend)?;
        match out.last_mut() {
            Some((last, list)) if *last == agent => list.push(capability),
            _ => out.push((agent, vec![capability])),
        }
    }
    Ok(out)
}

pub(super) fn set_capabilities(
    c: &mut Connection,
    agent: &AgentIdentity,
    list: &[String],
) -> Result<(), StoreError> {
    let tx = c.transaction().map_err(backend)?;
    let exists: bool = tx
        .query_row(
            "SELECT COUNT(*) FROM agents WHERE id = ?1",
            [agent.to_string()],
            |row| row.get::<_, i64>(0),
        )
        .map_err(backend)?
        > 0;
    if !exists {
        return Err(StoreError::NotFound(format!("agent {agent}")));
    }
    tx.execute(
        "DELETE FROM agent_capabilities WHERE agent = ?1",
        [agent.to_string()],
    )
    .map_err(backend)?;
    for capability in list {
        tx.execute(
            "INSERT INTO agent_capabilities (agent, capability) VALUES (?1, ?2)",
            params![agent.to_string(), capability],
        )
        .map_err(backend)?;
    }
    tx.commit().map_err(backend)
}
