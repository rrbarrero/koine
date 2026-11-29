//! SQLite storage with embedded migrations.

use std::path::Path;
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use koine_protocol::{AgentId, AgentIdentity, AttachmentKey, Namespace, PublicKey, Sha256};
use rusqlite::{Connection, ErrorCode, OptionalExtension, Row, TransactionBehavior, params};

use crate::domain::agent::Agent;
use crate::domain::attachment::StoredAttachment;
use crate::domain::audit::{AuditAction, AuditEvent};
use crate::domain::invite::{Invite, InviteError};
use crate::domain::janitor::Observation;
use crate::ports::{NamespaceInfo, Store, StoreError};

/// Migrations, applied in order; `PRAGMA user_version` records progress.
const MIGRATIONS: &[&str] = &[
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
];

/// Audit events kept; older ones are pruned as new ones arrive.
const AUDIT_KEEP: i64 = 10_000;

fn backend(e: impl std::fmt::Display) -> StoreError {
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

fn ts(t: DateTime<Utc>) -> String {
    t.to_rfc3339()
}

fn parse_ts(s: &str) -> rusqlite::Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
        })
}

fn invalid<E: std::error::Error + Send + Sync + 'static>(e: E) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
}

const AGENT_COLUMNS: &str =
    "id, token_id, token_hash, credential_generation, public_key, enabled, created_at";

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
    })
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

const INVITE_COLUMNS: &str = "id, token_hash, namespace, agent_id, target_hint, expires_at, used_at, created_at, recovery_generation";

fn invite_row(row: &Row<'_>) -> rusqlite::Result<Invite> {
    let ns: String = row.get(2)?;
    let agent: Option<String> = row.get(3)?;
    let used: Option<String> = row.get(6)?;
    Ok(Invite {
        id: row.get(0)?,
        token_hash: row.get(1)?,
        namespace: Namespace::parse(ns).map_err(invalid)?,
        agent_id: agent.map(AgentId::parse).transpose().map_err(invalid)?,
        target_hint: row.get(4)?,
        expires_at: parse_ts(&row.get::<_, String>(5)?)?,
        used_at: used.as_deref().map(parse_ts).transpose()?,
        created_at: parse_ts(&row.get::<_, String>(7)?)?,
        recovery_generation: row
            .get::<_, Option<i64>>(8)?
            .map(u64::try_from)
            .transpose()
            .map_err(invalid)?,
    })
}

/// Topic root the janitor observations belong to.
const TOPIC_PREFIX: &str = koine_protocol::topics::ROOT;

const ATTACHMENT_COLUMNS: &str = "object_key, recipient_id, size, sha256, created_at, expires_at";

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
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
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

    fn with<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let mut conn = self.conn.lock().map_err(backend)?;
        f(&mut conn)
    }
}

impl Store for SqliteStore {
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
                "INSERT INTO invite_tokens (id, token_hash, namespace, agent_id, target_hint, expires_at, used_at, created_at, recovery_generation)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    i.id,
                    i.token_hash,
                    i.namespace.as_str(),
                    i.agent_id.as_ref().map(AgentId::as_str),
                    i.target_hint,
                    ts(i.expires_at),
                    i.used_at.map(ts),
                    ts(i.created_at),
                    i.recovery_generation.map(i64::try_from).transpose().map_err(backend)?,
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

