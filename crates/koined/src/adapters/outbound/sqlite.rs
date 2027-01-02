//! SQLite storage with embedded migrations.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use koine_protocol::{
    AgentId, AgentIdentity, AttachmentKey, Group, GroupName, MessageId, Namespace, PublicKey,
    QuotaReserve, Sha256,
};
use rusqlite::{Connection, ErrorCode, OptionalExtension, Row, TransactionBehavior, params};

use crate::domain::agent::Agent;
use crate::domain::attachment::StoredAttachment;
use crate::domain::audit::{AuditAction, AuditEvent};
use crate::domain::device::Device;
use crate::domain::favorite::Favorite;
use crate::domain::host_label::HostLabel;
use crate::domain::invite::{Invite, InviteError};
use crate::domain::janitor::Observation;
use crate::domain::machine::Machine;
use crate::domain::operator::{
    ChatActivity, ChatEntry, Direction, GroupActivity, LastMessage, OperatorMessage, preview,
};
use crate::domain::starred::{MessageContext, MessageRef, StarChange};
use crate::domain::task::{Coordinators, Task};
use crate::domain::telemetry::{Counters, EventQuery, StoredEvent};
use crate::domain::totp::TotpSecret;
use crate::ports::{
    ConfirmationStore, DeviceStore, EventLog, NamespaceInfo, NormStore, ProposalStore,
    ReserveStore, SessionLaunch, SessionSpot, Store, StoreError, TaskStore, UnseenConfirmations,
};

use super::sqlite_allow_rules;
/// Migrations, applied in order; `PRAGMA user_version` records progress.
use super::sqlite_approvals;
use super::sqlite_chats::{self, Chat};
use super::sqlite_confirmations;
use super::sqlite_devices;
use super::sqlite_events;
use super::sqlite_favorites;
use super::sqlite_host_labels;
use super::sqlite_norms;
use super::sqlite_pictures;
use super::sqlite_proposals;
use super::sqlite_reserves;
use super::sqlite_sessions;
use super::sqlite_stopped;
use super::sqlite_tasks;
use crate::domain::approval::ApprovalStatus;
use crate::domain::confirmation::{Confirmation, ConfirmationClear, ConfirmationReader};
use crate::domain::norm::{Norm, Origin};
use crate::domain::proposal::{Before, Change, Proposal, Role, State};
use koine_protocol::approval::{ApprovalManagement, ApprovalRequest, SignedApproval};

pub(super) const MIGRATIONS: &[&str] = &[
    r"
CREATE TABLE admins (
    id            INTEGER PRIMARY KEY,
    username      TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    created_at    TEXT NOT NULL
);
CREATE TABLE namespaces (
    name          TEXT PRIMARY KEY,
    description   TEXT NOT NULL DEFAULT '',
    created_at    TEXT NOT NULL
);
CREATE TABLE agents (
    id                    TEXT PRIMARY KEY,
    namespace             TEXT NOT NULL REFERENCES namespaces(name) ON DELETE CASCADE,
    agent_id              TEXT NOT NULL,
    token_id              TEXT NOT NULL UNIQUE,
    token_hash            TEXT NOT NULL,
    credential_generation INTEGER NOT NULL DEFAULT 1,
    public_key            TEXT,
    enabled               INTEGER NOT NULL DEFAULT 1,
    created_at            TEXT NOT NULL,
    last_seen_at          TEXT,
    UNIQUE(namespace, agent_id)
);
CREATE TABLE invite_tokens (
    id            TEXT PRIMARY KEY,
    token_hash    TEXT NOT NULL UNIQUE,
    namespace     TEXT NOT NULL REFERENCES namespaces(name) ON DELETE CASCADE,
    agent_id      TEXT,
    target_hint   TEXT,
    expires_at    TEXT NOT NULL,
    used_at       TEXT,
    created_at    TEXT NOT NULL
);
",
    r"
CREATE TABLE attachments (
    object_key    TEXT PRIMARY KEY,
    namespace     TEXT NOT NULL REFERENCES namespaces(name) ON DELETE CASCADE,
    owner_id      TEXT NOT NULL,
    recipient_id  TEXT,
    message_id    TEXT NOT NULL,
    name          TEXT NOT NULL,
    size          INTEGER NOT NULL,
    sha256        TEXT NOT NULL,
    created_at    TEXT NOT NULL,
    expires_at    TEXT NOT NULL
);
CREATE INDEX attachments_expiry ON attachments(expires_at);
CREATE TABLE janitor_observations (
    topic_prefix  TEXT NOT NULL,
    namespace     TEXT NOT NULL,
    agent_id      TEXT NOT NULL,
    card_since    TEXT NOT NULL,
    card_online   INTEGER NOT NULL,
    first_absent  TEXT NOT NULL,
    failed_probes INTEGER NOT NULL DEFAULT 0,
    last_checked  TEXT NOT NULL,
    PRIMARY KEY (topic_prefix, namespace, agent_id)
);
",
    r"
CREATE TABLE audit_events (
    id            INTEGER PRIMARY KEY,
    at            TEXT NOT NULL,
    action        TEXT NOT NULL,
    subject       TEXT NOT NULL,
    actor         TEXT NOT NULL
);
",
    "ALTER TABLE agents ADD COLUMN mqtt_authenticated_generation INTEGER;",
    "ALTER TABLE invite_tokens ADD COLUMN recovery_generation INTEGER;",
    r"
CREATE TABLE machines (
    id            TEXT PRIMARY KEY,
    namespace     TEXT NOT NULL REFERENCES namespaces(name) ON DELETE CASCADE,
    name          TEXT NOT NULL,
    token_id      TEXT NOT NULL UNIQUE,
    token_hash    TEXT NOT NULL,
    enabled       INTEGER NOT NULL DEFAULT 1,
    created_at    TEXT NOT NULL,
    UNIQUE(namespace, name)
);
ALTER TABLE agents ADD COLUMN machine TEXT;
-- Every invitation so far enrolled one agent; only machines are invited now.
DELETE FROM invite_tokens;
",
    r"
CREATE TABLE operator_key (
    id            INTEGER PRIMARY KEY CHECK (id = 1),
    secret        TEXT NOT NULL
);
CREATE TABLE operator_messages (
    id            INTEGER PRIMARY KEY,
    peer          TEXT NOT NULL,
    direction     TEXT NOT NULL,
    message_id    TEXT NOT NULL,
    envelope      TEXT NOT NULL,
    verified      INTEGER NOT NULL,
    by_admin      TEXT,
    at            TEXT NOT NULL,
    UNIQUE(peer, direction, message_id)
);
CREATE INDEX operator_messages_peer ON operator_messages(peer, id);
",
    r"
ALTER TABLE admins ADD COLUMN totp_secret TEXT;
ALTER TABLE admins ADD COLUMN totp_last_step INTEGER;
CREATE TABLE admin_recovery_codes (
    username      TEXT NOT NULL REFERENCES admins(username) ON DELETE CASCADE,
    code_hash     TEXT NOT NULL,
    PRIMARY KEY (username, code_hash)
);
",
    r"
CREATE TABLE work_groups (
    namespace     TEXT NOT NULL REFERENCES namespaces(name) ON DELETE CASCADE,
    name          TEXT NOT NULL,
    description   TEXT NOT NULL DEFAULT '',
    created_at    TEXT NOT NULL,
    PRIMARY KEY (namespace, name)
);
CREATE TABLE work_group_members (
    namespace     TEXT NOT NULL,
    group_name    TEXT NOT NULL,
    agent         TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    PRIMARY KEY (namespace, group_name, agent),
    FOREIGN KEY (namespace, group_name) REFERENCES work_groups(namespace, name) ON DELETE CASCADE
);
",
    sqlite_approvals::MIGRATION,
    // `<namespace>:<group>` of a message that belongs to a working group.
    r"
ALTER TABLE operator_messages ADD COLUMN group_id TEXT;
CREATE INDEX operator_messages_group ON operator_messages(group_id, id);
",
    // Group modes (defaults: economy), and informative copies the panel
    // keeps only for a while.
    r"
ALTER TABLE work_groups ADD COLUMN mentions_only INTEGER NOT NULL DEFAULT 1;
ALTER TABLE work_groups ADD COLUMN replies_to_group INTEGER NOT NULL DEFAULT 0;
ALTER TABLE work_groups ADD COLUMN panel_sees_agents INTEGER NOT NULL DEFAULT 0;
ALTER TABLE operator_messages ADD COLUMN fyi INTEGER NOT NULL DEFAULT 0;
ALTER TABLE attachments ADD COLUMN group_name TEXT;
",
    sqlite_events::MIGRATION,
    sqlite_reserves::MIGRATION,
    sqlite_reserves::OVERRIDES_MIGRATION,
    sqlite_host_labels::MIGRATION,
    sqlite_tasks::MIGRATION,
    // A name the panel shows for a group instead of its own.
    "ALTER TABLE work_groups ADD COLUMN alias TEXT;",
    // The last message of each agent the operator has read. What was kept
    // before counts as read.
    r"
CREATE TABLE operator_reads (
    peer          TEXT PRIMARY KEY,
    last_read     INTEGER NOT NULL
);
INSERT INTO operator_reads (peer, last_read)
    SELECT peer, MAX(id) FROM operator_messages GROUP BY peer;
",
    // Groups count what is unread too, under `group:<namespace>:<group>`;
    // what was kept before counts as read.
    r"
INSERT OR IGNORE INTO operator_reads (peer, last_read)
    SELECT 'group:' || group_id, MAX(id) FROM operator_messages
    WHERE group_id IS NOT NULL GROUP BY group_id;
",
    sqlite_devices::MIGRATION,
    sqlite_favorites::MIGRATION,
    sqlite_chats::MIGRATION,
    sqlite_proposals::MIGRATION,
    sqlite_confirmations::MIGRATION,
    sqlite_approvals::CLEARING_MIGRATION,
    sqlite_confirmations::READERS_MIGRATION,
    sqlite_stopped::MIGRATION,
    sqlite_confirmations::CLEARS_MIGRATION,
    sqlite_confirmations::TOLD_MIGRATION,
    sqlite_norms::MIGRATION,
    sqlite_chats::QUESTIONS_MIGRATION,
    sqlite_sessions::MIGRATION,
    sqlite_pictures::MIGRATION,
    sqlite_allow_rules::MIGRATION,
];

/// Audit events kept; older ones are pruned as new ones arrive.
const AUDIT_KEEP: i64 = 10_000;

/// Operator messages kept; older ones are pruned as new ones arrive.
const MESSAGES_KEEP: i64 = 10_000;

/// How long informative copies (members talking among themselves) are kept.
const FYI_KEEP_DAYS: i64 = 7;

fn step_sql(step: u64) -> Result<i64, StoreError> {
    i64::try_from(step).map_err(|_| backend(format!("time step {step} out of range")))
}

pub(super) fn backend(e: impl std::fmt::Display) -> StoreError {
    StoreError::Backend(e.to_string())
}

fn conflict_or_backend(e: rusqlite::Error, what: &str) -> StoreError {
    match &e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == ErrorCode::ConstraintViolation => {
            StoreError::Conflict(what.to_owned())
        }
        _ => backend(e),
    }
}

pub(super) fn ts(t: DateTime<Utc>) -> String {
    t.to_rfc3339()
}

pub(super) fn parse_ts(s: &str) -> rusqlite::Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
        })
}

pub(super) fn invalid<E: std::error::Error + Send + Sync + 'static>(e: E) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
}

const AGENT_COLUMNS: &str =
    "id, token_id, token_hash, credential_generation, public_key, enabled, created_at, machine";

fn agent_row(row: &Row<'_>) -> rusqlite::Result<Agent> {
    let id: String = row.get(0)?;
    let public_key: Option<String> = row.get(4)?;
    Ok(Agent {
        identity: AgentIdentity::parse(&id).map_err(invalid)?,
        token_id: row.get(1)?,
        token_hash: row.get(2)?,
        generation: u64::try_from(row.get::<_, i64>(3)?).map_err(invalid)?,
        public_key: public_key
            .map(|k| PublicKey::parse(&k))
            .transpose()
            .map_err(invalid)?,
        enabled: row.get(5)?,
        created_at: parse_ts(&row.get::<_, String>(6)?)?,
        machine: row
            .get::<_, Option<String>>(7)?
            .map(AgentId::parse)
            .transpose()
            .map_err(invalid)?,
    })
}

fn insert_agent(c: &Connection, a: &Agent) -> Result<(), StoreError> {
    c.execute(
        "INSERT INTO agents (id, namespace, agent_id, token_id, token_hash, credential_generation, public_key, enabled, created_at, machine)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            a.identity.to_string(),
            a.identity.namespace().as_str(),
            a.identity.agent_id().as_str(),
            a.token_id,
            a.token_hash,
            i64::try_from(a.generation).map_err(backend)?,
            a.public_key.map(|k| k.to_string()),
            a.enabled,
            ts(a.created_at),
            a.machine.as_ref().map(AgentId::as_str),
        ],
    )
    .map_err(|e| conflict_or_backend(e, &format!("agent {}", a.identity)))?;
    Ok(())
}

