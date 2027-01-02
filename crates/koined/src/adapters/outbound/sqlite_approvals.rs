//! SQL queries for approval management, pending requests and decisions.

use chrono::{DateTime, Utc};
use koine_protocol::approval::{
    ApprovalManagement, ApprovalMessage, ApprovalRequest, OPEN_TOOL, PUSH_TOOL, SignedApproval,
    cover_credentials,
};
use koine_protocol::{AgentIdentity, MessageId};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use super::sqlite::{backend, insert_audit, ts};
use crate::domain::approval::ApprovalStatus;
use crate::domain::audit::AuditEvent;
use crate::ports::StoreError;

pub(super) const MIGRATION: &str = "
CREATE TABLE approval_management (
    peer          TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    conversation  TEXT NOT NULL,
    managed       INTEGER NOT NULL,
    PRIMARY KEY (peer, conversation)
);
CREATE TABLE tool_approvals (
    id            TEXT PRIMARY KEY,
    peer          TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    conversation  TEXT NOT NULL,
    expires_at    TEXT NOT NULL,
    request       TEXT NOT NULL,
    decision      TEXT,
    cancelled     INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX tool_approvals_expiry ON tool_approvals(expires_at);
CREATE INDEX tool_approvals_peer ON tool_approvals(peer, conversation);
";

/// `approval_digests` recognises a repeated request whose text is no longer
/// kept, in its own table so that no older one changes;
/// `housekeeping` holds the one-time jobs already done.
pub(super) const CLEARING_MIGRATION: &str = "
CREATE TABLE approval_digests (
    id      TEXT PRIMARY KEY REFERENCES tool_approvals(id) ON DELETE CASCADE,
    digest  TEXT NOT NULL
);
CREATE TABLE housekeeping (
    job      TEXT PRIMARY KEY,
    done_at  TEXT NOT NULL
);
";

/// The one-time rebuild that removes what older versions deleted without
/// overwriting.
const REBUILD: &str = "rebuild_after_unshredded_approvals";

fn digest(payload: &str) -> String {
    hex::encode(Sha256::digest(payload))
}

/// Removes from the kept requests what nobody needs any more. Runs inside
/// every change to them, periodically and on start.
///
/// - Once answered or withdrawn, the command and directory go. The decision
///   stays until the request expires, for a client that asks late.
/// - Once expired, the whole row goes.
/// - An approved push keeps its text until the push is recorded, at most an
///   hour past its expiry: koined compares it with what was pushed.
pub(super) fn settle(tx: &Connection, now: DateTime<Utc>) -> Result<(), StoreError> {
    struct Row {
        id: String,
        request: String,
        decision: Option<String>,
        withdrawn: bool,
        expired: bool,
        long_expired: bool,
    }
    let rows = tx
        .prepare(
            "SELECT id, request, decision, cancelled <> 0, expires_at <= ?1, expires_at <= ?2
             FROM tool_approvals
             WHERE decision IS NOT NULL OR cancelled <> 0 OR expires_at <= ?1",
        )
        .and_then(|mut s| {
            s.query_map(
                params![ts(now), ts(now - chrono::Duration::hours(1))],
                |r| {
                    Ok(Row {
                        id: r.get(0)?,
                        request: r.get(1)?,
                        decision: r.get(2)?,
                        withdrawn: r.get(3)?,
                        expired: r.get(4)?,
                        long_expired: r.get(5)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(backend)?;
    for row in rows {
        let request = serde_json::from_str::<ApprovalRequest>(&row.request).ok();
        let approved = row
            .decision
            .as_deref()
            .and_then(|d| serde_json::from_str::<SignedApproval>(d).ok())
            .is_some_and(|s| matches!(s.message, ApprovalMessage::Decision(d) if d.approved));
        let push = approved
            && !row.withdrawn
            && !row.long_expired
            && request.as_ref().is_some_and(|r| r.tool == PUSH_TOOL);
        // A row nobody can read serves nobody.
        let Some(mut kept) = request.filter(|_| push || !row.expired) else {
            tx.execute("DELETE FROM tool_approvals WHERE id = ?1", [&row.id])
                .map_err(backend)?;
            continue;
        };
        kept.cwd.clear();
        kept.summary = if push {
            cover_credentials(&kept.summary)
        } else {
            String::new()
        };
        let kept = serde_json::to_string(&kept).map_err(backend)?;
        if kept != row.request {
            // Of the request as it came, not of what is left of it.
            tx.execute(
                "INSERT OR IGNORE INTO approval_digests (id, digest) VALUES (?1, ?2)",
                params![row.id, digest(&row.request)],
            )
            .map_err(backend)?;
            tx.execute(
                "UPDATE tool_approvals SET request = ?2 WHERE id = ?1",
                params![row.id, kept],
            )
            .map_err(backend)?;
        }
    }
    Ok(())
}

/// [`settle`] on its own.
pub(super) fn sweep(c: &mut Connection, now: DateTime<Utc>) -> Result<(), StoreError> {
    let tx = c.transaction().map_err(backend)?;
    settle(&tx, now)?;
    tx.commit().map_err(backend)
}

/// Moves the write-ahead log into the database and empties it: it holds
/// pages as they were before the last changes. `false` while another
/// process reads the database; it is never waited for.
pub(super) fn empty_log(c: &Connection) -> Result<bool, StoreError> {
    c.busy_timeout(std::time::Duration::ZERO).map_err(backend)?;
    let busy = c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
        r.get::<_, i64>(0)
    });
    c.busy_timeout(super::sqlite::BUSY).map_err(backend)?;
    Ok(busy.map_err(backend)? == 0)
}

/// Rewrites the whole file once, as versions before this one deleted
/// requests without overwriting them. It is marked done only when it
/// succeeds. `false` if it already was.
pub(super) fn rebuild_once(c: &Connection, now: DateTime<Utc>) -> Result<bool, StoreError> {
    let done: bool = c
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM housekeeping WHERE job = ?1)",
            [REBUILD],
            |r| r.get(0),
        )
        .map_err(backend)?;
    if done {
        return Ok(false);
    }
    c.execute_batch("VACUUM").map_err(backend)?;
    if !empty_log(c)? {
        return Err(StoreError::Conflict(
            "another process is reading the database".into(),
        ));
    }
    c.execute(
        "INSERT INTO housekeeping (job, done_at) VALUES (?1, ?2)",
        params![REBUILD, ts(now)],
    )
    .map_err(backend)?;
    Ok(true)
}

const ACTIVE: &str =
    "cancelled = 0 AND EXISTS (SELECT 1 FROM agents WHERE id = peer AND enabled = 1)";

pub(super) fn management(
    c: &Connection,
    agent: &AgentIdentity,
) -> Result<ApprovalManagement, StoreError> {
    let mut statement = c
        .prepare("SELECT conversation, managed FROM approval_management WHERE peer = ?1")
        .map_err(backend)?;
    let rows = statement
        .query_map([agent.to_string()], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
        })
        .map_err(backend)?;
    let mut policy = ApprovalManagement::default();
    for row in rows {
        let (conversation, managed) = row.map_err(backend)?;
        if conversation.is_empty() {
            policy.managed = managed;
        } else {
            policy.conversations.insert(conversation, managed);
        }
    }
    Ok(policy)
}

pub(super) fn set_management(
    c: &mut Connection,
    agent: &AgentIdentity,
    conversation: Option<&str>,
    managed: bool,
    audit: &AuditEvent,
) -> Result<(), StoreError> {
    let peer = agent.to_string();
    let tx = c.transaction().map_err(backend)?;
    let Some(enabled) = tx
        .query_row("SELECT enabled FROM agents WHERE id = ?1", [&peer], |r| {
            r.get::<_, bool>(0)
        })
        .optional()
        .map_err(backend)?
    else {
        return Err(StoreError::NotFound(format!("agent {agent}")));
    };
    if !enabled {
        return Err(StoreError::Conflict(format!("disabled agent {agent}")));
    }
    if conversation.is_none() {
        tx.execute("DELETE FROM approval_management WHERE peer = ?1", [&peer])
            .map_err(backend)?;
    }
    tx.execute(
        "INSERT INTO approval_management (peer, conversation, managed) VALUES (?1, ?2, ?3)
         ON CONFLICT(peer, conversation) DO UPDATE SET managed = excluded.managed",
        params![peer, conversation.unwrap_or_default(), managed],
    )
    .map_err(backend)?;
    if !managed {
        tx.execute(
            "UPDATE tool_approvals SET cancelled = 1
             WHERE peer = ?1 AND (?2 IS NULL OR conversation = ?2) AND expires_at > ?3",
            params![peer, conversation, ts(audit.at)],
        )
        .map_err(backend)?;
        settle(&tx, audit.at)?;
    }
    insert_audit(&tx, audit)?;
    tx.commit().map_err(backend)
}

pub(super) fn begin(
    c: &mut Connection,
    request: &ApprovalRequest,
    audit: &AuditEvent,
) -> Result<bool, StoreError> {
    let peer = request.agent.to_string();
    let tx = c.transaction().map_err(backend)?;
    // An integration push, or a session to open, is always the operator's to
    // approve, whatever the agent's management.
    if ![PUSH_TOOL, OPEN_TOOL].contains(&request.tool.as_str())
        && !management(&tx, &request.agent)?.manages(&request.conversation)
    {
        return Ok(false);
    }
    let expires = ts(request.expires_at);
    settle(&tx, audit.at)?;
    let existing = tx
        .query_row(
            "SELECT request, cancelled, digest FROM tool_approvals
             LEFT JOIN approval_digests USING (id) WHERE id = ?1 AND peer = ?2",
            params![request.id.as_str(), peer],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)? != 0,
                    r.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()
        .map_err(backend)?;
    let payload = if request.tool == PUSH_TOOL {
        let summary = cover_credentials(&request.summary);
        serde_json::to_string(&ApprovalRequest {
            summary,
            ..request.clone()
        })
    } else {
        serde_json::to_string(request)
    }
    .map_err(backend)?;
    if let Some((saved, cancelled, original)) = existing {
        let same = original.map_or_else(|| saved == payload, |d| d == digest(&payload));
        return Ok(!cancelled && same);
    }
    let added = tx.execute(
        "INSERT OR IGNORE INTO tool_approvals (id, peer, conversation, expires_at, request)
         SELECT ?1, ?2, ?3, ?4, ?5 WHERE EXISTS (SELECT 1 FROM agents WHERE id = ?2 AND enabled = 1)
         AND (SELECT COUNT(*) FROM tool_approvals WHERE peer = ?2 AND cancelled = 0 AND decision IS NULL) < 32",
        params![request.id.as_str(), peer, request.conversation, expires, payload],
    ).map_err(backend)?;
    if added == 1 {
        insert_audit(&tx, audit)?;
    }
    tx.commit().map_err(backend)?;
    Ok(added == 1)
}

pub(super) fn status(
    c: &Connection,
    agent: &AgentIdentity,
    id: &MessageId,
    now: DateTime<Utc>,
) -> Result<ApprovalStatus, StoreError> {
    let row = c.query_row(
        &format!("SELECT decision FROM tool_approvals WHERE id = ?1 AND peer = ?2 AND expires_at > ?3 AND {ACTIVE}"),
        params![id.as_str(), agent.to_string(), ts(now)], |row| row.get::<_, Option<String>>(0),
    ).optional().map_err(backend)?;
    match row {
        None => Ok(ApprovalStatus::Unavailable),
        Some(None) => Ok(ApprovalStatus::Pending),
        Some(Some(decision)) => Ok(ApprovalStatus::Decided(
            serde_json::from_str(&decision).map_err(backend)?,
        )),
    }
}

pub(super) fn pending(
    c: &Connection,
    now: DateTime<Utc>,
) -> Result<Vec<ApprovalRequest>, StoreError> {
    let mut stmt = c
        .prepare(&format!(
            "SELECT request FROM tool_approvals
        WHERE expires_at > ?1 AND decision IS NULL AND {ACTIVE} ORDER BY expires_at, id LIMIT 200"
        ))
        .map_err(backend)?;
    let rows = stmt
        .query_map([ts(now)], |r| r.get::<_, String>(0))
        .map_err(backend)?;
    rows.map(|row| serde_json::from_str(&row.map_err(backend)?).map_err(backend))
        .collect()
}

pub(super) fn pending_one(
    c: &Connection,
    id: &MessageId,
    now: DateTime<Utc>,
) -> Result<Option<ApprovalRequest>, StoreError> {
    c.query_row(
        &format!("SELECT request FROM tool_approvals WHERE id = ?1 AND expires_at > ?2 AND decision IS NULL AND {ACTIVE}"),
        params![id.as_str(), ts(now)], |row| row.get::<_, String>(0),
    ).optional().map_err(backend)?.map(|s| serde_json::from_str(&s).map_err(backend)).transpose()
}

pub(super) fn decide(
    c: &mut Connection,
    id: &MessageId,
    signed: &SignedApproval,
    audit: &AuditEvent,
) -> Result<bool, StoreError> {
    let tx = c.transaction().map_err(backend)?;
    let updated = tx
        .execute(
            &format!(
                "UPDATE tool_approvals SET decision = ?1
         WHERE id = ?2 AND expires_at > ?3 AND decision IS NULL AND {ACTIVE}"
            ),
            params![
                serde_json::to_string(signed).map_err(backend)?,
                id.as_str(),
                ts(audit.at)
            ],
        )
        .map_err(backend)?;
    if updated != 1 {
        return Ok(false);
    }
    settle(&tx, audit.at)?;
    insert_audit(&tx, audit)?;
    tx.commit().map_err(backend)?;
    Ok(true)
}

pub(super) fn cancel(
    c: &mut Connection,
    agent: &AgentIdentity,
    id: &MessageId,
    audit: &AuditEvent,
) -> Result<bool, StoreError> {
    let tx = c.transaction().map_err(backend)?;
    let updated = tx
        .execute(
            "UPDATE tool_approvals SET cancelled = 1
             WHERE id = ?1 AND peer = ?2 AND expires_at > ?3 AND decision IS NULL AND cancelled = 0",
            params![id.as_str(), agent.to_string(), ts(audit.at)],
        )
        .map_err(backend)?;
    if updated != 1 {
        return Ok(false);
    }
    settle(&tx, audit.at)?;
    insert_audit(&tx, audit)?;
    tx.commit().map_err(backend)?;
    Ok(true)
}

/// The agent's decided request `id` with its decision, used up: a second
/// call finds nothing.
pub(super) fn take(
    c: &mut Connection,
    agent: &AgentIdentity,
    id: &MessageId,
) -> Result<Option<(ApprovalRequest, SignedApproval)>, StoreError> {
    let tx = c.transaction().map_err(backend)?;
    let row = tx
        .query_row(
            &format!(
                "SELECT request, decision FROM tool_approvals
                 WHERE id = ?1 AND peer = ?2 AND decision IS NOT NULL AND {ACTIVE}"
            ),
            params![id.as_str(), agent.to_string()],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(backend)?;
    let Some((request, decision)) = row else {
        return Ok(None);
    };
    // 2: used, no longer active.
    tx.execute(
        "UPDATE tool_approvals SET cancelled = 2 WHERE id = ?1 AND cancelled = 0",
        [id.as_str()],
    )
    .map_err(backend)?;
    // Expiry is the periodic pass's: only what is used up matters here.
    settle(&tx, DateTime::UNIX_EPOCH)?;
    tx.commit().map_err(backend)?;
    Ok(Some((
        serde_json::from_str(&request).map_err(backend)?,
        serde_json::from_str(&decision).map_err(backend)?,
    )))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use chrono::{Duration, TimeZone};
    use koine_protocol::SigningKey;
    use koine_protocol::approval::{ApprovalDecision, push_summary};

    use super::super::sqlite::{MIGRATIONS, SqliteStore};
    use super::*;
    use crate::domain::audit::AuditAction;
    use crate::ports::Store;

    const SECRET: &str = "hunter2-in-a-command";
    const PLACE: &str = "secret-project-folder";

    fn t0() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap()
    }

    fn agent() -> AgentIdentity {
        AgentIdentity::parse("team:ann").unwrap()
    }

    fn id(s: &str) -> MessageId {
        MessageId::parse(s).unwrap()
    }

    fn request(name: &str, tool: &str, summary: &str) -> ApprovalRequest {
        ApprovalRequest {
            id: id(name),
            agent: agent(),
            conversation: "c1".into(),
            tool: tool.into(),
            summary: summary.into(),
            truncated: false,
            cwd: format!("/srv/{PLACE}"),
            expires_at: t0() + Duration::minutes(5),
            detail: None,
            questions: Vec::new(),
            asked_at: None,
            ring_at: None,
        }
    }

    fn command(name: &str) -> ApprovalRequest {
        request(name, "run_command", &format!("deploy --password {SECRET}"))
    }

    fn event(at: DateTime<Utc>) -> AuditEvent {
        AuditEvent {
            at,
            action: AuditAction::ToolApprovalRequested,
            subject: "s".into(),
            actor: "a".into(),
        }
    }

    fn answer(name: &str, approved: bool) -> SignedApproval {
        SignedApproval::new(
            ApprovalMessage::Decision(ApprovalDecision {
                id: id(name),
                agent: agent(),
                approved,
                reason: Some("because-of-this".into()),
                answers: Default::default(),
            }),
            &SigningKey::from_bytes(&[7; 32]),
        )
    }

    fn enroll(c: &Connection) {
        c.execute_batch(
            "INSERT INTO namespaces VALUES ('team', '', '2026-01-01T00:00:00Z');
             INSERT INTO agents (id, namespace, agent_id, token_id, token_hash, created_at)
             VALUES ('team:ann', 'team', 'ann', 't', 'h', '2026-01-01T00:00:00Z');",
        )
        .unwrap();
    }

    fn open(dir: &Path) -> SqliteStore {
        SqliteStore::open(&dir.join("koined.db")).unwrap()
    }

    /// A store on disk with one enrolled agent, managed.
    fn fresh(dir: &Path) -> SqliteStore {
        let store = open(dir);
        store
            .with(|c| {
                enroll(c);
                Ok(())
            })
            .unwrap();
        store
            .set_approval_management(&agent(), None, true, &event(t0()))
            .unwrap();
        store
    }

    /// Whether any of the database's files holds `what`.
    fn on_disk(dir: &Path, what: &str) -> bool {
        std::fs::read_dir(dir).unwrap().any(|f| {
            std::fs::read(f.unwrap().path())
                .unwrap()
                .windows(what.len())
                .any(|w| w == what.as_bytes())
        })
    }

    #[test]
    fn an_answer_forgets_the_command_and_keeps_the_decision() {
        for approved in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let store = fresh(dir.path());
            let asked = command("one");
            assert!(store.begin_approval(&asked, &event(t0())).unwrap());
            assert!(on_disk(dir.path(), SECRET), "the test can see it");

            assert!(
                store
                    .decide_approval(&id("one"), &answer("one", approved), &event(t0()))
                    .unwrap()
            );
            assert!(!on_disk(dir.path(), SECRET));
            assert!(!on_disk(dir.path(), PLACE));

            // Late or repeated, the client still gets it.
            assert!(store.begin_approval(&asked, &event(t0())).unwrap());
            assert!(!on_disk(dir.path(), SECRET), "a repeat stores nothing");
            let status = store.approval_status(&agent(), &id("one"), t0()).unwrap();
            let ApprovalStatus::Decided(signed) = status else {
                panic!("no decision")
            };
            signed
                .verify(&SigningKey::from_bytes(&[7; 32]).public_key())
                .unwrap();
            // Another command cannot take its place.
            let other = request("one", "run_command", "rm -r build");
            assert!(!store.begin_approval(&other, &event(t0())).unwrap());
            // It is answered once.
            assert!(store.pending_approval(&id("one"), t0()).unwrap().is_none());
            assert!(
                !store
                    .decide_approval(&id("one"), &answer("one", !approved), &event(t0()))
                    .unwrap()
            );
        }
    }

    #[test]
    fn a_withdrawn_request_forgets_its_command() {
        let dir = tempfile::tempdir().unwrap();
        let store = fresh(dir.path());
        for name in ["one", "two"] {
            assert!(store.begin_approval(&command(name), &event(t0())).unwrap());
        }
        assert!(
            store
                .cancel_approval(&agent(), &id("one"), &event(t0()))
                .unwrap()
        );
        assert!(on_disk(dir.path(), SECRET), "the other still waits");
        let waiting = store.pending_approvals(t0()).unwrap();
        assert_eq!(waiting, [command("two")]);
        store
            .set_approval_management(&agent(), None, false, &event(t0()))
            .unwrap();
        assert!(!on_disk(dir.path(), SECRET));
        assert!(
            !store.begin_approval(&command("one"), &event(t0())).unwrap(),
            "a withdrawn request does not come back"
        );
    }

    #[test]
    fn an_expired_request_goes_without_waiting_for_another() {
        let dir = tempfile::tempdir().unwrap();
        let store = fresh(dir.path());
        for name in ["asked", "answered"] {
            assert!(store.begin_approval(&command(name), &event(t0())).unwrap());
        }
        assert!(
            store
                .decide_approval(&id("answered"), &answer("answered", false), &event(t0()))
                .unwrap()
        );
        let before = t0() + Duration::minutes(4);
        store.settle_approvals(before).unwrap();
        assert_eq!(store.pending_approvals(before).unwrap().len(), 1);
        assert!(on_disk(dir.path(), "because-of-this"), "still to be read");

        store.settle_approvals(t0() + Duration::minutes(5)).unwrap();
        for gone in [SECRET, PLACE, "because-of-this"] {
            assert!(!on_disk(dir.path(), gone), "{gone}");
        }
    }

    #[test]
    fn a_restart_clears_what_a_stop_left() {
        let dir = tempfile::tempdir().unwrap();
        let store = fresh(dir.path());
        assert!(store.clean_old_approvals(t0()).unwrap());
        assert!(store.begin_approval(&command("one"), &event(t0())).unwrap());
        drop(store);
        let store = open(dir.path());
        assert!(!store.clean_old_approvals(t0()).unwrap(), "rebuilt once");
        assert_eq!(store.pending_approvals(t0()).unwrap(), [command("one")]);
        drop(store);
        let store = open(dir.path());
        store
            .clean_old_approvals(t0() + Duration::hours(1))
            .unwrap();
        store.settle_approvals(t0() + Duration::hours(1)).unwrap();
        assert!(!on_disk(dir.path(), SECRET));
    }

    #[test]
    fn an_approved_push_keeps_its_text_until_used_or_an_hour() {
        let dir = tempfile::tempdir().unwrap();
        let store = fresh(dir.path());
        let commit = "a".repeat(40);
        let text = push_summary(
            "t1",
            "A title to find",
            &commit,
            "https://ana:t0ken@example.com/shop.git",
            "main",
        );
        for name in ["used", "late", "denied"] {
            let push = request(name, PUSH_TOOL, &text);
            assert!(store.begin_approval(&push, &event(t0())).unwrap());
            assert!(!on_disk(dir.path(), "t0ken"), "never stored");
            assert!(
                store
                    .decide_approval(&id(name), &answer(name, name != "denied"), &event(t0()))
                    .unwrap()
            );
            assert!(store.begin_approval(&push, &event(t0())).unwrap(), "{name}");
        }
        assert!(!on_disk(dir.path(), PLACE));
        let (kept, _) = store.take_approval(&agent(), &id("used")).unwrap().unwrap();
        assert_eq!(kept.summary, cover_credentials(&text));
        assert!(
            store
                .take_approval(&agent(), &id("used"))
                .unwrap()
                .is_none()
        );
        let (kept, _) = store
            .take_approval(&agent(), &id("denied"))
            .unwrap()
            .unwrap();
        assert_eq!(kept.summary, "", "a denied push needs no text");

        store
            .settle_approvals(t0() + Duration::minutes(64))
            .unwrap();
        assert!(on_disk(dir.path(), "A title to find"));
        store
            .settle_approvals(t0() + Duration::minutes(65))
            .unwrap();
        assert!(!on_disk(dir.path(), "A title to find"));
    }

    /// A database as 0.32.0 leaves it: settled requests with their
    /// commands, and traces of deleted ones.
    fn old_database(dir: &Path) {
        let c = Connection::open(dir.join("koined.db")).unwrap();
        c.pragma_update(None, "secure_delete", "OFF").unwrap();
        let before = MIGRATIONS
            .iter()
            .position(|m| m.contains("CREATE TABLE approval_digests"))
            .unwrap();
        for sql in &MIGRATIONS[..before] {
            c.execute_batch(sql).unwrap();
        }
        c.pragma_update(None, "user_version", before as i64)
            .unwrap();
        enroll(&c);
        c.execute(
            "INSERT INTO approval_management (peer, conversation, managed) VALUES ('team:ann', '', 1)",
            [],
        )
        .unwrap();
        let add = |name: &str, decision: Option<&SignedApproval>| {
            c.execute(
                "INSERT INTO tool_approvals (id, peer, conversation, expires_at, request, decision)
                 VALUES (?1, 'team:ann', 'c1', ?2, ?3, ?4)",
                params![
                    name,
                    ts(t0() + Duration::minutes(5)),
                    serde_json::to_string(&command(name)).unwrap(),
                    decision.map(|d| serde_json::to_string(d).unwrap()),
                ],
            )
            .unwrap();
        };
        for i in 0..40 {
            add(&format!("deleted-{i}"), None);
        }
        c.execute("DELETE FROM tool_approvals", []).unwrap();
        add("answered", Some(&answer("answered", true)));
    }

    #[test]
    fn the_first_start_cleans_an_older_database() {
        let dir = tempfile::tempdir().unwrap();
        old_database(dir.path());
        assert!(on_disk(dir.path(), "deleted-7"), "traces of a deleted one");
        assert!(on_disk(dir.path(), SECRET));

        let store = open(dir.path());
        assert!(store.clean_old_approvals(t0()).unwrap());
        store.settle_approvals(t0()).unwrap();
        for gone in [SECRET, PLACE, "deleted-7"] {
            assert!(!on_disk(dir.path(), gone), "{gone}");
        }
        assert!(matches!(
            store
                .approval_status(&agent(), &id("answered"), t0())
                .unwrap(),
            ApprovalStatus::Decided(_)
        ));
        assert!(
            store
                .begin_approval(&command("answered"), &event(t0()))
                .unwrap()
        );
    }

    #[test]
    fn a_rebuild_that_fails_is_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        old_database(dir.path());
        let store = open(dir.path());
        // A backup in the middle of its reading.
        let reader = Connection::open(dir.path().join("koined.db")).unwrap();
        reader
            .execute_batch("BEGIN; SELECT COUNT(*) FROM tool_approvals;")
            .unwrap();
        assert!(store.clean_old_approvals(t0()).is_err());
        // koined works meanwhile, without waiting for it.
        store.settle_approvals(t0()).unwrap();
        assert!(
            store
                .begin_approval(&command("answered"), &event(t0()))
                .unwrap()
        );

        reader.execute_batch("COMMIT").unwrap();
        assert!(store.clean_old_approvals(t0()).unwrap());
        assert!(!store.clean_old_approvals(t0()).unwrap());
        drop(reader);
        store.settle_approvals(t0()).unwrap();
        assert!(!on_disk(dir.path(), SECRET));
    }
}