    fn enroll(
        &self,
        invite_hash: &str,
        requested: Option<AgentId>,
        now: DateTime<Utc>,
        make: &mut dyn FnMut(AgentIdentity) -> Agent,
    ) -> Result<(Agent, String), StoreError> {
        self.with(|c| {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(backend)?;
            let mut invite = tx
                .query_row(
                    &format!("SELECT {INVITE_COLUMNS} FROM invite_tokens WHERE token_hash = ?1"),
                    [invite_hash],
                    invite_row,
                )
                .optional()
                .map_err(backend)?
                .ok_or(InviteError::Unknown)?;
            let agent_id = invite.redeem(requested, now)?;
            let mut agent = make(AgentIdentity::new(invite.namespace.clone(), agent_id));
            if let Some(generation) = invite.recovery_generation {
                let previous = agent_by_id(&tx, &agent.identity)?
                    .filter(|old| !old.enabled && old.generation == generation)
                    .ok_or(InviteError::StaleRecovery)?;
                if agent.public_key.is_none() || agent.public_key == previous.public_key {
                    return Err(InviteError::RecoveryKeyRequired.into());
                }
                agent.generation = previous.generation + 1;
                agent.created_at = previous.created_at;
                update_agent(&tx, &agent)?;
            } else {
                tx.execute(
                "INSERT INTO agents (id, namespace, agent_id, token_id, token_hash, credential_generation, public_key, enabled, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        agent.identity.to_string(),
                        agent.identity.namespace().as_str(),
                        agent.identity.agent_id().as_str(),
                        agent.token_id,
                        agent.token_hash,
                        i64::try_from(agent.generation).map_err(backend)?,
                        agent.public_key.map(|k| k.to_string()),
                        agent.enabled,
                        ts(agent.created_at)
                    ],
                )
                .map_err(|e| conflict_or_backend(e, &format!("agent {}", agent.identity)))?;
            }
            tx.execute(
                "UPDATE invite_tokens SET used_at = ?1 WHERE id = ?2",
                params![invite.used_at.map(ts), invite.id],
            )
            .map_err(backend)?;
            tx.commit().map_err(backend)?;
            Ok((agent, invite.id))
        })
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

    fn insert_attachment(&self, a: &StoredAttachment) -> Result<(), StoreError> {
        self.with(|c| {
            c.execute(
                "INSERT INTO attachments (object_key, namespace, owner_id, recipient_id, message_id, name, size, sha256, created_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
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
                    ts(a.expires_at)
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
            let n = tx
                .execute("DELETE FROM namespaces WHERE name = ?1", [ns.as_str()])
                .map_err(backend)?;
            if n == 0 {
                return Err(StoreError::NotFound(format!("namespace {ns}")));
            }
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
        self.with(|c| {
            c.execute(
                "INSERT INTO audit_events (at, action, subject, actor) VALUES (?1, ?2, ?3, ?4)",
                params![ts(e.at), e.action.as_str(), e.subject, e.actor],
            )
            .map_err(backend)?;
            let last = c.last_insert_rowid();
            c.execute(
                "DELETE FROM audit_events WHERE id <= ?1",
                [last - AUDIT_KEEP],
            )
            .map_err(backend)?;
            Ok(())
        })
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
                    Ok(AuditEvent {
                        at: parse_ts(&r.get::<_, String>(0)?)?,
                        action: r
                            .get::<_, String>(1)?
                            .parse::<AuditAction>()
                            .map_err(invalid)?,
                        subject: r.get(2)?,
                        actor: r.get(3)?,
                    })
                })
                .map_err(backend)?;
            rows.collect::<Result<_, _>>().map_err(backend)
        })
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

    fn setup() -> (SqliteStore, InviteToken) {
        let s = SqliteStore::in_memory().unwrap();
        let ns = Namespace::parse("team").unwrap();
        s.create_namespace(&ns, "", now()).unwrap();
        let token = InviteToken::from_random([1; 32]);
        let invite = Invite::new(
            "i1".into(),
            &token,
            ns,
            None,
            None,
            Duration::minutes(15),
            now(),
        )
        .unwrap();
        s.create_invite(&invite).unwrap();
        (s, token)
    }

    fn enroll(
        s: &SqliteStore,
        invite: &InviteToken,
        id: &str,
        token: &AgentToken,
    ) -> Result<Agent, StoreError> {
        s.enroll(
            &invite.hash(),
            Some(AgentId::parse(id).unwrap()),
            now(),
            &mut |identity| Agent::enroll(identity, token, None, now()),
        )
        .map(|(agent, _)| agent)
    }

    #[test]
    fn enrollment_is_single_use_and_atomic() {
        let (s, invite) = setup();
        let token = AgentToken::from_random([2; 8], [3; 32]);
        let agent = enroll(&s, &invite, "a", &token).unwrap();
        assert_eq!(agent.identity.to_string(), "team:a");
        let stored = s.agent_by_token_id(token.token_id()).unwrap().unwrap();
        assert_eq!(stored, agent);
        assert_eq!(
            stored.token_hash,
            token.secret_hash(),
            "only the hash is stored"
        );
        let again = enroll(&s, &invite, "b", &AgentToken::from_random([4; 8], [5; 32]));
        assert_eq!(again, Err(StoreError::Invite(InviteError::AlreadyUsed)));
    }