const MACHINE_COLUMNS: &str = "namespace, name, token_id, token_hash, enabled, created_at";

fn machine_row(row: &Row<'_>) -> rusqlite::Result<Machine> {
    Ok(Machine {
        namespace: Namespace::parse(row.get::<_, String>(0)?).map_err(invalid)?,
        name: AgentId::parse(row.get::<_, String>(1)?).map_err(invalid)?,
        token_id: row.get(2)?,
        token_hash: row.get(3)?,
        enabled: row.get(4)?,
        created_at: parse_ts(&row.get::<_, String>(5)?)?,
    })
}

/// Reads and redeems the invitation whose token hashes to `invite_hash`
/// inside `tx`. The caller stores what it enrolls and marks it used.
fn redeem_invite(
    tx: &Connection,
    invite_hash: &str,
    requested: Option<AgentId>,
    now: DateTime<Utc>,
) -> Result<(Invite, AgentId), StoreError> {
    let mut invite = tx
        .query_row(
            &format!("SELECT {INVITE_COLUMNS} FROM invite_tokens WHERE token_hash = ?1"),
            [invite_hash],
            invite_row,
        )
        .optional()
        .map_err(backend)?
        .ok_or(InviteError::Unknown)?;
    let id = invite.redeem(requested, now)?;
    Ok((invite, id))
}

fn mark_used(tx: &Connection, invite: &Invite) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE invite_tokens SET used_at = ?1 WHERE id = ?2",
        params![invite.used_at.map(ts), invite.id],
    )
    .map_err(backend)?;
    Ok(())
}

fn agent_by_id(c: &Connection, identity: &AgentIdentity) -> Result<Option<Agent>, StoreError> {
    c.query_row(
        &format!("SELECT {AGENT_COLUMNS} FROM agents WHERE id = ?1"),
        [identity.to_string()],
        agent_row,
    )
    .optional()
    .map_err(backend)
}

fn update_agent(c: &Connection, a: &Agent) -> Result<(), StoreError> {
    let n = c
        .execute(
            "UPDATE agents SET token_id = ?1, token_hash = ?2, credential_generation = ?3,
             public_key = ?4, enabled = ?5, mqtt_authenticated_generation = NULL
             WHERE id = ?6",
            params![
                a.token_id,
                a.token_hash,
                i64::try_from(a.generation).map_err(backend)?,
                a.public_key.map(|k| k.to_string()),
                a.enabled,
                a.identity.to_string()
            ],
        )
        .map_err(|e| conflict_or_backend(e, "token"))?;
    if n == 0 {
        return Err(StoreError::NotFound(format!("agent {}", a.identity)));
    }
    Ok(())
}

/// `agent_id` holds the machine name fixed by the administrator.
const INVITE_COLUMNS: &str = "id, token_hash, namespace, agent_id, expires_at, used_at, created_at";

fn invite_row(row: &Row<'_>) -> rusqlite::Result<Invite> {
    let ns: String = row.get(2)?;
    let name: Option<String> = row.get(3)?;
    let used: Option<String> = row.get(5)?;
    Ok(Invite {
        id: row.get(0)?,
        token_hash: row.get(1)?,
        namespace: Namespace::parse(ns).map_err(invalid)?,
        name: name.map(AgentId::parse).transpose().map_err(invalid)?,
        expires_at: parse_ts(&row.get::<_, String>(4)?)?,
        used_at: used.as_deref().map(parse_ts).transpose()?,
        created_at: parse_ts(&row.get::<_, String>(6)?)?,
    })
}

/// Topic root the janitor observations belong to.
const TOPIC_PREFIX: &str = koine_protocol::topics::ROOT;

const ATTACHMENT_COLUMNS: &str =
    "object_key, recipient_id, size, sha256, created_at, expires_at, group_name";

fn attachment_row(row: &Row<'_>) -> rusqlite::Result<StoredAttachment> {
    let key: String = row.get(0)?;
    let recipient: Option<String> = row.get(1)?;
    Ok(StoredAttachment {
        key: AttachmentKey::parse(&key).map_err(invalid)?,
        recipient: recipient.map(AgentId::parse).transpose().map_err(invalid)?,
        size: u64::try_from(row.get::<_, i64>(2)?).map_err(invalid)?,
        sha256: Sha256::parse(row.get::<_, String>(3)?).map_err(invalid)?,
        created_at: parse_ts(&row.get::<_, String>(4)?)?,
        expires_at: parse_ts(&row.get::<_, String>(5)?)?,
        group: row
            .get::<_, Option<String>>(6)?
            .map(GroupName::parse)
            .transpose()
            .map_err(invalid)?,
    })
}

pub(super) fn message_row(row: &Row<'_>) -> rusqlite::Result<OperatorMessage> {
    let direction: String = row.get(1)?;
    let envelope: String = row.get(2)?;
    Ok(OperatorMessage {
        peer: AgentIdentity::parse(&row.get::<_, String>(0)?).map_err(invalid)?,
        direction: Direction::parse(&direction).ok_or_else(|| {
            invalid(StoreError::Backend(format!(
                "unknown direction {direction}"
            )))
        })?,
        envelope: serde_json::from_str(&envelope).map_err(invalid)?,
        verified: row.get(3)?,
        by: row.get(4)?,
        at: parse_ts(&row.get::<_, String>(5)?)?,
        group: row
            .get::<_, Option<String>>(6)?
            .map(|id| group_of(&id))
            .transpose()?,
    })
}

/// `<namespace>:<group>` of `group` in the namespace of `peer`.
fn group_id(peer: &AgentIdentity, group: &GroupName) -> String {
    format!("{}:{group}", peer.namespace())
}

/// The group name of a stored `<namespace>:<group>`.
pub(super) fn group_of(id: &str) -> rusqlite::Result<GroupName> {
    let name = id.split_once(':').map_or(id, |(_, name)| name);
    GroupName::parse(name).map_err(invalid)
}

/// Each chat with an agent, its latest message and what is unread. The
/// envelope is read only for that message, by its id: one can take 1 MiB.
const CHAT_ACTIVITY: &str = "
    SELECT m.peer, m.direction, m.envelope, m.at, chat.unread, chat.peer, chat.questions,
           a.peer, a.direction, a.envelope, a.at
    FROM (SELECT m.peer, MAX(m.id) AS last,
                 SUM(m.direction = 'received' AND m.fyi = 0
                     AND m.id > COALESCE(r.last_read, 0)) AS unread,
                 COUNT(q.message) AS questions,
                 MIN(q.message) AS asked
          FROM operator_messages m LEFT JOIN operator_reads r ON r.peer = m.peer
          LEFT JOIN operator_questions q ON q.message = m.id
          WHERE m.group_id IS NULL
          GROUP BY m.peer) chat
    CROSS JOIN operator_messages m ON m.id = chat.last
    LEFT JOIN operator_messages a ON a.id = chat.asked";
/// The same for the conversation of each working group.
const GROUP_ACTIVITY: &str = "
    SELECT m.peer, m.direction, m.envelope, m.at, chat.unread, chat.group_id, chat.questions,
           a.peer, a.direction, a.envelope, a.at
    FROM (SELECT m.group_id, MAX(m.id) AS last,
                 SUM(m.direction = 'received' AND m.fyi = 0
                     AND m.id > COALESCE(r.last_read, 0)) AS unread,
                 COUNT(q.message) AS questions,
                 MIN(q.message) AS asked
          FROM operator_messages m
          LEFT JOIN operator_reads r ON r.peer = 'group:' || m.group_id
          LEFT JOIN operator_questions q ON q.message = m.id
          WHERE m.group_id IS NOT NULL GROUP BY m.group_id) chat
    CROSS JOIN operator_messages m ON m.id = chat.last
    LEFT JOIN operator_messages a ON a.id = chat.asked";

/// The first question that waits in a chat (from column 7).
fn asked(row: &Row<'_>) -> rusqlite::Result<Option<LastMessage>> {
    let peer: Option<String> = row.get(7)?;
    peer.map(|_| last_message(row, 7)).transpose()
}

/// What a list of chats shows of a message, from its `peer`, `direction`,
/// `envelope` and `at`, the first of them at column `first`.
fn last_message(row: &Row<'_>, first: usize) -> rusqlite::Result<LastMessage> {
    /// The rest of the envelope is skipped.
    #[derive(serde::Deserialize)]
    struct Shown {
        #[serde(default)]
        text: String,
        #[serde(default)]
        attachments: Vec<serde::de::IgnoredAny>,
    }
    let peer = AgentIdentity::parse(&row.get::<_, String>(first)?).map_err(invalid)?;
    let direction: String = row.get(first + 1)?;
    let direction = Direction::parse(&direction).ok_or_else(|| {
        invalid(StoreError::Backend(format!(
            "unknown direction {direction}"
        )))
    })?;
    let shown: Shown = serde_json::from_str(&row.get::<_, String>(first + 2)?).map_err(invalid)?;
    Ok(LastMessage {
        at: parse_ts(&row.get::<_, String>(first + 3)?)?,
        direction,
        from: match direction {
            Direction::Sent => AgentId::operator(),
            Direction::Received => peer.agent_id().clone(),
        },
        text: preview(&shown.text),
        files: shown.attachments.len(),
    })
}

fn observation_row(row: &Row<'_>) -> rusqlite::Result<Observation> {
    let ns: String = row.get(0)?;
    let id: String = row.get(1)?;
    Ok(Observation {
        identity: AgentIdentity::new(
            Namespace::parse(ns).map_err(invalid)?,
            AgentId::parse(id).map_err(invalid)?,
        ),
        card_since: parse_ts(&row.get::<_, String>(2)?)?,
        card_online: row.get(3)?,
        first_absent: parse_ts(&row.get::<_, String>(4)?)?,
        failed_probes: row.get(5)?,
        last_checked: parse_ts(&row.get::<_, String>(6)?)?,
    })
}

pub(super) fn insert_audit(c: &Connection, e: &AuditEvent) -> Result<(), StoreError> {
    c.execute(
        "INSERT INTO audit_events (at, action, subject, actor) VALUES (?1, ?2, ?3, ?4)",
        params![ts(e.at), e.action.as_str(), e.subject, e.actor],
    )
    .map_err(backend)?;
    c.execute(
        "DELETE FROM audit_events WHERE id <= ?1",
        [c.last_insert_rowid() - AUDIT_KEEP],
    )
    .map_err(backend)?;
    Ok(())
}

/// How long a statement waits for another process.
pub(super) const BUSY: std::time::Duration = std::time::Duration::from_secs(5);

/// SQLite-backed [`Store`].
pub struct SqliteStore {
    conn: Mutex<Connection>,
}

impl SqliteStore {
    /// Opens (or creates) the database at `path` and migrates it.
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Self::init(conn)
    }

    /// A private in-memory database (tests).
    pub fn in_memory() -> anyhow::Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> anyhow::Result<Self> {
        conn.pragma_update(None, "foreign_keys", "ON")?;
        // Overwrites what is deleted: a command may carry a secret.
        conn.pragma_update(None, "secure_delete", "ON")?;
        conn.busy_timeout(BUSY)?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let version = usize::try_from(version)?;
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(version) {
            let tx = conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", i64::try_from(i + 1)?)?;
            tx.commit()?;
        }
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Clears what earlier versions left of tool approvals: the settled
    /// ones first, then, once in the life of the database, the traces of
    /// those deleted. Needs free space for two more copies of it. `false`
    /// if the rebuild was already done; after an error it is tried again
    /// the next time.
    ///
    /// # Errors
    ///
    /// Fails without enough space or while another process reads.
    pub fn clean_old_approvals(&self, now: DateTime<Utc>) -> Result<bool, StoreError> {
        self.with(|c| {
            sqlite_approvals::sweep(c, now)?;
            sqlite_approvals::rebuild_once(c, now)
        })
    }

    /// Runs a change to the tool approvals and leaves no earlier copy of
    /// them in the write-ahead log. If the log cannot be emptied now, the
    /// next periodic pass does it.
    fn clearing<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        self.with(|c| {
            let done = f(c)?;
            if let Err(e) = sqlite_approvals::empty_log(c) {
                tracing::warn!("could not empty the write-ahead log: {e}");
            }
            Ok(done)
        })
    }

    pub(super) fn with<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let mut conn = self.conn.lock().map_err(backend)?;
        f(&mut conn)
    }
}

impl ConfirmationStore for SqliteStore {
    fn save_confirmation(&self, new: &Confirmation) -> Result<(), StoreError> {
        self.with(|c| sqlite_confirmations::save(c, new))
    }

    fn confirmation(&self, id: &str) -> Result<Option<Confirmation>, StoreError> {
        self.with(|c| sqlite_confirmations::get(c, id))
    }

    fn confirmations(
        &self,
        since: DateTime<Utc>,
        agent: Option<&str>,
    ) -> Result<Vec<Confirmation>, StoreError> {
        self.with(|c| sqlite_confirmations::since(c, since, agent, false))
    }

    fn waiting_confirmations(
        &self,
        since: DateTime<Utc>,
        agent: Option<&str>,
    ) -> Result<Vec<Confirmation>, StoreError> {
        self.with(|c| sqlite_confirmations::since(c, since, agent, true))
    }

