//! SQL for what agents propose and for the roles of agents.

use chrono::{DateTime, Utc};
use koine_protocol::group::alias_key;
use koine_protocol::{AgentIdentity, Namespace};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use super::sqlite::{backend, insert_audit, parse_ts, ts};
use super::sqlite_norms as norms;
use crate::domain::audit::{AuditAction, AuditEvent};
use crate::domain::norm::Origin;
use crate::domain::proposal::{
    Before, Change, KEEP, KEEP_REJECTED, OpenTask, Proposal, Role, State,
};
use crate::domain::task::Task;
use crate::ports::StoreError;

/// Tables. A note is a lasting text about an agent or a group; only the
/// role of an agent is one so far.
pub(super) const MIGRATION: &str = r"
CREATE TABLE proposals (
    id          TEXT PRIMARY KEY,
    agent       TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    state       TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    doc         TEXT NOT NULL
);
CREATE INDEX proposals_agent ON proposals(agent, state);
CREATE TABLE notes (
    agent       TEXT REFERENCES agents(id) ON DELETE CASCADE,
    namespace   TEXT,
    group_name  TEXT,
    kind        TEXT NOT NULL,
    text        TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    updated_by  TEXT NOT NULL,
    CHECK ((agent IS NULL) <> (group_name IS NULL)),
    CHECK ((namespace IS NULL) = (group_name IS NULL)),
    FOREIGN KEY (namespace, group_name) REFERENCES work_groups(namespace, name) ON DELETE CASCADE
);
CREATE UNIQUE INDEX notes_agent ON notes(agent, kind) WHERE agent IS NOT NULL;
CREATE UNIQUE INDEX notes_group ON notes(namespace, group_name, kind) WHERE group_name IS NOT NULL;
";

const ROLE: &str = "role";

pub(super) fn begin(c: &mut Connection) -> Result<Transaction<'_>, StoreError> {
    c.transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(backend)
}

fn identity(ns: &Namespace, agent: &str) -> String {
    format!("{ns}:{agent}")
}

fn is_agent(c: &Connection, id: &str) -> Result<bool, StoreError> {
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM agents WHERE id = ?1)",
        [id],
        |r| r.get(0),
    )
    .map_err(backend)
}

fn members(c: &Connection, ns: &Namespace, group: &str) -> Result<Vec<String>, StoreError> {
    let mut stmt = c
        .prepare_cached(
            "SELECT agent FROM work_group_members WHERE namespace = ?1 AND group_name = ?2",
        )
        .map_err(backend)?;
    let rows = stmt
        .query_map(params![ns.as_str(), group], |r| r.get::<_, String>(0))
        .map_err(backend)?;
    let mut out = rows
        .map(|r| {
            let id = r.map_err(backend)?;
            let id = AgentIdentity::parse(&id).map_err(backend)?;
            Ok(id.agent_id().to_string())
        })
        .collect::<Result<Vec<_>, StoreError>>()?;
    out.sort();
    Ok(out)
}

fn role_of(c: &Connection, agent: &str) -> Result<Option<String>, StoreError> {
    c.query_row(
        "SELECT text FROM notes WHERE agent = ?1 AND kind = ?2",
        [agent, ROLE],
        |r| r.get(0),
    )
    .optional()
    .map_err(backend)
}

