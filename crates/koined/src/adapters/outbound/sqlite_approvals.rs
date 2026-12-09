//! SQL queries for approval management, pending requests and decisions.

use chrono::{DateTime, Utc};
use koine_protocol::approval::{ApprovalManagement, ApprovalRequest, SignedApproval};
use koine_protocol::{AgentIdentity, MessageId};
use rusqlite::{Connection, OptionalExtension, params};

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
    // An integration push is always the operator's to approve, whatever
    // the agent's management.
    if request.tool != koine_protocol::approval::PUSH_TOOL
        && !management(&tx, &request.agent)?.manages(&request.conversation)
    {
        return Ok(false);
    }
    let expires = ts(request.expires_at);
    let now = ts(audit.at);
    // A decision stays an hour past its request's expiry, so the push it
    // approved can still be recorded.
    tx.execute(
        "DELETE FROM tool_approvals WHERE expires_at <= ?1 AND (decision IS NULL OR expires_at <= ?2)",
        params![&now, ts(audit.at - chrono::Duration::hours(1))],
    )
    .map_err(backend)?;
    let existing = tx
        .query_row(
            "SELECT request, cancelled FROM tool_approvals WHERE id = ?1 AND peer = ?2",
            params![request.id.as_str(), peer],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
        )
        .optional()
        .map_err(backend)?;
    let payload = serde_json::to_string(request).map_err(backend)?;
    if let Some((saved, cancelled)) = existing {
        return Ok(!cancelled && saved == payload);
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
    tx.commit().map_err(backend)?;
    Ok(Some((
        serde_json::from_str(&request).map_err(backend)?,
        serde_json::from_str(&decision).map_err(backend)?,
    )))
}