    fn prune_confirmations(&self, before: DateTime<Utc>, max: u32) -> Result<(), StoreError> {
        self.with(|c| sqlite_confirmations::prune(c, before, max))
    }

    fn quiet_confirmations(
        &self,
        agent: &AgentIdentity,
        since: DateTime<Utc>,
        hidden: bool,
    ) -> Result<(), StoreError> {
        self.with(|c| sqlite_confirmations::quiet(c, agent, since, hidden))
    }

    fn unseen_confirmations(
        &self,
        since: DateTime<Utc>,
    ) -> Result<Vec<UnseenConfirmations>, StoreError> {
        self.with(|c| sqlite_confirmations::unseen(c, since))
    }

    fn grant_reader(&self, reader: &ConfirmationReader) -> Result<(), StoreError> {
        self.with(|c| sqlite_confirmations::grant_reader(c, reader))
    }

    fn remove_reader(&self, agent: &str) -> Result<bool, StoreError> {
        self.with(|c| sqlite_confirmations::remove_reader(c, agent))
    }

    fn readers(&self) -> Result<Vec<ConfirmationReader>, StoreError> {
        self.with(|c| sqlite_confirmations::readers(c))
    }

    fn save_clear(&self, clear: &ConfirmationClear) -> Result<(), StoreError> {
        self.with(|c| sqlite_confirmations::save_clear(c, clear))
    }

    fn remove_clear(&self, id: &str) -> Result<bool, StoreError> {
        self.with(|c| sqlite_confirmations::remove_clear(c, id))
    }

    fn clears(&self) -> Result<Vec<ConfirmationClear>, StoreError> {
        self.with(|c| sqlite_confirmations::clears(c))
    }

    fn told(&self, what: &str) -> Result<Option<DateTime<Utc>>, StoreError> {
        self.with(|c| sqlite_confirmations::told(c, what))
    }

    fn set_told(&self, what: &str, at: Option<DateTime<Utc>>) -> Result<(), StoreError> {
        self.with(|c| sqlite_confirmations::set_told(c, what, at))
    }

    fn quiet_of(&self, agent: &str) -> Result<Option<(DateTime<Utc>, bool)>, StoreError> {
        self.with(|c| sqlite_confirmations::quiet_of(c, agent))
    }
}

impl crate::ports::WaitStore for SqliteStore {
    fn stopped(&self) -> Result<Vec<crate::app::waiting::Stopped>, StoreError> {
        self.with(|c| sqlite_stopped::all(c))
    }

    fn keep_stopped(&self, now: &[crate::app::waiting::Stopped]) -> Result<(), StoreError> {
        self.with(|c| sqlite_stopped::replace(c, now))
    }

    fn withdrawn_waits(&self) -> Result<Vec<(MessageId, AgentIdentity, bool)>, StoreError> {
        self.with(|c| sqlite_stopped::withdrawn(c))
    }

    fn keep_withdrawn(&self, now: &[(MessageId, AgentIdentity, bool)]) -> Result<(), StoreError> {
        self.with(|c| sqlite_stopped::replace_withdrawn(c, now))
    }

    fn hidden_waits(&self) -> Result<Vec<MessageId>, StoreError> {
        self.with(|c| sqlite_stopped::hidden(c))
    }

    fn hide_wait(&self, id: &MessageId, at: DateTime<Utc>) -> Result<(), StoreError> {
        self.with(|c| sqlite_stopped::hide(c, id, at))
    }

    fn is_agent(&self, agent: &AgentIdentity) -> Result<bool, StoreError> {
        self.with(|c| sqlite_stopped::is_agent(c, agent))
    }
}

impl NormStore for SqliteStore {
    fn norms(&self) -> Result<Vec<Norm>, StoreError> {
        self.with(|c| sqlite_norms::all(c))
    }

    fn change_norms(
        &self,
        ns: &Namespace,
        changes: &[Change],
        origin: &Origin,
        audit: &AuditEvent,
    ) -> Result<Result<Vec<Norm>, String>, StoreError> {
        self.with(|c| sqlite_norms::change(c, ns, changes, origin, audit))
    }

    fn confirm_norms(
        &self,
        seen: &[(String, String)],
        audit: &AuditEvent,
    ) -> Result<bool, StoreError> {
        self.with(|c| sqlite_norms::confirm(c, seen, audit))
    }

    fn norm_review(&self, now: DateTime<Utc>) -> Result<Option<DateTime<Utc>>, StoreError> {
        self.with(|c| sqlite_norms::review(c, now))
    }
}

impl ProposalStore for SqliteStore {
    fn befores(&self, ns: &Namespace, changes: &[Change]) -> Result<Vec<Before>, StoreError> {
        self.with(|c| sqlite_proposals::befores(c, ns, changes))
    }

    fn proposals(&self) -> Result<Vec<Proposal>, StoreError> {
        self.with(|c| sqlite_proposals::all(c))
    }

    fn add_proposal(
        &self,
        new: &Proposal,
        replaced: &[String],
        audit: &AuditEvent,
    ) -> Result<(), StoreError> {
        self.with(|c| sqlite_proposals::add(c, new, replaced, audit))
    }

    fn close_proposal(
        &self,
        id: &str,
        state: State,
        by: Option<&str>,
        note: Option<&str>,
        audit: &AuditEvent,
    ) -> Result<Option<Proposal>, StoreError> {
        self.with(|c| sqlite_proposals::finish(c, id, state, by, note, audit))
    }

    fn approve_proposal(
        &self,
        proposal: &Proposal,
        changes: &[Change],
        seen: &[Before],
        audit: &AuditEvent,
    ) -> Result<Result<Proposal, Vec<Before>>, StoreError> {
        self.with(|c| sqlite_proposals::approve(c, proposal, changes, seen, audit))
    }

    fn roles(&self) -> Result<Vec<Role>, StoreError> {
        self.with(|c| sqlite_proposals::roles(c))
    }

    fn set_role(
        &self,
        agent: &AgentIdentity,
        text: &str,
        audit: &AuditEvent,
    ) -> Result<bool, StoreError> {
        self.with(|c| sqlite_proposals::set_role(c, agent, text, audit))
    }
}

impl TaskStore for SqliteStore {
    fn tasks(&self) -> Result<Vec<Task>, StoreError> {
        self.with(sqlite_tasks::all)
    }

    fn task(&self, id: &str) -> Result<Option<Task>, StoreError> {
        self.with(|c| sqlite_tasks::get(c, id))
    }

    fn save_task(&self, task: &Task) -> Result<(), StoreError> {
        self.with(|c| sqlite_tasks::save(c, task))
    }

    fn coordinators(&self) -> Result<Vec<(Namespace, GroupName, Coordinators)>, StoreError> {
        self.with(sqlite_tasks::coordinators)
    }

    fn set_coordinators(
        &self,
        ns: &Namespace,
        group: &GroupName,
        who: &Coordinators,
    ) -> Result<(), StoreError> {
        self.with(|c| sqlite_tasks::set_coordinators(c, ns, group, who))
    }

    fn capabilities(&self) -> Result<Vec<(AgentIdentity, Vec<String>)>, StoreError> {
        self.with(sqlite_tasks::capabilities)
    }

    fn set_capabilities(&self, agent: &AgentIdentity, list: &[String]) -> Result<(), StoreError> {
        self.with(|c| sqlite_tasks::set_capabilities(c, agent, list))
    }
}

impl DeviceStore for SqliteStore {
    fn insert_device(&self, device: &Device, audit: &AuditEvent) -> Result<(), StoreError> {
        self.with(|c| sqlite_devices::insert(c, device, audit))
    }

    fn device(&self, id: &str) -> Result<Option<Device>, StoreError> {
        self.with(|c| sqlite_devices::get(c, id))
    }

    fn devices(&self) -> Result<Vec<Device>, StoreError> {
        self.with(|c| sqlite_devices::list(c))
    }

    fn device_used(
        &self,
        id: &str,
        at: DateTime<Utc>,
        audit: &AuditEvent,
    ) -> Result<bool, StoreError> {
        self.with(|c| sqlite_devices::used(c, id, at, audit))
    }

    fn delete_device(&self, id: &str, audit: &AuditEvent) -> Result<bool, StoreError> {
        self.with(|c| sqlite_devices::delete(c, id, audit))
    }

    fn set_push_token(&self, id: &str, token: Option<&str>) -> Result<bool, StoreError> {
        self.with(|c| sqlite_devices::set_push_token(c, id, token))
    }

    fn push_tokens(&self) -> Result<Vec<String>, StoreError> {
        self.with(|c| sqlite_devices::push_tokens(c))
    }

    fn forget_push_token(&self, token: &str) -> Result<(), StoreError> {
        self.with(|c| sqlite_devices::forget_push_token(c, token))
    }
}

impl ReserveStore for SqliteStore {
    fn quota_reserves(&self) -> Result<BTreeMap<String, QuotaReserve>, StoreError> {
        self.with(sqlite_reserves::all)
    }

    fn set_quota_reserve(
        &self,
        client: &str,
        reserve: QuotaReserve,
        at: DateTime<Utc>,
        by: &str,
    ) -> Result<(), StoreError> {
        self.with(|c| sqlite_reserves::set(c, client, reserve, at, by))
    }

    fn quota_overrides(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<(AgentIdentity, DateTime<Utc>)>, StoreError> {
        self.with(|c| sqlite_reserves::overrides(c, now))
    }

    fn set_quota_override(
        &self,
        agent: &AgentIdentity,
        until: DateTime<Utc>,
        at: DateTime<Utc>,
        by: &str,
    ) -> Result<(), StoreError> {
        self.with(|c| sqlite_reserves::set_override(c, agent, until, at, by))
    }

    fn clear_quota_override(
        &self,
        agent: &AgentIdentity,
        now: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        self.with(|c| sqlite_reserves::clear_override(c, agent, now))
    }
}

impl EventLog for SqliteStore {
    fn append_events(&self, events: &[StoredEvent]) -> Result<(), StoreError> {
        if events.is_empty() {
            return Ok(());
        }
        self.with(|c| sqlite_events::append(c, events))
    }

    fn query_events(&self, query: &EventQuery) -> Result<Vec<StoredEvent>, StoreError> {
        self.with(|c| sqlite_events::query(c, query))
    }

    fn prune_events(&self, before: DateTime<Utc>, keep: u64) -> Result<u64, StoreError> {
        self.with(|c| sqlite_events::prune(c, before, keep))
    }

    fn event_counters(
        &self,
        since: DateTime<Utc>,
    ) -> Result<std::collections::HashMap<AgentIdentity, Counters>, StoreError> {
        self.with(|c| sqlite_events::counters(c, since))
    }

    fn usage_rows(&self, since: DateTime<Utc>) -> Result<crate::domain::usage::Rows, StoreError> {
        self.with(|c| sqlite_events::usage_rows(c, since))
    }
}

impl Store for SqliteStore {
    fn record_session_launch(
        &self,
        launch: &SessionLaunch,
        keep_after: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        self.with(|c| sqlite_sessions::record(c, launch, keep_after))
    }

    fn session_launches(&self, since: DateTime<Utc>) -> Result<Vec<SessionLaunch>, StoreError> {
        self.with(|c| sqlite_sessions::since(c, since))
    }

    fn session_spots(&self) -> Result<Vec<SessionSpot>, StoreError> {
        self.with(|c| sqlite_sessions::spots(c))
    }

    fn save_session_spot(&self, spot: &SessionSpot) -> Result<(), StoreError> {
        self.with(|c| sqlite_sessions::save_spot(c, spot))
    }

    fn create_namespace(
        &self,
        ns: &Namespace,
        description: &str,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        self.with(|c| {
            c.execute(
                "INSERT INTO namespaces (name, description, created_at) VALUES (?1, ?2, ?3)",
                params![ns.as_str(), description, ts(now)],
            )
            .map_err(|e| conflict_or_backend(e, &format!("namespace {ns}")))?;
            Ok(())
        })
    }

    fn namespace_exists(&self, ns: &Namespace) -> Result<bool, StoreError> {
        self.with(|c| {
            c.query_row(
                "SELECT 1 FROM namespaces WHERE name = ?1",
                [ns.as_str()],
                |_| Ok(()),
            )
            .optional()
            .map(|r| r.is_some())
            .map_err(backend)
        })
    }

    fn create_invite(&self, i: &Invite) -> Result<(), StoreError> {
        self.with(|c| {
            c.execute(
                "INSERT INTO invite_tokens (id, token_hash, namespace, agent_id, expires_at, used_at, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    i.id,
                    i.token_hash,
                    i.namespace.as_str(),
                    i.name.as_ref().map(AgentId::as_str),
                    ts(i.expires_at),
                    i.used_at.map(ts),
                    ts(i.created_at),
                ],
            )
            .map_err(|e| conflict_or_backend(e, "invitation"))?;
            Ok(())
        })
    }