/// Whether another group than `group` has or shows the name `shown`.
fn name_taken(
    c: &Connection,
    ns: &Namespace,
    group: &str,
    shown: &str,
) -> Result<bool, StoreError> {
    let key = alias_key(shown);
    let mut stmt = c
        .prepare_cached("SELECT name, alias FROM work_groups WHERE namespace = ?1 AND name <> ?2")
        .map_err(backend)?;
    let rows = stmt
        .query_map(params![ns.as_str(), group], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .map_err(backend)?;
    for row in rows {
        let (name, alias) = row.map_err(backend)?;
        if name == key || alias.is_some_and(|a| alias_key(&a) == key) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What `change` would replace now.
fn before(c: &Connection, ns: &Namespace, change: &Change) -> Result<Before, StoreError> {
    let mut out = Before::default();
    for agent in change.agents() {
        // Removing one that is gone is already done.
        if !matches!(change, Change::RemoveMembers { .. }) && !is_agent(c, &identity(ns, agent))? {
            out.problem = Some(format!("there is no agent {agent}"));
        }
    }
    if let Change::SetRole { agent, .. } = change {
        out.role = Some(role_of(c, &identity(ns, agent))?.unwrap_or_default());
        return Ok(out);
    }
    let group = change.group().expect("every other change is of a group");
    let row: Option<(String, Option<String>)> = c
        .query_row(
            "SELECT description, alias FROM work_groups WHERE namespace = ?1 AND name = ?2",
            params![ns.as_str(), group],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(backend)?;
    let Some((description, alias)) = row else {
        if !matches!(change, Change::CreateGroup { .. }) {
            out.problem = Some(format!("there is no group {group}"));
        }
        return Ok(out);
    };
    match change {
        Change::CreateGroup { .. } => {
            out.problem = Some(format!("the group {group} already exists"));
        }
        Change::RenameGroup { shown_name, .. } => {
            out.shown_name = Some(alias.unwrap_or_default());
            if !shown_name.is_empty() && name_taken(c, ns, group, shown_name)? {
                out.problem = Some(format!("another group is called {shown_name}"));
            }
        }
        Change::DescribeGroup { .. } => out.description = Some(description),
        // Whether the group can take it depends on the others: `befores`.
        Change::AddNorm { .. } => {}
        Change::RewordNorm { norm, .. } | Change::RemoveNorm { norm, .. } => {
            out.norm = norms::text_of(c, ns, group, norm)?;
            if out.norm.is_none() {
                out.problem = Some(format!("{group} has no norm {norm}"));
            }
        }
        Change::AddMembers { members: who, .. } | Change::RemoveMembers { members: who, .. } => {
            let mut now = members(c, ns, group)?;
            now.retain(|m| who.contains(m));
            out.members = Some(now);
        }
        Change::DeleteGroup { .. } => {
            out.description = Some(description);
            out.members = Some(members(c, ns, group)?);
            let who: Option<(Option<String>, Option<String>)> = c
                .query_row(
                    "SELECT coordinator, substitute FROM group_coordinators
                     WHERE namespace = ?1 AND group_name = ?2",
                    params![ns.as_str(), group],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(backend)?;
            (out.coordinator, out.substitute) = who.unwrap_or_default();
            let mut stmt = c
                .prepare_cached(
                    "SELECT doc FROM tasks WHERE namespace = ?1 AND group_name = ?2 ORDER BY id",
                )
                .map_err(backend)?;
            let docs = stmt
                .query_map(params![ns.as_str(), group], |r| r.get::<_, String>(0))
                .map_err(backend)?;
            let mut open = Vec::new();
            for doc in docs {
                let task: Task = serde_json::from_str(&doc.map_err(backend)?).map_err(backend)?;
                if !task.state.is_final() {
                    open.push(OpenTask {
                        id: task.id,
                        title: task.title,
                    });
                }
            }
            out.open_tasks = Some(open);
        }
        Change::SetRole { .. } => unreachable!("handled above"),
    }
    Ok(out)
}

pub(super) fn befores(
    c: &Connection,
    ns: &Namespace,
    changes: &[Change],
) -> Result<Vec<Before>, StoreError> {
    let mut out: Vec<Before> = changes
        .iter()
        .map(|ch| before(c, ns, ch))
        .collect::<Result<_, _>>()?;
    norms::check(c, ns, changes, &mut out)?;
    Ok(out)
}

fn decode(doc: &str) -> Result<Proposal, StoreError> {
    serde_json::from_str(doc).map_err(backend)
}

fn save(c: &Connection, p: &Proposal) -> Result<(), StoreError> {
    let doc = serde_json::to_string(p).map_err(backend)?;
    c.execute(
        "INSERT INTO proposals (id, agent, state, created_at, doc) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(id) DO UPDATE SET state = excluded.state, doc = excluded.doc",
        params![
            p.id,
            p.agent.to_string(),
            p.state.as_str(),
            ts(p.created_at),
            doc
        ],
    )
    .map_err(backend)?;
    Ok(())
}

pub(super) fn all(c: &Connection) -> Result<Vec<Proposal>, StoreError> {
    let mut stmt = c
        .prepare_cached("SELECT doc FROM proposals ORDER BY created_at, id")
        .map_err(backend)?;
    let docs = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(backend)?;
    docs.map(|d| decode(&d.map_err(backend)?)).collect()
}

/// Closes the open proposal `id` as `state`. `None` if it is not open.
fn close(
    c: &Connection,
    id: &str,
    state: State,
    now: DateTime<Utc>,
    by: Option<&str>,
    note: Option<&str>,
) -> Result<Option<Proposal>, StoreError> {
    let doc: Option<String> = c
        .query_row(
            "SELECT doc FROM proposals WHERE id = ?1 AND state = 'open'",
            [id],
            |r| r.get(0),
        )
        .optional()
        .map_err(backend)?;
    let Some(doc) = doc else { return Ok(None) };
    let mut p = decode(&doc)?;
    p.state = state;
    p.decided_at = Some(now);
    p.decided_by = by.map(str::to_owned);
    p.note = note.filter(|n| !n.is_empty()).map(str::to_owned);
    save(c, &p)?;
    Ok(Some(p))
}

/// Keeps `new`, closes those it replaces and drops the old decided ones.
pub(super) fn add(
    c: &mut Connection,
    new: &Proposal,
    replaced: &[String],
    audit: &AuditEvent,
) -> Result<(), StoreError> {
    let tx = begin(c)?;
    for id in replaced {
        close(&tx, id, State::Replaced, new.created_at, None, None)?;
    }
    save(&tx, new)?;
    tx.execute(
        "DELETE FROM proposals WHERE (state NOT IN ('open', 'rejected') AND created_at < ?1)
            OR (state = 'rejected' AND created_at < ?2)",
        [
            ts(new.created_at - KEEP),
            ts(new.created_at - KEEP_REJECTED),
        ],
    )
    .map_err(backend)?;
    insert_audit(&tx, audit)?;
    tx.commit().map_err(backend)
}

pub(super) fn finish(
    c: &mut Connection,
    id: &str,
    state: State,
    by: Option<&str>,
    note: Option<&str>,
    audit: &AuditEvent,
) -> Result<Option<Proposal>, StoreError> {
    let tx = begin(c)?;
    let closed = close(&tx, id, state, audit.at, by, note)?;
    if closed.is_some() {
        insert_audit(&tx, audit)?;
        tx.commit().map_err(backend)?;
    }
    Ok(closed)
}

fn write_role(
    c: &Connection,
    agent: &str,
    text: &str,
    now: DateTime<Utc>,
    by: &str,
) -> Result<(), StoreError> {
    c.execute(
        "DELETE FROM notes WHERE agent = ?1 AND kind = ?2",
        [agent, ROLE],
    )
    .map_err(backend)?;
    if !text.is_empty() {
        c.execute(
            "INSERT INTO notes (agent, kind, text, updated_at, updated_by) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![agent, ROLE, text, ts(now), by],
        )
        .map_err(backend)?;
    }
    Ok(())
}

/// Applies `changes` (the proposal's own, or the operator's version of
/// them), all or none, if what is there is still `seen`. `Err(now)` when it
/// is not: nothing changed.
pub(super) fn approve(
    c: &mut Connection,
    p: &Proposal,
    changes: &[Change],
    seen: &[Before],
    audit: &AuditEvent,
) -> Result<Result<Proposal, Vec<Before>>, StoreError> {
    let tx = begin(c)?;
    let ns = p.namespace();
    let now = befores(&tx, ns, &p.changes())?;
    if now != seen {
        return Ok(Err(now));
    }
    let by = audit.actor.as_str();
    let Some(mut done) = close(&tx, &p.id, State::Approved, audit.at, Some(by), None)? else {
        return Err(StoreError::Conflict(format!("proposal {}", p.id)));
    };
    if changes != p.changes() {
        done.edited = Some(changes.to_vec());
        save(&tx, &done)?;
    }
    if let Some(problem) = befores(&tx, ns, changes)?
        .into_iter()
        .zip(changes)
        .find_map(|(b, c)| b.problem.filter(|_| c.is_norm()))
    {
        return Err(StoreError::Conflict(problem));
    }
    for change in changes {
        // An edit may name others: nothing goes in half done.
        let state = before(&tx, ns, change)?;
        if let Some(problem) = state.problem {
            return Err(StoreError::NotFound(problem));
        }
        let origin = Origin {
            source: Some(p.id.clone()),
            agent: p
                .items
                .iter()
                .any(|i| &i.change == change)
                .then(|| p.agent.to_string()),
        };
        apply(&tx, ns, change, &origin, audit)?;
    }
    insert_audit(&tx, audit)?;
    tx.commit().map_err(backend)?;
    Ok(Ok(done))
}

/// Makes one change; `origin` is where the words of a norm come from.
pub(super) fn apply(
    c: &Connection,
    ns: &Namespace,
    change: &Change,
    origin: &Origin,
    audit: &AuditEvent,
) -> Result<(), StoreError> {
    let (at, by) = (audit.at, audit.actor.as_str());
    let log = |action: AuditAction, subject: String| {
        insert_audit(c, &AuditEvent::new(at, action, subject, by))
    };
    let add = |group: &str, who: &[String]| -> Result<(), StoreError> {
        for agent in who {
            let n = c
                .execute(
                    "INSERT OR IGNORE INTO work_group_members (namespace, group_name, agent) VALUES (?1, ?2, ?3)",
                    params![ns.as_str(), group, identity(ns, agent)],
                )
                .map_err(backend)?;
            if n == 1 {
                log(
                    AuditAction::GroupMemberAdded,
                    format!("{ns}:{group} {agent}"),
                )?;
            }
        }
        Ok(())
    };
    match change {
        Change::CreateGroup {
            group,
            description,
            members,
        } => {
            c.execute(
                "INSERT INTO work_groups (namespace, name, description, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![ns.as_str(), group, description, ts(at)],
            )
            .map_err(backend)?;
            log(AuditAction::GroupCreated, format!("{ns}:{group}"))?;
            add(group, members)
        }
        Change::RenameGroup { group, shown_name } => {
            let alias = Some(shown_name.as_str()).filter(|a| !a.is_empty());
            c.execute(
                "UPDATE work_groups SET alias = ?3 WHERE namespace = ?1 AND name = ?2",
                params![ns.as_str(), group, alias],
            )
            .map_err(backend)?;
            log(
                AuditAction::GroupAliasChanged,
                format!("{ns}:{group} {shown_name}").trim_end().to_owned(),
            )
        }
        Change::DescribeGroup { group, description } => {
            c.execute(
                "UPDATE work_groups SET description = ?3 WHERE namespace = ?1 AND name = ?2",
                params![ns.as_str(), group, description],
            )
            .map_err(backend)?;
            log(AuditAction::GroupUpdated, format!("{ns}:{group}"))
        }
        Change::DeleteGroup { group } => {
            c.execute(
                "DELETE FROM work_groups WHERE namespace = ?1 AND name = ?2",
                params![ns.as_str(), group],
            )
            .map_err(backend)?;
            log(AuditAction::GroupDeleted, format!("{ns}:{group}"))
        }
        Change::AddMembers { group, members } => add(group, members),
        Change::RemoveMembers { group, members } => {
            for agent in members {
                let n = c
                    .execute(
                        "DELETE FROM work_group_members WHERE namespace = ?1 AND group_name = ?2 AND agent = ?3",
                        params![ns.as_str(), group, identity(ns, agent)],
                    )
                    .map_err(backend)?;
                if n == 1 {
                    log(
                        AuditAction::GroupMemberRemoved,
                        format!("{ns}:{group} {agent}"),
                    )?;
                }
            }
            Ok(())
        }
        Change::SetRole { agent, role } => {
            write_role(c, &identity(ns, agent), role, at, by)?;
            log(AuditAction::RoleChanged, identity(ns, agent))
        }
        Change::AddNorm { group, text } => {
            let id = norms::insert(c, ns, group, text, origin, audit)?;
            log(AuditAction::NormAdded, format!("{ns}:{group} {id}"))
        }
        Change::RewordNorm { group, norm, text } => {
            norms::reword(c, ns, group, norm, text, origin, audit)?;
            log(AuditAction::NormChanged, format!("{ns}:{group} {norm}"))
        }
        Change::RemoveNorm { group, norm } => {
            norms::remove(c, ns, group, norm)?;
            log(AuditAction::NormRemoved, format!("{ns}:{group} {norm}"))
        }
    }
}

pub(super) fn roles(c: &Connection) -> Result<Vec<Role>, StoreError> {
    let mut stmt = c
        .prepare_cached(
            "SELECT agent, text, updated_at, updated_by FROM notes
             WHERE agent IS NOT NULL AND kind = ?1 ORDER BY agent",
        )
        .map_err(backend)?;
    let rows = stmt
        .query_map([ROLE], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                parse_ts(&r.get::<_, String>(2)?)?,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(backend)?;
    rows.map(|r| {
        let (agent, text, updated_at, updated_by) = r.map_err(backend)?;
        Ok(Role {
            agent: AgentIdentity::parse(&agent).map_err(backend)?,
            text,
            updated_at,
            updated_by,
        })
    })
    .collect()
}

/// Sets an agent's role; empty for none. `false` if it was already so.
pub(super) fn set_role(
    c: &mut Connection,
    agent: &AgentIdentity,
    text: &str,
    audit: &AuditEvent,
) -> Result<bool, StoreError> {
    let tx = begin(c)?;
    let id = agent.to_string();
    if !is_agent(&tx, &id)? {
        return Err(StoreError::NotFound(format!("agent {agent}")));
    }
    if role_of(&tx, &id)?.unwrap_or_default() == text {
        return Ok(false);
    }
    write_role(&tx, &id, text, audit.at, &audit.actor)?;
    insert_audit(&tx, audit)?;
    tx.commit().map_err(backend)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::super::sqlite::{MIGRATIONS, SqliteStore};
    use super::*;
    use crate::domain::proposal::Item;
    use crate::ports::{ProposalStore, Store};

    fn count(c: &Connection, table: &str) -> i64 {
        c.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    const DATA: &str = "
        INSERT INTO namespaces (name, description, created_at) VALUES ('team', '', '2026-01-01T00:00:00+00:00');
        INSERT INTO agents (id, namespace, agent_id, token_id, token_hash, credential_generation, enabled, created_at)
            VALUES ('team:ann', 'team', 'ann', 't1', 'h', 1, 0, '2026-01-01T00:00:00+00:00'),
                   ('team:bob', 'team', 'bob', 't2', 'h', 1, 1, '2026-01-01T00:00:00+00:00');
        INSERT INTO work_groups (namespace, name, description, created_at)
            VALUES ('team', 'ops', 'Deploys', '2026-01-01T00:00:00+00:00');
        INSERT INTO work_group_members (namespace, group_name, agent) VALUES ('team', 'ops', 'team:ann');";

    #[test]
    fn the_migration_only_adds_and_the_previous_version_still_works_on_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("k.db");
        let before = MIGRATIONS
            .iter()
            .position(|m| m.contains("CREATE TABLE proposals"))
            .unwrap();
        let schema = |c: &Connection| -> Vec<String> {
            let mut stmt = c
                .prepare("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name")
                .unwrap();
            let rows = stmt.query_map([], |r| r.get(0)).unwrap();
            rows.collect::<Result<_, _>>().unwrap()
        };
        let old = {
            let c = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..before] {
                c.execute_batch(sql).unwrap();
            }
            c.pragma_update(None, "user_version", before as i64)
                .unwrap();
            c.execute_batch(DATA).unwrap();
            schema(&c)
        };
        let s = SqliteStore::open(&path).unwrap();
        assert_eq!(s.groups().unwrap()[0].1.description, "Deploys");
        let ann = AgentIdentity::parse("team:ann").unwrap();
        let audit = AuditEvent::new(
            DateTime::UNIX_EPOCH,
            AuditAction::RoleChanged,
            "team:ann",
            "admin",
        );
        assert!(s.set_role(&ann, "Deploys", &audit).unwrap());
        assert!(!s.set_role(&ann, "Deploys", &audit).unwrap());
        drop(s);
        // What the previous version does: it has fewer migrations than
        // `user_version` says, runs none, and deletes agents and groups.
        let c = Connection::open(&path).unwrap();
        c.pragma_update(None, "foreign_keys", "ON").unwrap();
        let new = schema(&c);
        assert!(old.iter().all(|s| new.contains(s)), "nothing old changed");
        assert_eq!(count(&c, "notes"), 1);
        c.execute("DELETE FROM agents WHERE id = 'team:ann'", [])
            .unwrap();
        c.execute("DELETE FROM work_groups", []).unwrap();
        assert_eq!(count(&c, "notes"), 0, "the role goes with its agent");
        drop(c);
        assert!(
            SqliteStore::open(&path)
                .unwrap()
                .roles()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_problem_in_one_change_leaves_all_undone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("k.db");
        let s = SqliteStore::open(&path).unwrap();
        Connection::open(&path)
            .unwrap()
            .execute_batch(DATA)
            .unwrap();
        let ns = Namespace::parse("team").unwrap();
        let role = |agent: &str| Change::SetRole {
            agent: agent.into(),
            role: "Deploys".into(),
        };
        let describe = Change::DescribeGroup {
            group: "ops".into(),
            description: "New".into(),
        };
        let changes = vec![describe, role("bob")];
        let seen = s.befores(&ns, &changes).unwrap();
        let items = changes.iter().cloned().zip(seen.clone());
        let p = Proposal::new(
            "pr-1".into(),
            AgentIdentity::parse("team:bob").unwrap(),
            "why".into(),
            items
                .map(|(change, before)| Item { change, before })
                .collect(),
            DateTime::UNIX_EPOCH,
        );
        let audit = |action| AuditEvent::new(DateTime::UNIX_EPOCH, action, "pr-1", "admin");
        s.add_proposal(&p, &[], &audit(AuditAction::ProposalCreated))
            .unwrap();
        // The operator's version names an agent that does not exist.
        let edited = vec![changes[0].clone(), role("nobody")];
        let approve = AuditAction::ProposalApproved;
        assert!(
            s.approve_proposal(&p, &edited, &seen, &audit(approve))
                .is_err()
        );
        assert_eq!(s.groups().unwrap()[0].1.description, "Deploys");
        assert!(s.roles().unwrap().is_empty());
        assert_eq!(s.proposals().unwrap()[0].state, State::Open);
        assert_eq!(s.recent_events(10).unwrap().len(), 1, "only the proposal");

        // What it replaces changed after the operator saw it.
        s.update_group(
            &ns,
            &koine_protocol::GroupName::parse("ops").unwrap(),
            "Edited",
        )
        .unwrap();
        let now = s
            .approve_proposal(&p, &changes, &seen, &audit(approve))
            .unwrap()
            .unwrap_err();
        assert_eq!(now[0].description.as_deref(), Some("Edited"));
        assert!(s.roles().unwrap().is_empty());

        let done = s.approve_proposal(&p, &changes, &now, &audit(approve));
        assert_eq!(done.unwrap().unwrap().state, State::Approved);
        assert_eq!(s.roles().unwrap()[0].text, "Deploys");
        assert!(
            s.approve_proposal(
                &p,
                &changes,
                &s.befores(&ns, &changes).unwrap(),
                &audit(approve)
            )
            .is_err(),
            "once"
        );
    }

    #[test]
    fn audit_actions_of_a_newer_version_do_not_hide_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("k.db");
        let s = SqliteStore::open(&path).unwrap();
        let event = AuditEvent::new(DateTime::UNIX_EPOCH, AuditAction::GroupCreated, "x", "a");
        s.record_event(&event).unwrap();
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "INSERT INTO audit_events (at, action, subject, actor)
                 VALUES ('2026-01-01T00:00:00+00:00', 'from_the_future', 'x', 'a')",
            )
            .unwrap();
        assert_eq!(s.recent_events(10).unwrap(), [event]);
    }
}