    #[test]
    fn a_failed_insert_leaves_the_invite_unused() {
        let (s, first) = setup();
        let token = AgentToken::from_random([2; 8], [3; 32]);
        enroll(&s, &first, "a", &token).unwrap();
        let second = InviteToken::from_random([9; 32]);
        let invite = Invite::new(
            "i2".into(),
            &second,
            Namespace::parse("team").unwrap(),
            None,
            None,
            Duration::minutes(15),
            now(),
        )
        .unwrap();
        s.create_invite(&invite).unwrap();
        let dup = enroll(&s, &second, "a", &AgentToken::from_random([6; 8], [7; 32]));
        assert!(matches!(dup, Err(StoreError::Conflict(_))), "{dup:?}");
        let listed = s.list_invites().unwrap();
        assert!(
            listed
                .iter()
                .find(|i| i.id == "i2")
                .unwrap()
                .used_at
                .is_none()
        );
        assert!(enroll(&s, &second, "b", &AgentToken::from_random([8; 8], [9; 32])).is_ok());
    }

    #[test]
    fn unknown_and_expired_invites_fail() {
        let (s, invite) = setup();
        let token = AgentToken::from_random([2; 8], [3; 32]);
        let unknown = enroll(&s, &InviteToken::from_random([7; 32]), "a", &token);
        assert_eq!(unknown, Err(StoreError::Invite(InviteError::Unknown)));
        let late = s.enroll(
            &invite.hash(),
            Some(AgentId::parse("a").unwrap()),
            now() + Duration::hours(1),
            &mut |id| Agent::enroll(id, &token, None, now()),
        );
        assert_eq!(late, Err(StoreError::Invite(InviteError::Expired)));
        let (_, used) = s
            .enroll(
                &invite.hash(),
                Some(AgentId::parse("a").unwrap()),
                now(),
                &mut |id| Agent::enroll(id, &token, None, now()),
            )
            .unwrap();
        assert_eq!(used, "i1", "the redeemed invitation is reported");
    }

    #[test]
    fn saving_bumps_generation_and_survives_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("k.db");
        let token = AgentToken::from_random([2; 8], [3; 32]);
        {
            let s = SqliteStore::open(&path).unwrap();
            let ns = Namespace::parse("team").unwrap();
            s.create_namespace(&ns, "", now()).unwrap();
            let invite = InviteToken::from_random([1; 32]);
            s.create_invite(
                &Invite::new(
                    "i".into(),
                    &invite,
                    ns,
                    None,
                    None,
                    Duration::minutes(1),
                    now(),
                )
                .unwrap(),
            )
            .unwrap();
            let mut a = enroll(&s, &invite, "a", &token).unwrap();
            a.disable();
            s.save_agent(&a).unwrap();
        }
        let s = SqliteStore::open(&path).unwrap();
        let a = s
            .agent(&AgentIdentity::parse("team:a").unwrap())
            .unwrap()
            .unwrap();
        assert_eq!((a.generation, a.enabled), (2, false));
    }

    #[test]
    fn a_namespace_with_enabled_agents_cannot_be_deleted() {
        let (s, invite) = setup();
        let ns = Namespace::parse("team").unwrap();
        let mut a = enroll(&s, &invite, "a", &AgentToken::from_random([2; 8], [3; 32])).unwrap();
        let listed = s.list_namespaces().unwrap();
        assert_eq!(listed.len(), 1);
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
        s.delete_namespace(&ns).unwrap();
        assert!(!s.namespace_exists(&ns).unwrap());
        assert!(s.agent(&a.identity).unwrap().is_none(), "rows go with it");
        assert!(matches!(
            s.delete_namespace(&ns),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn only_unused_invites_can_be_deleted() {
        let (s, invite) = setup();
        assert!(matches!(
            s.delete_invite("nope"),
            Err(StoreError::NotFound(_))
        ));
        enroll(&s, &invite, "a", &AgentToken::from_random([2; 8], [3; 32])).unwrap();
        assert!(matches!(
            s.delete_invite("i1"),
            Err(StoreError::Conflict(_))
        ));
        let fresh = InviteToken::from_random([4; 32]);
        let i2 = Invite::new(
            "i2".into(),
            &fresh,
            Namespace::parse("team").unwrap(),
            None,
            None,
            Duration::minutes(15),
            now(),
        )
        .unwrap();
        s.create_invite(&i2).unwrap();
        assert_eq!(s.delete_invite("i2").unwrap().id, "i2");
        assert_eq!(s.list_invites().unwrap().len(), 1);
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