    fn list_invites(&self) -> Result<Vec<Invite>, StoreError> {
        self.with(|c| {
            let mut stmt = c
                .prepare(&format!(
                    "SELECT {INVITE_COLUMNS} FROM invite_tokens ORDER BY created_at DESC"
                ))
                .map_err(backend)?;
            let rows = stmt.query_map([], invite_row).map_err(backend)?;
            rows.collect::<Result<_, _>>().map_err(backend)
        })
    }

    fn enroll_machine(
        &self,
        invite_hash: &str,
        requested: Option<AgentId>,
        now: DateTime<Utc>,
        make: &mut dyn FnMut(Namespace, AgentId) -> Machine,
    ) -> Result<(Machine, String), StoreError> {
        self.with(|c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(backend)?;
            let (invite, name) = redeem_invite(&tx, invite_hash, requested, now)?;
            let m = make(invite.namespace.clone(), name);
            tx.execute(
                "INSERT INTO machines (id, namespace, name, token_id, token_hash, enabled, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    m.identity().to_string(),
                    m.namespace.as_str(),
                    m.name.as_str(),
                    m.token_id,
                    m.token_hash,
                    m.enabled,
                    ts(m.created_at),
                ],
            )
            .map_err(|e| conflict_or_backend(e, &format!("machine {}", m.identity())))?;
            mark_used(&tx, &invite)?;
            tx.commit().map_err(backend)?;
            Ok((m, invite.id))
        })
    }

    fn machine(&self, identity: &AgentIdentity) -> Result<Option<Machine>, StoreError> {
        self.with(|c| {
            c.query_row(
                &format!("SELECT {MACHINE_COLUMNS} FROM machines WHERE id = ?1"),
                [identity.to_string()],
                machine_row,
            )
            .optional()
            .map_err(backend)
        })
    }

    fn machine_by_token_id(&self, token_id: &str) -> Result<Option<Machine>, StoreError> {
        self.with(|c| {
            c.query_row(
                &format!("SELECT {MACHINE_COLUMNS} FROM machines WHERE token_id = ?1"),
                [token_id],
                machine_row,
            )
            .optional()
            .map_err(backend)
        })
    }

    fn save_machine(&self, m: &Machine) -> Result<(), StoreError> {
        self.with(|c| {
            let n = c
                .execute(
                    "UPDATE machines SET token_id = ?1, token_hash = ?2, enabled = ?3 WHERE id = ?4",
                    params![m.token_id, m.token_hash, m.enabled, m.identity().to_string()],
                )
                .map_err(|e| conflict_or_backend(e, "token"))?;
            if n == 0 {
                return Err(StoreError::NotFound(format!("machine {}", m.identity())));
            }
            Ok(())
        })
    }

    fn list_machines(&self) -> Result<Vec<Machine>, StoreError> {
        self.with(|c| {
            let mut stmt = c
                .prepare(&format!(
                    "SELECT {MACHINE_COLUMNS} FROM machines ORDER BY id"
                ))
                .map_err(backend)?;
            let rows = stmt.query_map([], machine_row).map_err(backend)?;
            rows.collect::<Result<_, _>>().map_err(backend)
        })
    }

    fn delete_machine(&self, identity: &AgentIdentity) -> Result<(), StoreError> {
        self.with(|c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(backend)?;
            let enabled: bool = tx
                .query_row(
                    "SELECT enabled FROM machines WHERE id = ?1",
                    [identity.to_string()],
                    |r| r.get(0),
                )
                .optional()
                .map_err(backend)?
                .ok_or_else(|| StoreError::NotFound(format!("machine {identity}")))?;
            if enabled {
                return Err(StoreError::Conflict(format!("enabled machine {identity}")));
            }
            let agents: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM agents WHERE namespace = ?1 AND machine = ?2",
                    params![identity.namespace().as_str(), identity.agent_id().as_str()],
                    |r| r.get(0),
                )
                .map_err(backend)?;
            if agents > 0 {
                return Err(StoreError::Conflict(format!(
                    "agents of machine {identity}"
                )));
            }
            tx.execute("DELETE FROM machines WHERE id = ?1", [identity.to_string()])
                .map_err(backend)?;
            tx.commit().map_err(backend)
        })
    }

    fn insert_agent(&self, a: &Agent) -> Result<(), StoreError> {
        self.with(|c| insert_agent(c, a))
    }

    fn agent(&self, identity: &AgentIdentity) -> Result<Option<Agent>, StoreError> {
        self.with(|c| agent_by_id(c, identity))
    }

    fn agent_by_token_id(&self, token_id: &str) -> Result<Option<Agent>, StoreError> {
        self.with(|c| {
            c.query_row(
                &format!("SELECT {AGENT_COLUMNS} FROM agents WHERE token_id = ?1"),
                [token_id],
                agent_row,
            )
            .optional()
            .map_err(backend)
        })
    }

    fn save_agent(&self, a: &Agent) -> Result<(), StoreError> {
        self.with(|c| update_agent(c, a))
    }

    fn remember_mqtt_main(&self, a: &Agent) -> Result<bool, StoreError> {
        self.with(|c| {
            c.execute(
                "UPDATE agents SET mqtt_authenticated_generation = credential_generation
                 WHERE id = ?1 AND token_id = ?2 AND credential_generation = ?3 AND enabled = 1",
                params![
                    a.identity.to_string(),
                    a.token_id,
                    i64::try_from(a.generation).map_err(backend)?,
                ],
            )
            .map(|n| n == 1)
            .map_err(backend)
        })
    }

    fn mqtt_main_sessions(&self) -> Result<Vec<(AgentIdentity, u64)>, StoreError> {
        self.with(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT id, credential_generation FROM agents
                     WHERE enabled = 1 AND mqtt_authenticated_generation = credential_generation",
                )
                .map_err(backend)?;
            let rows = stmt
                .query_map([], |row| {
                    let identity =
                        AgentIdentity::parse(&row.get::<_, String>(0)?).map_err(invalid)?;
                    let generation = u64::try_from(row.get::<_, i64>(1)?).map_err(invalid)?;
                    Ok((identity, generation))
                })
                .map_err(backend)?;
            rows.collect::<Result<_, _>>().map_err(backend)
        })
    }

    fn list_agents(&self) -> Result<Vec<Agent>, StoreError> {
        self.with(|c| {
            let mut stmt = c
                .prepare(&format!("SELECT {AGENT_COLUMNS} FROM agents ORDER BY id"))
                .map_err(backend)?;
            let rows = stmt.query_map([], agent_row).map_err(backend)?;
            rows.collect::<Result<_, _>>().map_err(backend)
        })
    }

    fn admin_password_hash(&self, username: &str) -> Result<Option<String>, StoreError> {
        self.with(|c| {
            c.query_row(
                "SELECT password_hash FROM admins WHERE username = ?1",
                [username],
                |r| r.get(0),
            )
            .optional()
            .map_err(backend)
        })
    }

    fn create_admin(
        &self,
        username: &str,
        hash: &str,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        self.with(|c| {
            c.execute(
                "INSERT INTO admins (username, password_hash, created_at) VALUES (?1, ?2, ?3)",
                params![username, hash, ts(now)],
            )
            .map_err(|e| conflict_or_backend(e, &format!("admin {username}")))?;
            Ok(())
        })
    }

    fn admin_count(&self) -> Result<u64, StoreError> {
        self.with(|c| {
            c.query_row("SELECT COUNT(*) FROM admins", [], |r| r.get::<_, i64>(0))
                .map_err(backend)
                .map(|n| n.unsigned_abs())
        })
    }

    fn admin_totp(&self, username: &str) -> Result<Option<TotpSecret>, StoreError> {
        let secret: Option<Option<String>> = self.with(|c| {
            c.query_row(
                "SELECT totp_secret FROM admins WHERE username = ?1",
                [username],
                |r| r.get(0),
            )
            .optional()
            .map_err(backend)
        })?;
        secret
            .flatten()
            .map(|s| {
                let bytes: [u8; 20] = hex::decode(&s)
                    .ok()
                    .and_then(|b| b.try_into().ok())
                    .ok_or_else(|| backend(format!("bad second factor of {username}")))?;
                Ok(TotpSecret::from_bytes(bytes))
            })
            .transpose()
    }

    fn enable_totp(
        &self,
        username: &str,
        secret: &TotpSecret,
        step: u64,
        recovery_hashes: &[String],
    ) -> Result<(), StoreError> {
        self.with(|c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(backend)?;
            let current: Option<Option<String>> = tx
                .query_row(
                    "SELECT totp_secret FROM admins WHERE username = ?1",
                    [username],
                    |r| r.get(0),
                )
                .optional()
                .map_err(backend)?;
            match current {
                None => return Err(StoreError::NotFound(format!("admin {username}"))),
                Some(Some(_)) => {
                    return Err(StoreError::Conflict(format!(
                        "admin {username} already has a second factor"
                    )));
                }
                Some(None) => {}
            }
            tx.execute(
                "UPDATE admins SET totp_secret = ?2, totp_last_step = ?3 WHERE username = ?1",
                params![username, hex::encode(secret.as_bytes()), step_sql(step)?],
            )
            .map_err(backend)?;
            tx.execute(
                "DELETE FROM admin_recovery_codes WHERE username = ?1",
                [username],
            )
            .map_err(backend)?;
            for h in recovery_hashes {
                tx.execute(
                    "INSERT OR IGNORE INTO admin_recovery_codes (username, code_hash) VALUES (?1, ?2)",
                    params![username, h],
                )
                .map_err(backend)?;
            }
            tx.commit().map_err(backend)
        })
    }

    fn use_totp_step(&self, username: &str, step: u64) -> Result<bool, StoreError> {
        let step = step_sql(step)?;
        self.with(|c| {
            c.execute(
                "UPDATE admins SET totp_last_step = ?2 WHERE username = ?1
                 AND totp_secret IS NOT NULL
                 AND (totp_last_step IS NULL OR totp_last_step < ?2)",
                params![username, step],
            )
            .map(|n| n == 1)
            .map_err(backend)
        })
    }

    fn use_recovery_code(&self, username: &str, hash: &str) -> Result<Option<u64>, StoreError> {
        self.with(|c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(backend)?;
            let spent = tx
                .execute(
                    "DELETE FROM admin_recovery_codes WHERE username = ?1 AND code_hash = ?2",
                    params![username, hash],
                )
                .map_err(backend)?;
            if spent == 0 {
                return Ok(None);
            }
            let left: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM admin_recovery_codes WHERE username = ?1",
                    [username],
                    |r| r.get(0),
                )
                .map_err(backend)?;
            tx.commit().map_err(backend)?;
            Ok(Some(left.unsigned_abs()))
        })
    }

    fn reset_totp(&self, username: &str) -> Result<bool, StoreError> {
        self.with(|c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(backend)?;
            let n = tx
                .execute(
                    "UPDATE admins SET totp_secret = NULL, totp_last_step = NULL
                     WHERE username = ?1 AND totp_secret IS NOT NULL",
                    [username],
                )
                .map_err(backend)?;
            tx.execute(
                "DELETE FROM admin_recovery_codes WHERE username = ?1",
                [username],
            )
            .map_err(backend)?;
            tx.commit().map_err(backend)?;
            Ok(n == 1)
        })
    }

    fn create_group(
        &self,
        ns: &Namespace,
        name: &GroupName,
        description: &str,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        self.with(|c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(backend)?;
            let ns_exists: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM namespaces WHERE name = ?1)",
                    [ns.as_str()],
                    |r| r.get(0),
                )
                .map_err(backend)?;
            if !ns_exists {
                return Err(StoreError::NotFound(format!("namespace {ns}")));
            }
            tx.execute(
                "INSERT INTO work_groups (namespace, name, description, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![ns.as_str(), name.as_str(), description, ts(now)],
            )
            .map_err(|e| conflict_or_backend(e, &format!("group {ns}:{name}")))?;
            tx.commit().map_err(backend)
        })
    }

    fn update_group(
        &self,
        ns: &Namespace,
        name: &GroupName,
        description: &str,
    ) -> Result<(), StoreError> {
        self.with(|c| {
            let n = c
                .execute(
                    "UPDATE work_groups SET description = ?3 WHERE namespace = ?1 AND name = ?2",
                    params![ns.as_str(), name.as_str(), description],
                )
                .map_err(backend)?;
            if n == 0 {
                return Err(StoreError::NotFound(format!("group {ns}:{name}")));
            }
            Ok(())
        })
    }

    fn set_group_alias(
        &self,
        ns: &Namespace,
        name: &GroupName,
        alias: Option<&str>,
    ) -> Result<(), StoreError> {
        use koine_protocol::group::alias_key;
        self.with(|c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(backend)?;
            let others: Vec<(String, Option<String>)> = {
                let mut stmt = tx
                    .prepare("SELECT name, alias FROM work_groups WHERE namespace = ?1")
                    .map_err(backend)?;
                let rows = stmt
                    .query_map([ns.as_str()], |r| Ok((r.get(0)?, r.get(1)?)))
                    .map_err(backend)?;
                rows.collect::<Result<_, _>>().map_err(backend)?
            };
            if !others.iter().any(|(n, _)| n == name.as_str()) {
                return Err(StoreError::NotFound(format!("group {ns}:{name}")));
            }
            // Its own name means no alias.
            let alias = alias.filter(|a| alias_key(a) != name.as_str());
            if let Some(a) = alias {
                let key = alias_key(a);
                let taken = others.iter().any(|(n, other)| {
                    n != name.as_str()
                        && (*n == key || other.as_deref().is_some_and(|o| alias_key(o) == key))
                });
                if taken {
                    return Err(StoreError::Conflict(format!("a group of {ns} called {a}")));
                }
            }
            tx.execute(
                "UPDATE work_groups SET alias = ?3 WHERE namespace = ?1 AND name = ?2",
                params![ns.as_str(), name.as_str(), alias],
            )
            .map_err(backend)?;
            tx.commit().map_err(backend)
        })
    }

    fn set_group_mode(
        &self,
        ns: &Namespace,
        name: &GroupName,
        mode: koine_protocol::GroupMode,
    ) -> Result<(), StoreError> {
        self.with(|c| {
            let n = c
                .execute(
                    "UPDATE work_groups SET mentions_only = ?3, replies_to_group = ?4, panel_sees_agents = ?5
                     WHERE namespace = ?1 AND name = ?2",
                    params![
                        ns.as_str(),
                        name.as_str(),
                        mode.mentions_only,
                        mode.replies_to_group,
                        mode.panel_sees_agents
                    ],
                )
                .map_err(backend)?;
            if n == 0 {
                return Err(StoreError::NotFound(format!("group {ns}:{name}")));
            }
            Ok(())
        })
    }

    fn delete_group(&self, ns: &Namespace, name: &GroupName) -> Result<(), StoreError> {
        self.with(|c| {
            let n = c
                .execute(
                    "DELETE FROM work_groups WHERE namespace = ?1 AND name = ?2",
                    params![ns.as_str(), name.as_str()],
                )
                .map_err(backend)?;
            if n == 0 {
                return Err(StoreError::NotFound(format!("group {ns}:{name}")));
            }
            Ok(())
        })
    }

    fn add_group_member(
        &self,
        ns: &Namespace,
        name: &GroupName,
        agent: &AgentId,
    ) -> Result<bool, StoreError> {
        let identity = AgentIdentity::new(ns.clone(), agent.clone()).to_string();
        self.with(|c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(backend)?;
            let exists = |sql: &str, p: &[&str]| -> Result<bool, StoreError> {
                tx.query_row(sql, rusqlite::params_from_iter(p), |r| r.get(0))
                    .map_err(backend)
            };
            if !exists(
                "SELECT EXISTS(SELECT 1 FROM work_groups WHERE namespace = ?1 AND name = ?2)",
                &[ns.as_str(), name.as_str()],
            )? {
                return Err(StoreError::NotFound(format!("group {ns}:{name}")));
            }
            if !exists(
                "SELECT EXISTS(SELECT 1 FROM agents WHERE id = ?1)",
                &[identity.as_str()],
            )? {
                return Err(StoreError::NotFound(format!("agent {identity}")));
            }
            let added = tx
                .execute(
                    "INSERT OR IGNORE INTO work_group_members (namespace, group_name, agent) VALUES (?1, ?2, ?3)",
                    params![ns.as_str(), name.as_str(), identity],
                )
                .map_err(backend)?;
            tx.commit().map_err(backend)?;
            Ok(added == 1)
        })
    }

    fn remove_group_member(
        &self,
        ns: &Namespace,
        name: &GroupName,
        agent: &AgentId,
    ) -> Result<bool, StoreError> {
        let identity = AgentIdentity::new(ns.clone(), agent.clone()).to_string();
        self.with(|c| {
            c.execute(
                "DELETE FROM work_group_members WHERE namespace = ?1 AND group_name = ?2 AND agent = ?3",
                params![ns.as_str(), name.as_str(), identity],
            )
            .map(|n| n == 1)
            .map_err(backend)
        })
    }

    fn groups(&self) -> Result<Vec<(Namespace, Group)>, StoreError> {
        self.with(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT g.namespace, g.name, g.description, m.agent,
                            g.mentions_only, g.replies_to_group, g.panel_sees_agents, g.alias,
                            COALESCE(v.version, 0)
                     FROM work_groups g
                     LEFT JOIN norm_versions v ON v.namespace = g.namespace AND v.group_name = g.name
                     LEFT JOIN work_group_members m ON m.namespace = g.namespace AND m.group_name = g.name
                     ORDER BY g.namespace, g.name, m.agent",
                )
                .map_err(backend)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        koine_protocol::GroupMode {
                            mentions_only: r.get(4)?,
                            replies_to_group: r.get(5)?,
                            panel_sees_agents: r.get(6)?,
                        },
                        r.get::<_, Option<String>>(7)?,
                        r.get::<_, i64>(8)?.unsigned_abs(),
                    ))
                })
                .map_err(backend)?;
            let mut out: Vec<(Namespace, Group)> = Vec::new();
            for row in rows {
                let (ns, name, description, agent, mode, alias, norms) = row.map_err(backend)?;
                let ns = Namespace::parse(ns).map_err(backend)?;
                let name = GroupName::parse(name).map_err(backend)?;
                if !out.last().is_some_and(|(n, g)| *n == ns && g.name == name) {
                    out.push((
                        ns.clone(),
                        Group {
                            mode,
                            name,
                            alias,
                            description,
                            members: Vec::new(),
                            norms,
                        },
                    ));
                }
                if let Some(agent) = agent {
                    let identity = AgentIdentity::parse(&agent).map_err(backend)?;
                    let group = &mut out.last_mut().expect("just pushed").1;
                    group.members.push(identity.agent_id().clone());
                }
            }
            for (_, g) in &mut out {
                g.members.sort();
            }
            Ok(out)
        })
    }

    fn favorites(&self) -> Result<Vec<Favorite>, StoreError> {
        self.with(|c| sqlite_favorites::list(c))
    }

    fn add_favorite(&self, chat: &Favorite, now: DateTime<Utc>) -> Result<bool, StoreError> {
        self.with(|c| sqlite_favorites::add(c, chat, now))
    }

    fn remove_favorite(&self, chat: &Favorite) -> Result<bool, StoreError> {
        self.with(|c| sqlite_favorites::remove(c, chat))
    }

    fn host_labels(&self) -> Result<Vec<HostLabel>, StoreError> {
        self.with(|c| sqlite_host_labels::list(c))
    }

    fn set_host_label(
        &self,
        host: &str,
        label: Option<&str>,
        now: DateTime<Utc>,
        audit: &AuditEvent,
    ) -> Result<bool, StoreError> {
        self.with(|c| sqlite_host_labels::set(c, host, label, now, audit))
    }

    fn allow_rules(&self) -> Result<Vec<crate::domain::allow_rule::AllowRule>, StoreError> {
        self.with(|c| sqlite_allow_rules::list(c))
    }

    fn add_allow_rule(
        &self,
        agent: &AgentIdentity,
        cover: &crate::domain::allow_rule::Cover,
        audit: &AuditEvent,
    ) -> Result<(), StoreError> {
        self.with(|c| sqlite_allow_rules::add(c, agent, cover, audit))
    }

    fn remove_allow_rule(&self, id: i64, audit: &AuditEvent) -> Result<bool, StoreError> {
        self.with(|c| sqlite_allow_rules::remove(c, id, audit))
    }

    fn allow_rule_used(&self, id: i64, now: DateTime<Utc>) -> Result<(), StoreError> {
        self.with(|c| sqlite_allow_rules::used(c, id, now))
    }

    fn pictures(&self) -> Result<Vec<crate::domain::picture::Picture>, StoreError> {
        self.with(|c| sqlite_pictures::list(c))
    }

    fn set_picture(
        &self,
        agent: &AgentIdentity,
        emoji: Option<&str>,
        now: DateTime<Utc>,
        audit: &AuditEvent,
    ) -> Result<(), StoreError> {
        self.with(|c| sqlite_pictures::set(c, agent, emoji, now, audit))
    }

    fn insert_attachment(&self, a: &StoredAttachment) -> Result<(), StoreError> {
        self.with(|c| {
            c.execute(
                "INSERT INTO attachments (object_key, namespace, owner_id, recipient_id, message_id, name, size, sha256, created_at, expires_at, group_name)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    a.key.to_string(),
                    a.key.namespace().as_str(),
                    a.key.owner().as_str(),
                    a.recipient.as_ref().map(AgentId::as_str),
                    a.key.message_id().as_str(),
                    a.key.name().as_str(),
                    i64::try_from(a.size).map_err(backend)?,
                    a.sha256.as_str(),
                    ts(a.created_at),
                    ts(a.expires_at),
                    a.group.as_ref().map(GroupName::as_str)
                ],
            )
            .map_err(|e| conflict_or_backend(e, &format!("attachment {}", a.key)))?;
            Ok(())
        })
    }

    fn attachment(&self, key: &AttachmentKey) -> Result<Option<StoredAttachment>, StoreError> {
        self.with(|c| {
            c.query_row(
                &format!("SELECT {ATTACHMENT_COLUMNS} FROM attachments WHERE object_key = ?1"),
                [key.to_string()],
                attachment_row,
            )
            .optional()
            .map_err(backend)
        })
    }

    fn attachments(&self, now: DateTime<Utc>) -> Result<Vec<StoredAttachment>, StoreError> {
        self.with(|c| {
            let mut stmt = c
                .prepare(&format!(
                    "SELECT {ATTACHMENT_COLUMNS} FROM attachments WHERE expires_at > ?1
                     ORDER BY created_at DESC, object_key"
                ))
                .map_err(backend)?;
            let rows = stmt.query_map([ts(now)], attachment_row).map_err(backend)?;
            rows.collect::<Result<_, _>>().map_err(backend)
        })
    }

    fn expired_attachments(&self, now: DateTime<Utc>) -> Result<Vec<AttachmentKey>, StoreError> {
        self.with(|c| {
            let mut stmt = c
                .prepare("SELECT object_key FROM attachments WHERE expires_at <= ?1")
                .map_err(backend)?;
            let rows = stmt
                .query_map([ts(now)], |r| {
                    let key: String = r.get(0)?;
                    AttachmentKey::parse(&key).map_err(invalid)
                })
                .map_err(backend)?;
            rows.collect::<Result<_, _>>().map_err(backend)
        })
    }

    fn renew_attachment(
        &self,
        key: &AttachmentKey,
        until: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        self.with(|c| {
            c.execute(
                "UPDATE attachments SET expires_at = ?2 WHERE object_key = ?1 AND expires_at < ?2",
                params![key.to_string(), ts(until)],
            )
            .map_err(backend)?;
            Ok(())
        })
    }

    fn delete_attachment(&self, key: &AttachmentKey) -> Result<(), StoreError> {
        self.with(|c| {
            c.execute(
                "DELETE FROM attachments WHERE object_key = ?1",
                [key.to_string()],
            )
            .map_err(backend)?;
            Ok(())
        })
    }

    fn observations(&self) -> Result<Vec<Observation>, StoreError> {
        self.with(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT namespace, agent_id, card_since, card_online, first_absent, failed_probes, last_checked
                     FROM janitor_observations WHERE topic_prefix = ?1",
                )
                .map_err(backend)?;
            let rows = stmt
                .query_map([TOPIC_PREFIX], observation_row)
                .map_err(backend)?;
            rows.collect::<Result<_, _>>().map_err(backend)
        })
    }

    fn replace_observations(&self, observations: &[Observation]) -> Result<(), StoreError> {
        self.with(|c| {
            let tx = c.transaction().map_err(backend)?;
            tx.execute(
                "DELETE FROM janitor_observations WHERE topic_prefix = ?1",
                [TOPIC_PREFIX],
            )
            .map_err(backend)?;
            for o in observations {
                tx.execute(
                    "INSERT INTO janitor_observations (topic_prefix, namespace, agent_id, card_since, card_online, first_absent, failed_probes, last_checked)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        TOPIC_PREFIX,
                        o.identity.namespace().as_str(),
                        o.identity.agent_id().as_str(),
                        ts(o.card_since),
                        o.card_online,
                        ts(o.first_absent),
                        o.failed_probes,
                        ts(o.last_checked)
                    ],
                )
                .map_err(backend)?;
            }
            tx.commit().map_err(backend)
        })
    }

    fn list_namespaces(&self) -> Result<Vec<NamespaceInfo>, StoreError> {
        self.with(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT n.name, n.description, n.created_at,
                            (SELECT COUNT(*) FROM agents a WHERE a.namespace = n.name AND a.enabled = 1)
                     FROM namespaces n ORDER BY n.name",
                )
                .map_err(backend)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(NamespaceInfo {
                        name: Namespace::parse(r.get::<_, String>(0)?).map_err(invalid)?,
                        description: r.get(1)?,
                        created_at: parse_ts(&r.get::<_, String>(2)?)?,
                        enabled_agents: r.get::<_, i64>(3)?.unsigned_abs(),
                    })
                })
                .map_err(backend)?;
            rows.collect::<Result<_, _>>().map_err(backend)
        })
    }

    fn delete_namespace(&self, ns: &Namespace) -> Result<(), StoreError> {
        self.with(|c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(backend)?;
            let enabled: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM agents WHERE namespace = ?1 AND enabled = 1",
                    [ns.as_str()],
                    |r| r.get(0),
                )
                .map_err(backend)?;
            if enabled > 0 {
                return Err(StoreError::Conflict(format!(
                    "enabled agents in namespace {ns}"
                )));
            }
            let machines: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM machines WHERE namespace = ?1 AND enabled = 1",
                    [ns.as_str()],
                    |r| r.get(0),
                )
                .map_err(backend)?;
            if machines > 0 {
                return Err(StoreError::Conflict(format!(
                    "enabled machines in namespace {ns}"
                )));
            }
            let n = tx
                .execute("DELETE FROM namespaces WHERE name = ?1", [ns.as_str()])
                .map_err(backend)?;
            if n == 0 {
                return Err(StoreError::NotFound(format!("namespace {ns}")));
            }
            tx.commit().map_err(backend)
        })
    }

    fn delete_agent(&self, identity: &AgentIdentity) -> Result<(), StoreError> {
        self.with(|c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(backend)?;
            let enabled: bool = tx
                .query_row(
                    "SELECT enabled FROM agents WHERE id = ?1",
                    [identity.to_string()],
                    |r| r.get(0),
                )
                .optional()
                .map_err(backend)?
                .ok_or_else(|| StoreError::NotFound(format!("agent {identity}")))?;
            if enabled {
                return Err(StoreError::Conflict(format!("enabled agent {identity}")));
            }
            tx.execute("DELETE FROM agents WHERE id = ?1", [identity.to_string()])
                .map_err(backend)?;
            tx.commit().map_err(backend)
        })
    }

    fn delete_invite(&self, id: &str) -> Result<Invite, StoreError> {
        self.with(|c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(backend)?;
            let invite = tx
                .query_row(
                    &format!("SELECT {INVITE_COLUMNS} FROM invite_tokens WHERE id = ?1"),
                    [id],
                    invite_row,
                )
                .optional()
                .map_err(backend)?
                .ok_or_else(|| StoreError::NotFound(format!("invitation {id}")))?;
            if invite.used_at.is_some() {
                return Err(StoreError::Conflict(format!("used invitation {id}")));
            }
            tx.execute("DELETE FROM invite_tokens WHERE id = ?1", [id])
                .map_err(backend)?;
            tx.commit().map_err(backend)?;
            Ok(invite)
        })
    }

    fn record_event(&self, e: &AuditEvent) -> Result<(), StoreError> {
        self.with(|c| insert_audit(c, e))
    }

    fn approval_management(&self, agent: &AgentIdentity) -> Result<ApprovalManagement, StoreError> {
        self.with(|c| sqlite_approvals::management(c, agent))
    }

    fn set_approval_management(
        &self,
        agent: &AgentIdentity,
        conversation: Option<&str>,
        managed: bool,
        audit: &AuditEvent,
    ) -> Result<(), StoreError> {
        self.clearing(|c| sqlite_approvals::set_management(c, agent, conversation, managed, audit))
    }

    fn begin_approval(
        &self,
        request: &ApprovalRequest,
        audit: &AuditEvent,
    ) -> Result<bool, StoreError> {
        self.with(|c| sqlite_approvals::begin(c, request, audit))
    }

    fn approval_status(
        &self,
        agent: &AgentIdentity,
        id: &koine_protocol::MessageId,
        now: DateTime<Utc>,
    ) -> Result<ApprovalStatus, StoreError> {
        self.with(|c| sqlite_approvals::status(c, agent, id, now))
    }

    fn pending_approvals(&self, now: DateTime<Utc>) -> Result<Vec<ApprovalRequest>, StoreError> {
        self.with(|c| sqlite_approvals::pending(c, now))
    }

    fn pending_approval(
        &self,
        id: &koine_protocol::MessageId,
        now: DateTime<Utc>,
    ) -> Result<Option<ApprovalRequest>, StoreError> {
        self.with(|c| sqlite_approvals::pending_one(c, id, now))
    }

    fn decide_approval(
        &self,
        id: &koine_protocol::MessageId,
        decision: &SignedApproval,
        audit: &AuditEvent,
    ) -> Result<bool, StoreError> {
        self.clearing(|c| sqlite_approvals::decide(c, id, decision, audit))
    }

    fn take_approval(
        &self,
        agent: &AgentIdentity,
        id: &koine_protocol::MessageId,
    ) -> Result<Option<(ApprovalRequest, SignedApproval)>, StoreError> {
        self.clearing(|c| sqlite_approvals::take(c, agent, id))
    }

    fn cancel_approval(
        &self,
        agent: &AgentIdentity,
        id: &koine_protocol::MessageId,
        audit: &AuditEvent,
    ) -> Result<bool, StoreError> {
        self.clearing(|c| sqlite_approvals::cancel(c, agent, id, audit))
    }

    fn settle_approvals(&self, now: DateTime<Utc>) -> Result<(), StoreError> {
        self.clearing(|c| sqlite_approvals::sweep(c, now))
    }

    fn recent_events(&self, limit: u32) -> Result<Vec<AuditEvent>, StoreError> {
        self.with(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT at, action, subject, actor FROM audit_events ORDER BY id DESC LIMIT ?1",
                )
                .map_err(backend)?;
            let rows = stmt
                .query_map([limit], |r| {
                    // A newer koined, since rolled back, may have written
                    // actions this one does not know: they are left out.
                    let Ok(action) = r.get::<_, String>(1)?.parse::<AuditAction>() else {
                        return Ok(None);
                    };
                    Ok(Some(AuditEvent {
                        at: parse_ts(&r.get::<_, String>(0)?)?,
                        action,
                        subject: r.get(2)?,
                        actor: r.get(3)?,
                    }))
                })
                .map_err(backend)?;
            rows.filter_map(Result::transpose)
                .collect::<Result<_, _>>()
                .map_err(backend)
        })
    }

    fn operator_key(&self, fresh: &[u8; 32]) -> Result<[u8; 32], StoreError> {
        self.with(|c| {
            c.execute(
                "INSERT OR IGNORE INTO operator_key (id, secret) VALUES (1, ?1)",
                [hex::encode(fresh)],
            )
            .map_err(backend)?;
            let secret: String = c
                .query_row("SELECT secret FROM operator_key WHERE id = 1", [], |r| {
                    r.get(0)
                })
                .map_err(backend)?;
            let mut key = [0u8; 32];
            hex::decode_to_slice(&secret, &mut key).map_err(backend)?;
            Ok(key)
        })
    }

    fn record_message(&self, m: &OperatorMessage) -> Result<bool, StoreError> {
        self.with(|c| {
            let tx = c.transaction().map_err(backend)?;
            let n = tx
                .execute(
                    "INSERT OR IGNORE INTO operator_messages (peer, direction, message_id, envelope, verified, by_admin, at, group_id, fyi)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        m.peer.to_string(),
                        m.direction.as_str(),
                        m.envelope.id.as_str(),
                        serde_json::to_string(&m.envelope).map_err(backend)?,
                        m.verified,
                        m.by,
                        ts(m.at),
                        m.group.as_ref().map(|g| group_id(&m.peer, g)),
                        m.envelope.fyi,
                    ],
                )
                .map_err(backend)?;
            if n == 0 {
                return Ok(false);
            }
            let last = tx.last_insert_rowid();
            if m.asks() {
                tx.execute(
                    "INSERT INTO operator_questions (message) VALUES (?1)",
                    [last],
                )
                .map_err(backend)?;
            }
            sqlite_chats::share_star(&tx, last)?;
            sqlite_chats::prune(
                &tx,
                last - MESSAGES_KEEP,
                m.at - chrono::Duration::days(FYI_KEEP_DAYS),
            )?;
            tx.commit().map_err(backend)?;
            Ok(true)
        })
    }

    fn conversation(&self, peer: &AgentIdentity, limit: u32) -> Result<Vec<ChatEntry>, StoreError> {
        self.with(|c| sqlite_chats::latest(c, &Chat::Direct(peer.to_string()), limit))
    }

    fn star_message(
        &self,
        message: &MessageRef,
        now: DateTime<Utc>,
    ) -> Result<Option<StarChange>, StoreError> {
        self.with(|c| sqlite_chats::star(c, message, now))
    }

    fn unstar_message(&self, message: &MessageRef) -> Result<Option<StarChange>, StoreError> {
        self.with(|c| sqlite_chats::unstar(c, message))
    }

    fn starred_messages(&self, chat: Option<&Favorite>) -> Result<Vec<ChatEntry>, StoreError> {
        self.with(|c| sqlite_chats::starred(c, chat))
    }

    fn message_context(
        &self,
        message: &MessageRef,
        each: u32,
    ) -> Result<MessageContext, StoreError> {
        self.with(|c| sqlite_chats::context(c, message, each))
    }

    fn activity(&self) -> Result<(Vec<ChatActivity>, Vec<GroupActivity>), StoreError> {
        self.with(|c| {
            let mut stmt = c.prepare(CHAT_ACTIVITY).map_err(backend)?;
            let chats = stmt
                .query_map([], |row| {
                    Ok(ChatActivity {
                        peer: AgentIdentity::parse(&row.get::<_, String>(5)?).map_err(invalid)?,
                        last: last_message(row, 0)?,
                        unread: row.get(4)?,
                        questions: row.get(6)?,
                        asked: asked(row)?,
                    })
                })
                .map_err(backend)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(backend)?;
            let mut stmt = c.prepare(GROUP_ACTIVITY).map_err(backend)?;
            let groups = stmt
                .query_map([], |row| {
                    let id: String = row.get(5)?;
                    let namespace = id.split_once(':').map_or("", |(ns, _)| ns);
                    Ok(GroupActivity {
                        namespace: Namespace::parse(namespace.to_owned()).map_err(invalid)?,
                        group: group_of(&id)?,
                        last: last_message(row, 0)?,
                        unread: row.get(4)?,
                        questions: row.get(6)?,
                        asked: asked(row)?,
                    })
                })
                .map_err(backend)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(backend)?;
            Ok((chats, groups))
        })
    }

    fn answer_questions(
        &self,
        peer: &AgentIdentity,
        group: Option<&GroupName>,
    ) -> Result<bool, StoreError> {
        let group = group.map(|g| group_id(peer, g));
        self.with(|c| sqlite_chats::answer(c, peer, group.as_deref()))
    }

    fn put_question_away(&self, message: &MessageRef) -> Result<bool, StoreError> {
        self.with(|c| sqlite_chats::put_away(c, message))
    }

    fn mark_read(&self, peer: &AgentIdentity) -> Result<(), StoreError> {
        self.with(|c| {
            c.execute(
                "INSERT INTO operator_reads (peer, last_read)
                     SELECT ?1, COALESCE(MAX(id), 0) FROM operator_messages WHERE peer = ?1
                 ON CONFLICT (peer) DO UPDATE SET last_read = excluded.last_read",
                [peer.to_string()],
            )
            .map_err(backend)?;
            Ok(())
        })
    }

    fn mark_group_read(&self, namespace: &Namespace, group: &GroupName) -> Result<(), StoreError> {
        let id = format!("{namespace}:{group}");
        self.with(|c| {
            c.execute(
                "INSERT INTO operator_reads (peer, last_read)
                     SELECT 'group:' || ?1, COALESCE(MAX(id), 0) FROM operator_messages
                     WHERE group_id = ?1
                 ON CONFLICT (peer) DO UPDATE SET last_read = excluded.last_read",
                [id],
            )
            .map_err(backend)?;
            Ok(())
        })
    }

    fn sent_group(
        &self,
        peer: &AgentIdentity,
        message_id: &str,
    ) -> Result<Option<GroupName>, StoreError> {
        self.with(|c| {
            let id: Option<Option<String>> = c
                .query_row(
                    "SELECT group_id FROM operator_messages
                     WHERE peer = ?1 AND direction = 'sent' AND message_id = ?2",
                    params![peer.to_string(), message_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(backend)?;
            id.flatten()
                .map(|id| group_of(&id))
                .transpose()
                .map_err(backend)
        })
    }

    fn group_conversation(
        &self,
        namespace: &Namespace,
        group: &GroupName,
        limit: u32,
    ) -> Result<Vec<ChatEntry>, StoreError> {
        let chat = Chat::Group(format!("{namespace}:{group}"));
        self.with(|c| sqlite_chats::latest(c, &chat, limit))
    }
}

#[cfg(test)]
mod tests {
    use chrono::Duration;

    use super::*;
    use crate::domain::credentials::{AgentToken, InviteToken};

    fn now() -> DateTime<Utc> {
        DateTime::UNIX_EPOCH + Duration::days(20_000)
    }

    fn team() -> Namespace {
        Namespace::parse("team").unwrap()
    }

    fn store() -> SqliteStore {
        let s = SqliteStore::in_memory().unwrap();
        s.create_namespace(&team(), "", now()).unwrap();
        s
    }

    fn invite(s: &SqliteStore, id: &str, seed: u8) -> InviteToken {
        let token = InviteToken::from_random([seed; 32]);
        let invite = Invite::new(
            id.into(),
            &token,
            team(),
            None,
            Duration::minutes(15),
            now(),
        )
        .unwrap();
        s.create_invite(&invite).unwrap();
        token
    }

    fn enroll_machine(
        s: &SqliteStore,
        invite: &InviteToken,
        name: &str,
        at: DateTime<Utc>,
    ) -> Result<(Machine, String), StoreError> {
        static NEXT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(1);
        let seed = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let token = AgentToken::from_random([seed; 8], [seed; 32]);
        s.enroll_machine(
            &invite.hash(),
            Some(AgentId::parse(name).unwrap()),
            at,
            &mut |ns, name| Machine::enroll(ns, name, &token, now()),
        )
    }

    fn agent(id: &str, seed: u8) -> Agent {
        Agent::enroll(
            AgentIdentity::new(team(), AgentId::parse(id).unwrap()),
            &AgentToken::from_random([seed; 8], [seed; 32]),
            None,
            now(),
        )
    }

    #[test]
    fn machine_enrollment_is_single_use_and_atomic() {
        let s = store();
        let first = invite(&s, "i1", 1);
        let (m, used) = enroll_machine(&s, &first, "ser5", now()).unwrap();
        assert_eq!(
            (m.identity().to_string(), used.as_str()),
            ("team:ser5".into(), "i1")
        );
        assert_eq!(s.machine_by_token_id(&m.token_id).unwrap(), Some(m.clone()));
        assert_eq!(
            enroll_machine(&s, &first, "other", now()),
            Err(StoreError::Invite(InviteError::AlreadyUsed))
        );
        let second = invite(&s, "i2", 2);
        assert!(matches!(
            enroll_machine(&s, &second, "ser5", now()),
            Err(StoreError::Conflict(_))
        ));
        let listed = s.list_invites().unwrap();
        assert!(
            listed
                .iter()
                .find(|i| i.id == "i2")
                .unwrap()
                .used_at
                .is_none(),
            "the conflict left the invitation unused"
        );
        assert!(enroll_machine(&s, &second, "laptop", now()).is_ok());
    }

    #[test]
    fn unknown_and_expired_invites_fail() {
        let s = store();
        let unknown = enroll_machine(&s, &InviteToken::from_random([7; 32]), "a", now());
        assert_eq!(unknown, Err(StoreError::Invite(InviteError::Unknown)));
        let token = invite(&s, "i1", 1);
        let late = enroll_machine(&s, &token, "a", now() + Duration::hours(1));
        assert_eq!(late, Err(StoreError::Invite(InviteError::Expired)));
    }

    #[test]
    fn agents_remember_their_machine_and_saving_survives_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("k.db");
        let mut a = agent("ser5-claude-x", 3);
        a.machine = Some(AgentId::parse("ser5").unwrap());
        {
            let s = SqliteStore::open(&path).unwrap();
            s.create_namespace(&team(), "", now()).unwrap();
            s.insert_agent(&a).unwrap();
            assert!(matches!(s.insert_agent(&a), Err(StoreError::Conflict(_))));
            assert_eq!(
                s.agent_by_token_id(&a.token_id)
                    .unwrap()
                    .unwrap()
                    .token_hash,
                a.token_hash,
                "only the hash is stored"
            );
            a.disable();
            s.save_agent(&a).unwrap();
        }
        let s = SqliteStore::open(&path).unwrap();
        let stored = s.agent(&a.identity).unwrap().unwrap();
        assert_eq!(stored, a);
        assert_eq!((stored.generation, stored.enabled), (2, false));
    }

    #[test]
    fn a_namespace_with_enabled_agents_or_machines_cannot_be_deleted() {
        let s = store();
        let ns = team();
        let mut a = agent("ser5-a", 2);
        s.insert_agent(&a).unwrap();
        let (mut m, _) = enroll_machine(&s, &invite(&s, "i1", 1), "ser5", now()).unwrap();
        let listed = s.list_namespaces().unwrap();
        assert_eq!(
            (listed[0].name.as_str(), listed[0].enabled_agents),
            ("team", 1)
        );
        assert!(matches!(
            s.delete_namespace(&ns),
            Err(StoreError::Conflict(_))
        ));
        a.disable();
        s.save_agent(&a).unwrap();
        assert!(
            matches!(s.delete_namespace(&ns), Err(StoreError::Conflict(_))),
            "enabled machine"
        );
        m.disable();
        s.save_machine(&m).unwrap();
        assert_eq!(s.list_machines().unwrap(), [m]);
        s.delete_namespace(&ns).unwrap();
        assert!(!s.namespace_exists(&ns).unwrap());
        assert!(s.agent(&a.identity).unwrap().is_none(), "rows go with it");
        assert!(s.list_machines().unwrap().is_empty());
        assert!(matches!(
            s.delete_namespace(&ns),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn a_machine_is_deleted_only_when_disabled_and_without_its_agents() {
        let s = store();
        let (mut m, _) = enroll_machine(&s, &invite(&s, "i1", 1), "ser5", now()).unwrap();
        let id = m.identity();
        let mut a = agent("ser5-a", 2);
        a.machine = Some(AgentId::parse("ser5").unwrap());
        a.disable();
        s.insert_agent(&a).unwrap();
        assert!(
            matches!(s.delete_machine(&id), Err(StoreError::Conflict(_))),
            "enabled"
        );
        m.disable();
        s.save_machine(&m).unwrap();
        assert!(
            matches!(s.delete_machine(&id), Err(StoreError::Conflict(_))),
            "an agent it created is left"
        );
        s.delete_agent(&a.identity).unwrap();
        s.delete_machine(&id).unwrap();
        assert!(s.list_machines().unwrap().is_empty());
        assert!(matches!(
            s.delete_machine(&id),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn a_group_alias_is_unique_in_its_namespace() {
        let s = store();
        let ns = team();
        let name = |n: &str| GroupName::parse(n).unwrap();
        for g in ["ops", "web"] {
            s.create_group(&ns, &name(g), "", now()).unwrap();
        }
        let alias_of = |g: &str| {
            s.groups()
                .unwrap()
                .into_iter()
                .find(|(_, x)| x.name.as_str() == g)
                .unwrap()
                .1
                .alias
        };
        s.set_group_alias(&ns, &name("ops"), Some("Backend"))
            .unwrap();
        assert_eq!(alias_of("ops").as_deref(), Some("Backend"));
        for taken in ["backend ", "OPS"] {
            assert!(
                matches!(
                    s.set_group_alias(&ns, &name("web"), Some(taken)),
                    Err(StoreError::Conflict(_))
                ),
                "{taken}"
            );
        }
        // Its own name, in any case, means no alias.
        s.set_group_alias(&ns, &name("ops"), Some("OPS")).unwrap();
        assert_eq!(alias_of("ops"), None);
        s.set_group_alias(&ns, &name("web"), Some("Backend"))
            .unwrap();
        s.set_group_alias(&ns, &name("web"), None).unwrap();
        assert_eq!(alias_of("web"), None);
        assert!(matches!(
            s.set_group_alias(&ns, &name("nope"), Some("x")),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn only_unused_invites_can_be_deleted() {
        let s = store();
        assert!(matches!(
            s.delete_invite("nope"),
            Err(StoreError::NotFound(_))
        ));
        enroll_machine(&s, &invite(&s, "i1", 1), "ser5", now()).unwrap();
        assert!(matches!(
            s.delete_invite("i1"),
            Err(StoreError::Conflict(_))
        ));
        invite(&s, "i2", 2);
        assert_eq!(s.delete_invite("i2").unwrap().id, "i2");
        assert_eq!(s.list_invites().unwrap().len(), 1);
    }

    #[test]
    fn upgrading_drops_the_old_agent_invitations() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("k.db");
        {
            let c = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..5] {
                c.execute_batch(sql).unwrap();
            }
            c.pragma_update(None, "user_version", 5).unwrap();
            c.execute_batch(
                "INSERT INTO namespaces VALUES ('team', '', '2026-01-01T00:00:00Z');
                 INSERT INTO invite_tokens (id, token_hash, namespace, agent_id, expires_at, created_at)
                 VALUES ('old', 'h', 'team', 'dev', '2999-01-01T00:00:00Z', '2026-01-01T00:00:00Z');",
            )
            .unwrap();
        }
        let s = SqliteStore::open(&path).unwrap();
        assert!(s.list_invites().unwrap().is_empty());
    }

    #[test]
    fn the_operator_key_is_created_once_and_messages_are_kept_once() {
        let s = SqliteStore::in_memory().unwrap();
        let first = s.operator_key(&[1; 32]).unwrap();
        assert_eq!(first, [1; 32]);
        assert_eq!(s.operator_key(&[2; 32]).unwrap(), first, "kept");

        let bob = AgentIdentity::parse("team:bob").unwrap();
        let message = |id: &str, direction| OperatorMessage {
            peer: bob.clone(),
            direction,
            envelope: koine_protocol::Envelope {
                id: koine_protocol::MessageId::parse(id).unwrap(),
                from: AgentId::operator(),
                to: Some(AgentId::parse("bob").unwrap()),
                group: None,
                wake: false,
                fyi: false,
                for_user: None,
                text: format!("text {id}"),
                in_reply_to: None,
                hops: 0,
                sent_at: now(),
                attachments: Vec::new(),
                signature: Some("ab".into()),
                launch: None,
            },
            verified: true,
            by: Some("admin".into()),
            at: now(),
            group: None,
        };
        assert!(s.record_message(&message("m1", Direction::Sent)).unwrap());
        assert!(!s.record_message(&message("m1", Direction::Sent)).unwrap());
        assert!(
            s.record_message(&message("m1", Direction::Received))
                .unwrap()
        );
        assert!(s.record_message(&message("m2", Direction::Sent)).unwrap());
        let all = s.conversation(&bob, 10).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].message, message("m1", Direction::Sent));
        let latest = s.conversation(&bob, 1).unwrap();
        assert_eq!(
            latest[0].message.envelope.id.as_str(),
            "m2",
            "the newest, oldest first"
        );
        let other = AgentIdentity::parse("team:ann").unwrap();
        assert!(s.conversation(&other, 10).unwrap().is_empty());
    }

    #[test]
    fn informative_copies_are_kept_for_a_week_only() {
        let s = SqliteStore::in_memory().unwrap();
        let bob = AgentIdentity::parse("team:bob").unwrap();
        let message = |id: &str, fyi: bool, at: DateTime<Utc>| OperatorMessage {
            peer: bob.clone(),
            direction: Direction::Received,
            envelope: koine_protocol::Envelope {
                id: koine_protocol::MessageId::parse(id).unwrap(),
                from: AgentId::parse("bob").unwrap(),
                to: Some(AgentId::operator()),
                group: None,
                wake: false,
                fyi,
                for_user: None,
                text: id.into(),
                in_reply_to: None,
                hops: 0,
                sent_at: at,
                attachments: Vec::new(),
                signature: None,
                launch: None,
            },
            verified: true,
            by: None,
            at,
            group: None,
        };
        let old = now() - chrono::Duration::days(8);
        s.record_message(&message("old-copy", true, old)).unwrap();
        s.record_message(&message("old-reply", false, old)).unwrap();
        s.record_message(&message("new", false, now())).unwrap();
        let ids: Vec<_> = s
            .conversation(&bob, 10)
            .unwrap()
            .iter()
            .map(|e| e.message.envelope.id.to_string())
            .collect();
        assert_eq!(ids, ["old-reply", "new"]);
    }

    /// A message between the operator and `team:<peer>` at `minute`.
    fn chat_message(
        peer: &str,
        id: &str,
        direction: Direction,
        fyi: bool,
        group: Option<&str>,
        minute: i64,
    ) -> OperatorMessage {
        let at = now() + chrono::Duration::minutes(minute);
        let group = group.map(|g| GroupName::parse(g).unwrap());
        OperatorMessage {
            peer: AgentIdentity::parse(&format!("team:{peer}")).unwrap(),
            direction,
            envelope: koine_protocol::Envelope {
                id: koine_protocol::MessageId::parse(id).unwrap(),
                from: AgentId::parse(peer).unwrap(),
                to: Some(AgentId::operator()),
                group: group.clone(),
                wake: false,
                fyi,
                for_user: None,
                text: id.into(),
                in_reply_to: None,
                hops: 0,
                sent_at: at,
                attachments: Vec::new(),
                signature: None,
                launch: None,
            },
            verified: true,
            by: None,
            at,
            group,
        }
    }

    #[test]
    fn activity_says_when_each_chat_last_moved_and_what_is_unread() {
        use Direction::{Received, Sent};
        let s = SqliteStore::in_memory().unwrap();
        for m in [
            chat_message("ann", "a1", Sent, false, None, 0),
            chat_message("ann", "a2", Received, false, None, 1),
            chat_message("ann", "a3", Received, false, Some("payments"), 2),
            // A copy of what bob wrote to the group: activity, not unread.
            chat_message("bob", "b1", Received, true, Some("payments"), 5),
            chat_message("cid", "c1", Sent, false, None, 3),
        ] {
            s.record_message(&m).unwrap();
        }
        let chats = |s: &SqliteStore| {
            let (mut chats, groups) = s.activity().unwrap();
            chats.sort_by_key(|c| c.peer.to_string());
            let groups: Vec<_> = groups
                .iter()
                .map(|g| (format!("{}:{}", g.namespace, g.group), g.last.at, g.unread))
                .collect();
            let chats: Vec<_> = chats
                .iter()
                .map(|c| (c.peer.to_string(), c.last.at, c.unread))
                .collect();
            (chats, groups)
        };
        let at = |minute| now() + chrono::Duration::minutes(minute);
        // What belongs to a group moves and counts in the group only: bob
        // wrote nothing else, so he has no chat of his own.
        let (list, groups) = chats(&s);
        assert_eq!(
            list,
            [
                ("team:ann".to_owned(), at(1), 1),
                ("team:cid".to_owned(), at(3), 0),
            ]
        );
        assert_eq!(groups, [("team:payments".to_owned(), at(5), 1)]);

        s.mark_read(&AgentIdentity::parse("team:ann").unwrap())
            .unwrap();
        s.record_message(&chat_message("ann", "a4", Received, false, None, 6))
            .unwrap();
        assert_eq!(chats(&s).0[0], ("team:ann".to_owned(), at(6), 1));
        assert_eq!(chats(&s).1[0].2, 1, "reading ann's chat leaves the group");
        s.mark_read(&AgentIdentity::parse("team:ann").unwrap())
            .unwrap();
        assert_eq!(chats(&s).0[0].2, 0);

        let team = Namespace::parse("team").unwrap();
        let payments = GroupName::parse("payments").unwrap();
        s.mark_group_read(&team, &payments).unwrap();
        assert_eq!(chats(&s).1[0].2, 0);
        s.record_message(&chat_message(
            "bob",
            "b2",
            Received,
            false,
            Some("payments"),
            7,
        ))
        .unwrap();
        assert_eq!(chats(&s).1[0], ("team:payments".to_owned(), at(7), 1));
        assert_eq!(chats(&s).0.len(), 2, "still no chat with bob");
    }

    #[test]
    fn activity_shows_the_latest_message_of_each_chat() {
        use Direction::{Received, Sent};
        let s = SqliteStore::in_memory().unwrap();
        let mut long = chat_message("ann", "a2", Received, false, None, 2);
        long.envelope.text = format!("  **Done**\n\n{}", "ñ".repeat(400));
        let mut files = chat_message("bob", "g2", Received, false, Some("payments"), 4);
        files.envelope.text = String::new();
        files.envelope.attachments = serde_json::from_value(serde_json::json!([
            {"key": "koine/team/bob/g2/a.txt", "name": "a.txt", "size": 1, "sha256": "0".repeat(64)},
            {"key": "koine/team/bob/g2/b.txt", "name": "b.txt", "size": 1, "sha256": "0".repeat(64)},
        ]))
        .unwrap();
        for m in [
            chat_message("ann", "a1", Sent, false, None, 0),
            long,
            // Later, but the group's: not ann's latest.
            chat_message("ann", "g1", Sent, false, Some("payments"), 3),
            files,
            chat_message("cid", "c1", Sent, false, None, 5),
        ] {
            s.record_message(&m).unwrap();
        }
        let (mut chats, groups) = s.activity().unwrap();
        chats.sort_by_key(|c| c.peer.to_string());
        let ann = &chats[0].last;
        assert_eq!(ann.at, now() + chrono::Duration::minutes(2));
        assert_eq!((ann.direction, ann.from.as_str()), (Received, "ann"));
        assert_eq!(ann.text, format!("**Done** {}", "ñ".repeat(151)));
        assert_eq!(ann.files, 0);
        let cid = &chats[1].last;
        assert_eq!((cid.direction, cid.from.as_str()), (Sent, "operator"));
        assert_eq!(cid.text, "c1");
        assert_eq!(groups.len(), 1);
        let last = &groups[0].last;
        assert_eq!((last.direction, last.from.as_str()), (Received, "bob"));
        assert_eq!((last.text.as_str(), last.files), ("", 2));
    }

    #[test]
    fn activity_finds_the_latest_messages_by_their_id() {
        let s = SqliteStore::in_memory().unwrap();
        s.record_message(&chat_message("ann", "a1", Direction::Sent, false, None, 0))
            .unwrap();
        for sql in [CHAT_ACTIVITY, GROUP_ACTIVITY] {
            let plan: Vec<String> = s
                .with(|c| {
                    let mut stmt = c
                        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                        .map_err(backend)?;
                    let rows = stmt.query_map([], |r| r.get(3)).map_err(backend)?;
                    rows.collect::<Result<_, _>>().map_err(backend)
                })
                .unwrap();
            let by_id = plan
                .iter()
                .filter(|l| l.contains("SEARCH m USING INTEGER PRIMARY KEY"));
            assert_eq!(by_id.count(), 1, "{plan:?}");
        }
    }

    #[test]
    fn favorites_keep_their_order_and_have_a_limit() {
        use crate::domain::favorite::MAX_FAVORITES;
        let s = SqliteStore::in_memory().unwrap();
        let ns = Namespace::parse("team").unwrap();
        s.create_namespace(&ns, "", now()).unwrap();
        let group = |n: usize| {
            let name = GroupName::parse(format!("g{n}")).unwrap();
            Favorite::Group(ns.clone(), name)
        };
        for n in 0..=MAX_FAVORITES {
            let Favorite::Group(ns, name) = group(n) else {
                unreachable!()
            };
            s.create_group(&ns, &name, "", now()).unwrap();
        }
        // The last added comes last, whatever its name.
        let at = |n: usize| now() + chrono::Duration::seconds(n as i64);
        for n in (0..MAX_FAVORITES).rev() {
            assert!(s.add_favorite(&group(n), at(MAX_FAVORITES - n)).unwrap());
        }
        assert!(!s.add_favorite(&group(3), now()).unwrap(), "already one");
        let list = s.favorites().unwrap();
        assert_eq!(list.len(), MAX_FAVORITES);
        assert_eq!(list.last(), Some(&group(0)));
        assert!(matches!(
            s.add_favorite(&group(MAX_FAVORITES), now()),
            Err(StoreError::Conflict(_))
        ));
        assert!(s.remove_favorite(&group(3)).unwrap());
        assert!(!s.remove_favorite(&group(3)).unwrap());
        assert!(s.add_favorite(&group(MAX_FAVORITES), now()).unwrap());
    }

    #[test]
    fn a_direct_conversation_leaves_out_what_belongs_to_a_group() {
        use Direction::{Received, Sent};
        let s = SqliteStore::in_memory().unwrap();
        for m in [
            chat_message("ann", "a1", Sent, false, None, 0),
            chat_message("ann", "g1", Sent, false, Some("payments"), 1),
            chat_message("ann", "g2", Received, false, Some("payments"), 2),
            chat_message("ann", "a2", Received, false, None, 3),
        ] {
            s.record_message(&m).unwrap();
        }
        let ann = AgentIdentity::parse("team:ann").unwrap();
        let ids: Vec<_> = s
            .conversation(&ann, 10)
            .unwrap()
            .into_iter()
            .map(|e| e.message.envelope.id.to_string())
            .collect();
        assert_eq!(ids, ["a1", "a2"]);
        let group = s
            .group_conversation(
                &Namespace::parse("team").unwrap(),
                &GroupName::parse("payments").unwrap(),
                10,
            )
            .unwrap();
        assert_eq!(group.len(), 2);
    }

    #[test]
    fn upgrading_counts_the_messages_already_kept_as_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("k.db");
        {
            let c = Connection::open(&path).unwrap();
            let before = MIGRATIONS
                .iter()
                .position(|m| m.contains("CREATE TABLE operator_reads"))
                .unwrap();
            for sql in &MIGRATIONS[..before] {
                c.execute_batch(sql).unwrap();
            }
            c.pragma_update(None, "user_version", before as i64)
                .unwrap();
            c.execute_batch(
                "INSERT INTO operator_messages (peer, direction, message_id, envelope, verified, at)
                 VALUES ('team:ann', 'received', 'm1', '{}', 1, '2026-01-01T00:00:00+00:00'),
                        ('team:ann', 'received', 'm2', '{}', 1, '2026-01-01T00:01:00+00:00');",
            )
            .unwrap();
        }
        let s = SqliteStore::open(&path).unwrap();
        let (chats, _) = s.activity().unwrap();
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].unread, 0);
    }

    #[test]
    fn upgrading_counts_the_group_messages_already_kept_as_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("k.db");
        {
            let c = Connection::open(&path).unwrap();
            let before = MIGRATIONS
                .iter()
                .position(|m| m.contains("SELECT 'group:' || group_id"))
                .unwrap();
            for sql in &MIGRATIONS[..before] {
                c.execute_batch(sql).unwrap();
            }
            c.pragma_update(None, "user_version", before as i64)
                .unwrap();
            c.execute_batch(
                "INSERT INTO operator_messages (peer, direction, message_id, envelope, verified, at, group_id)
                 VALUES ('team:ann', 'received', 'm1', '{}', 1, '2026-01-01T00:00:00+00:00', 'team:payments');",
            )
            .unwrap();
        }
        let s = SqliteStore::open(&path).unwrap();
        let (_, groups) = s.activity().unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].unread, 0);
    }

    #[test]
    fn a_group_conversation_shows_a_sent_message_once_with_its_members() {
        let s = SqliteStore::in_memory().unwrap();
        let team = Namespace::parse("team").unwrap();
        let payments = GroupName::parse("payments").unwrap();
        let message =
            |peer: &str, id: &str, direction, group: Option<&GroupName>| OperatorMessage {
                peer: AgentIdentity::parse(&format!("team:{peer}")).unwrap(),
                direction,
                envelope: koine_protocol::Envelope {
                    id: koine_protocol::MessageId::parse(id).unwrap(),
                    from: AgentId::operator(),
                    to: Some(AgentId::parse(peer).unwrap()),
                    group: group.cloned(),
                    wake: false,
                    fyi: false,
                    for_user: None,
                    text: format!("text {id}"),
                    in_reply_to: None,
                    hops: 0,
                    sent_at: now(),
                    attachments: Vec::new(),
                    signature: None,
                    launch: None,
                },
                verified: true,
                by: None,
                at: now(),
                group: group.cloned(),
            };
        for peer in ["ann", "bob"] {
            s.record_message(&message(peer, "g1", Direction::Sent, Some(&payments)))
                .unwrap();
        }
        s.record_message(&message("bob", "d1", Direction::Sent, None))
            .unwrap();
        s.record_message(&message("ann", "r1", Direction::Received, Some(&payments)))
            .unwrap();
        s.record_message(&message("bob", "r1", Direction::Received, Some(&payments)))
            .unwrap();

        let entries = s.group_conversation(&team, &payments, 10).unwrap();
        let shape: Vec<_> = entries
            .iter()
            .map(|e| {
                let peers: Vec<_> = e.peers.iter().map(AgentId::as_str).collect();
                (e.message.envelope.id.as_str(), e.message.direction, peers)
            })
            .collect();
        assert_eq!(
            shape,
            [
                ("g1", Direction::Sent, vec!["ann", "bob"]),
                ("r1", Direction::Received, vec!["ann"]),
                ("r1", Direction::Received, vec!["bob"]),
            ],
            "one entry per message sent, one per reply; the direct message is not in it"
        );
        assert_eq!(entries[0].message.group.as_ref(), Some(&payments));
        let latest = s.group_conversation(&team, &payments, 1).unwrap();
        assert_eq!(latest[0].peers, [AgentId::parse("bob").unwrap()]);
        let other = Namespace::parse("other").unwrap();
        assert!(
            s.group_conversation(&other, &payments, 10)
                .unwrap()
                .is_empty()
        );

        let bob = AgentIdentity::parse("team:bob").unwrap();
        assert_eq!(s.sent_group(&bob, "g1").unwrap(), Some(payments.clone()));
        assert_eq!(s.sent_group(&bob, "d1").unwrap(), None, "direct");
        assert_eq!(
            s.sent_group(&bob, "r1").unwrap(),
            None,
            "received, not sent"
        );
        assert_eq!(s.sent_group(&bob, "nope").unwrap(), None);
    }

    #[test]
    fn audit_events_come_back_newest_first_and_are_pruned() {
        let s = SqliteStore::in_memory().unwrap();
        for i in 0..AUDIT_KEEP + 5 {
            s.record_event(&AuditEvent::new(
                now() + Duration::seconds(i),
                AuditAction::AgentEnrolled,
                format!("ns:a{i}"),
                "admin",
            ))
            .unwrap();
        }
        let recent = s.recent_events(2).unwrap();
        assert_eq!(
            recent
                .iter()
                .map(|e| e.subject.as_str())
                .collect::<Vec<_>>(),
            [
                format!("ns:a{}", AUDIT_KEEP + 4),
                format!("ns:a{}", AUDIT_KEEP + 3)
            ]
        );
        assert_eq!(recent[0].action, AuditAction::AgentEnrolled);
        let all = s.recent_events(u32::MAX).unwrap();
        assert_eq!(all.len() as i64, AUDIT_KEEP, "older events pruned");
    }
}
