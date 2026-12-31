//! SQL for the sessions where koine stopped, so that a restart of koined
//! neither forgets one nor tells it twice.

use koine_protocol::{AgentIdentity, MessageId, Namespace};
use rusqlite::{Connection, TransactionBehavior, params};

use super::sqlite::{backend, parse_ts, ts};
use crate::app::waiting::{Place, Stopped};
use crate::ports::StoreError;

/// Table. A row goes with its agent.
pub(super) const MIGRATION: &str = r"
CREATE TABLE stopped_sessions (
    agent       TEXT PRIMARY KEY REFERENCES agents(id) ON DELETE CASCADE,
    id          TEXT NOT NULL,
    since       TEXT NOT NULL,
    announced   INTEGER NOT NULL,
    namespace   TEXT NOT NULL,
    host        TEXT NOT NULL,
    client      TEXT NOT NULL,
    project     TEXT NOT NULL
);
";

pub(super) fn all(c: &Connection) -> Result<Vec<Stopped>, StoreError> {
    let mut stmt = c
        .prepare(
            "SELECT agent, id, since, announced, namespace, host, client, project
             FROM stopped_sessions ORDER BY agent",
        )
        .map_err(backend)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                parse_ts(&r.get::<_, String>(2)?)?,
                r.get::<_, bool>(3)?,
                r.get::<_, String>(4)?,
                (r.get(5)?, r.get(6)?, r.get(7)?),
            ))
        })
        .map_err(backend)?;
    rows.map(|row| {
        let (agent, id, since, announced, ns, (host, client, project)) = row.map_err(backend)?;
        Ok(Stopped {
            agent: AgentIdentity::parse(&agent).map_err(backend)?,
            id: MessageId::parse(id).map_err(backend)?,
            since,
            announced,
            place: Place {
                namespace: Namespace::parse(ns).map_err(backend)?,
                host,
                client,
                project,
            },
        })
    })
    .collect()
}

/// Keeps `now` in the place of what there was. One of an agent that was
/// deleted is left out.
pub(super) fn replace(c: &mut Connection, now: &[Stopped]) -> Result<(), StoreError> {
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(backend)?;
    tx.execute("DELETE FROM stopped_sessions", [])
        .map_err(backend)?;
    for s in now {
        tx.execute(
            "INSERT INTO stopped_sessions (agent, id, since, announced, namespace, host, client, project)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8 WHERE EXISTS (SELECT 1 FROM agents WHERE id = ?1)",
            params![
                s.agent.to_string(),
                s.id.as_str(),
                ts(s.since),
                s.announced,
                s.place.namespace.as_str(),
                s.place.host,
                s.place.client,
                s.place.project
            ],
        )
        .map_err(backend)?;
    }
    tx.commit().map_err(backend)
}

pub(super) fn is_agent(c: &Connection, agent: &AgentIdentity) -> Result<bool, StoreError> {
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM agents WHERE id = ?1)",
        [agent.to_string()],
        |r| r.get(0),
    )
    .map_err(backend)
}

#[cfg(test)]
mod tests {
    use super::super::sqlite::SqliteStore;
    use super::*;
    use crate::ports::{StoppedStore, Store};

    #[test]
    fn stopped_sessions_are_kept_and_go_with_their_agent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("k.db");
        let s = SqliteStore::open(&path).unwrap();
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "INSERT INTO namespaces (name, description, created_at)
                    VALUES ('team', '', '2026-01-01T00:00:00+00:00');
                 INSERT INTO agents (id, namespace, agent_id, token_id, token_hash,
                                     credential_generation, enabled, created_at)
                    VALUES ('team:ann', 'team', 'ann', 't1', 'h', 1, 0, '2026-01-01T00:00:00+00:00');",
            )
            .unwrap();
        let stopped = |agent: &str| Stopped {
            agent: AgentIdentity::parse(agent).unwrap(),
            id: MessageId::parse("w1").unwrap(),
            since: chrono::DateTime::UNIX_EPOCH,
            announced: true,
            place: Place {
                namespace: Namespace::parse("team").unwrap(),
                host: "h".into(),
                client: "antigravity".into(),
                project: "/w".into(),
            },
        };
        let ann = stopped("team:ann");
        s.keep_stopped(&[ann.clone(), stopped("team:gone")])
            .unwrap();
        drop(s);
        let s = SqliteStore::open(&path).unwrap();
        assert_eq!(s.stopped().unwrap(), std::slice::from_ref(&ann));
        assert!(s.is_agent(&ann.agent).unwrap());
        s.delete_agent(&ann.agent).unwrap();
        assert!(s.stopped().unwrap().is_empty() && !s.is_agent(&ann.agent).unwrap());
        s.keep_stopped(&[]).unwrap();
    }
}
