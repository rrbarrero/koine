//! SQL queries for the operator's conversations: their messages, the
//! starred ones, and which are let go.

use chrono::{DateTime, Utc};
use koine_protocol::AgentIdentity;
use rusqlite::{Connection, OptionalExtension, Params, Row, params};

use super::sqlite::{backend, group_of, invalid, message_row, parse_ts, ts};
use crate::domain::favorite::Favorite;
use crate::domain::operator::{ChatEntry, Direction};
use crate::domain::starred::{MAX_STARRED, MessageContext, MessageRef, StarChange};
use crate::ports::StoreError;

// `gap_before`: messages of the conversation right before this one were
// pruned. Only additions: a koined without them works on the same database.
pub(super) const MIGRATION: &str = "
ALTER TABLE operator_messages ADD COLUMN starred_at TEXT;
ALTER TABLE operator_messages ADD COLUMN gap_before INTEGER NOT NULL DEFAULT 0;
CREATE INDEX operator_messages_starred ON operator_messages(starred_at) WHERE starred_at IS NOT NULL;
CREATE INDEX operator_messages_message ON operator_messages(message_id);
";

// The messages that wait for the operator's answer. They go with their
// message.
pub(super) const QUESTIONS_MIGRATION: &str = "
CREATE TABLE operator_questions (
    message INTEGER PRIMARY KEY REFERENCES operator_messages(id) ON DELETE CASCADE
);
";

/// What [`entry_row`] reads, from the entries of a conversation.
const COLUMNS: &str = "peer, direction, envelope, verified, by_admin, at, group_id, peers, starred_at, gap_before, question";

/// The direct conversation with the agent `?1`.
const DIRECT: &str = "
    SELECT id AS first, peer, direction, envelope, verified, by_admin, at, group_id,
           peer AS peers, starred_at, gap_before,
           EXISTS (SELECT 1 FROM operator_questions WHERE message = operator_messages.id) AS question
    FROM operator_messages WHERE peer = ?1 AND group_id IS NULL";

/// The conversation of the group `?1`. A message sent to it is one row per
/// member: they share the message id and become one entry.
const GROUP: &str = "
    SELECT MIN(id) AS first, peer, direction, envelope, verified, by_admin, at, group_id,
           group_concat(peer, ' ') AS peers, starred_at, gap_before,
           EXISTS (SELECT 1 FROM operator_questions WHERE message = operator_messages.id) AS question
    FROM operator_messages WHERE group_id = ?1
    GROUP BY direction, message_id, CASE direction WHEN 'sent' THEN '' ELSE peer END";

/// The copies of a message are one star.
const STARRED: &str = "
    SELECT MIN(id) AS first, peer, direction, envelope, verified, by_admin, at, group_id,
           group_concat(peer, ' ') AS peers, starred_at, gap_before,
           EXISTS (SELECT 1 FROM operator_questions WHERE message = operator_messages.id) AS question
    FROM operator_messages WHERE starred_at IS NOT NULL
    GROUP BY group_id, direction, message_id,
             CASE WHEN direction = 'sent' AND group_id IS NOT NULL THEN '' ELSE peer END";

/// A conversation: its entries and what `?1` is.
pub(super) enum Chat {
    Direct(String),
    Group(String),
}

impl Chat {
    fn entries(&self) -> (&'static str, &str) {
        match self {
            Self::Direct(peer) => (DIRECT, peer),
            Self::Group(id) => (GROUP, id),
        }
    }
}

fn entry_row(row: &Row<'_>) -> rusqlite::Result<ChatEntry> {
    let peers: String = row.get(7)?;
    let starred_at: Option<String> = row.get(8)?;
    Ok(ChatEntry {
        message: message_row(row)?,
        peers: peers
            .split(' ')
            .map(|p| AgentIdentity::parse(p).map(|p| p.agent_id().clone()))
            .collect::<Result<_, _>>()
            .map_err(invalid)?,
        starred_at: starred_at.as_deref().map(parse_ts).transpose()?,
        gap_before: row.get(9)?,
        question: row.get(10)?,
    })
}

fn entries(c: &Connection, sql: &str, p: impl Params) -> Result<Vec<ChatEntry>, StoreError> {
    let mut stmt = c.prepare(sql).map_err(backend)?;
    let rows = stmt.query_map(p, entry_row).map_err(backend)?;
    rows.collect::<Result<_, _>>().map_err(backend)
}

/// The latest `limit` entries of `chat`, oldest first.
pub(super) fn latest(
    c: &Connection,
    chat: &Chat,
    limit: u32,
) -> Result<Vec<ChatEntry>, StoreError> {
    let (from, id) = chat.entries();
    entries(
        c,
        &format!(
            "SELECT {COLUMNS} FROM (SELECT * FROM ({from}) ORDER BY first DESC LIMIT ?2)
             ORDER BY first"
        ),
        params![id, limit],
    )
}

/// The operator answered `peer`: its questions there wait no more. `false`
/// if there were none.
pub(super) fn answer(
    c: &Connection,
    peer: &AgentIdentity,
    group: Option<&str>,
) -> Result<bool, StoreError> {
    c.execute(
        "DELETE FROM operator_questions WHERE message IN (
             SELECT id FROM operator_messages WHERE peer = ?1 AND group_id IS ?2)",
        params![peer.to_string(), group],
    )
    .map(|n| n > 0)
    .map_err(backend)
}

/// The question `m` needs no answer.
pub(super) fn put_away(c: &Connection, m: &MessageRef) -> Result<bool, StoreError> {
    c.execute(
        "DELETE FROM operator_questions WHERE message IN (
             SELECT id FROM operator_messages
             WHERE peer = ?1 AND direction = ?2 AND message_id = ?3)",
        params![m.peer.to_string(), m.direction.as_str(), m.id.as_str()],
    )
    .map(|n| n > 0)
    .map_err(backend)
}

/// Where a message is: its first row, its group and its star.
struct Place {
    first: i64,
    group_id: Option<String>,
    starred_at: Option<String>,
}

fn place(c: &Connection, m: &MessageRef) -> Result<Place, StoreError> {
    let mut found = c
        .query_row(
            "SELECT id, group_id, starred_at FROM operator_messages
             WHERE peer = ?1 AND direction = ?2 AND message_id = ?3",
            params![m.peer.to_string(), m.direction.as_str(), m.id.as_str()],
            |r| {
                Ok(Place {
                    first: r.get(0)?,
                    group_id: r.get(1)?,
                    starred_at: r.get(2)?,
                })
            },
        )
        .optional()
        .map_err(backend)?
        .ok_or_else(|| StoreError::NotFound(format!("message {}", m.id)))?;
    if m.direction == Direction::Sent
        && let Some(group) = &found.group_id
    {
        found.first = c
            .query_row(
                "SELECT MIN(id) FROM operator_messages
                 WHERE message_id = ?1 AND group_id = ?2 AND direction = 'sent'",
                params![m.id.as_str(), group],
                |r| r.get(0),
            )
            .map_err(backend)?;
    }
    Ok(found)
}

/// `m` with at most `each` entries at either side.
pub(super) fn context(
    c: &Connection,
    m: &MessageRef,
    each: u32,
) -> Result<MessageContext, StoreError> {
    let place = place(c, m)?;
    let chat = match place.group_id {
        Some(group) => Chat::Group(group),
        None => Chat::Direct(m.peer.to_string()),
    };
    let (from, id) = chat.entries();
    // One more than shown, to know whether there are more.
    let mut list = entries(
        c,
        &format!(
            "SELECT {COLUMNS} FROM ({from}) WHERE first <= ?2 ORDER BY first DESC LIMIT ?3 + 2"
        ),
        params![id, place.first, each],
    )?;
    let after = entries(
        c,
        &format!("SELECT {COLUMNS} FROM ({from}) WHERE first > ?2 ORDER BY first LIMIT ?3 + 1"),
        params![id, place.first, each],
    )?;
    let each = each as usize;
    let more_before = list.len() > each + 1;
    let more_after = after.len() > each;
    list.truncate(each + 1);
    list.reverse();
    list.extend(after.into_iter().take(each));
    Ok(MessageContext {
        entries: list,
        more_before,
        more_after,
    })
}

/// Every starred message, or those of `chat`; the latest message first.
pub(super) fn starred(
    c: &Connection,
    chat: Option<&Favorite>,
) -> Result<Vec<ChatEntry>, StoreError> {
    let (only, id) = match chat {
        None => ("?1 IS NULL", None),
        Some(chat @ Favorite::Agent(_)) => {
            ("group_id IS NULL AND peer = ?1", Some(chat.to_string()))
        }
        Some(chat @ Favorite::Group(..)) => ("group_id = ?1", Some(chat.to_string())),
    };
    entries(
        c,
        &format!("SELECT {COLUMNS} FROM ({STARRED}) WHERE {only} ORDER BY first DESC"),
        params![id],
    )
}

fn set_star(
    c: &Connection,
    m: &MessageRef,
    place: &Place,
    at: Option<&str>,
) -> Result<(), StoreError> {
    c.execute(
        "UPDATE operator_messages SET starred_at = ?1
         WHERE message_id = ?2 AND direction = ?3
           AND (peer = ?4 OR (direction = 'sent' AND group_id = ?5))",
        params![
            at,
            m.id.as_str(),
            m.direction.as_str(),
            m.peer.to_string(),
            place.group_id
        ],
    )
    .map_err(backend)?;
    Ok(())
}

fn change(
    m: &MessageRef,
    place: &Place,
    starred_at: Option<DateTime<Utc>>,
) -> Result<StarChange, StoreError> {
    Ok(StarChange {
        message: m.clone(),
        group: place
            .group_id
            .as_deref()
            .map(group_of)
            .transpose()
            .map_err(backend)?,
        starred_at,
    })
}

/// Stars `m`. `None`: it was already.
pub(super) fn star(
    c: &mut Connection,
    m: &MessageRef,
    now: DateTime<Utc>,
) -> Result<Option<StarChange>, StoreError> {
    let tx = c.transaction().map_err(backend)?;
    let place = place(&tx, m)?;
    if place.starred_at.is_some() {
        return Ok(None);
    }
    let count: i64 = tx
        .query_row(&format!("SELECT COUNT(*) FROM ({STARRED})"), [], |r| {
            r.get(0)
        })
        .map_err(backend)?;
    if usize::try_from(count).map_err(backend)? >= MAX_STARRED {
        return Err(StoreError::Conflict(format!(
            "{MAX_STARRED} starred messages"
        )));
    }
    set_star(&tx, m, &place, Some(&ts(now)))?;
    tx.commit().map_err(backend)?;
    change(m, &place, Some(now)).map(Some)
}

/// Removes the star of `m`. `None`: it had none, or is not kept.
pub(super) fn unstar(c: &mut Connection, m: &MessageRef) -> Result<Option<StarChange>, StoreError> {
    let tx = c.transaction().map_err(backend)?;
    let place = match place(&tx, m) {
        Ok(place) if place.starred_at.is_some() => place,
        Ok(_) | Err(StoreError::NotFound(_)) => return Ok(None),
        Err(e) => return Err(e),
    };
    set_star(&tx, m, &place, None)?;
    tx.commit().map_err(backend)?;
    change(m, &place, None).map(Some)
}

/// Another member's copy of a message starred while it was still going out
/// (the row `id`, just added) shares its star.
pub(super) fn share_star(c: &Connection, id: i64) -> Result<(), StoreError> {
    c.execute(
        "UPDATE operator_messages AS new SET starred_at = (
             SELECT o.starred_at FROM operator_messages o
             WHERE o.message_id = new.message_id AND o.group_id = new.group_id
               AND o.direction = 'sent' AND o.starred_at IS NOT NULL LIMIT 1)
         WHERE id = ?1 AND direction = 'sent' AND group_id IS NOT NULL",
        [id],
    )
    .map_err(backend)?;
    Ok(())
}

/// Lets go of the messages up to the row `up_to` and of the informative
/// copies from before `fyi_before`, but not of the starred ones. What
/// follows them in their conversation remembers that they are missing.
pub(super) fn prune(
    c: &Connection,
    up_to: i64,
    fyi_before: DateTime<Utc>,
) -> Result<(), StoreError> {
    let gone: Vec<(i64, String, Option<String>)> = c
        .prepare(
            "SELECT id, peer, group_id FROM operator_messages
             WHERE starred_at IS NULL AND (id <= ?1 OR (fyi = 1 AND at < ?2)) ORDER BY id",
        )
        .and_then(|mut stmt| {
            stmt.query_map(params![up_to, ts(fyi_before)], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect()
        })
        .map_err(backend)?;
    for (id, ..) in &gone {
        c.execute("DELETE FROM operator_messages WHERE id = ?1", [id])
            .map_err(backend)?;
    }
    for (id, peer, group) in &gone {
        let (chat, key) = match group {
            Some(group) => ("group_id = ?2", group),
            None => ("peer = ?2 AND group_id IS NULL", peer),
        };
        c.execute(
            &format!(
                "UPDATE operator_messages SET gap_before = 1 WHERE id = (
                     SELECT id FROM operator_messages WHERE id > ?1 AND {chat}
                     ORDER BY id LIMIT 1)"
            ),
            params![id, key],
        )
        .map_err(backend)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use chrono::Duration;
    use koine_protocol::{AgentId, Envelope, GroupName, MessageId, Namespace};

    use super::*;
    use crate::adapters::outbound::sqlite::{MIGRATIONS, SqliteStore};
    use crate::domain::operator::OperatorMessage;
    use crate::ports::Store as _;
    use Direction::{Received, Sent};

    fn now() -> DateTime<Utc> {
        DateTime::UNIX_EPOCH + Duration::days(20_000)
    }

    fn at_minute(
        peer: &str,
        direction: Direction,
        id: &str,
        group: Option<&str>,
        fyi: bool,
        minute: i64,
    ) -> OperatorMessage {
        let at = now() + Duration::minutes(minute);
        let group = group.map(|g| GroupName::parse(g).unwrap());
        OperatorMessage {
            peer: AgentIdentity::parse(&format!("team:{peer}")).unwrap(),
            direction,
            envelope: Envelope {
                id: MessageId::parse(id).unwrap(),
                from: AgentId::parse(peer).unwrap(),
                to: Some(AgentId::operator()),
                group: group.clone(),
                wake: false,
                fyi,
                for_user: None,
                text: format!("text {id}"),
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

    fn store(messages: &[OperatorMessage]) -> SqliteStore {
        let s = SqliteStore::in_memory().unwrap();
        for m in messages {
            assert!(s.record_message(m).unwrap());
        }
        s
    }

    fn of(m: &OperatorMessage) -> MessageRef {
        MessageRef {
            peer: m.peer.clone(),
            direction: m.direction,
            id: m.envelope.id.clone(),
        }
    }

    fn ids(entries: &[ChatEntry]) -> Vec<&str> {
        entries
            .iter()
            .map(|e| e.message.envelope.id.as_str())
            .collect()
    }

    fn gaps(entries: &[ChatEntry]) -> Vec<bool> {
        entries.iter().map(|e| e.gap_before).collect()
    }

    fn payments() -> (Namespace, GroupName) {
        (
            Namespace::parse("team").unwrap(),
            GroupName::parse("payments").unwrap(),
        )
    }

    /// Makes the messages kept so far as old as if [`MESSAGES_KEEP`] had
    /// come after them.
    fn age(s: &SqliteStore) {
        s.with(|c| {
            c.execute(
                "INSERT INTO operator_messages (id, peer, direction, message_id, envelope, verified, at)
                 SELECT MAX(id) + 10000, 'team:filler', 'sent', 'filler', '{}', 1, '2026-01-01T00:00:00+00:00'
                 FROM operator_messages",
                [],
            )
            .map_err(backend)
        })
        .unwrap();
    }

    #[test]
    fn a_star_goes_on_and_off_once() {
        let m = at_minute("ann", Received, "m1", None, false, 0);
        let s = store(std::slice::from_ref(&m));
        let change = s.star_message(&of(&m), now()).unwrap().unwrap();
        assert_eq!((change.starred_at, change.group), (Some(now()), None));
        let later = now() + Duration::hours(1);
        assert_eq!(s.star_message(&of(&m), later).unwrap(), None, "again");
        assert_eq!(s.starred_messages(None).unwrap()[0].starred_at, Some(now()));
        let change = s.unstar_message(&of(&m)).unwrap().unwrap();
        assert_eq!(change.starred_at, None);
        assert_eq!(s.unstar_message(&of(&m)).unwrap(), None);
        assert!(s.starred_messages(None).unwrap().is_empty());

        // The same id the other way is another message.
        let other = MessageRef {
            direction: Sent,
            ..of(&m)
        };
        assert!(matches!(
            s.star_message(&other, now()),
            Err(StoreError::NotFound(_))
        ));
        assert_eq!(s.unstar_message(&other).unwrap(), None);
    }

    #[test]
    fn a_message_to_a_group_is_one_star_whoever_names_it() {
        let copy = |peer| at_minute(peer, Sent, "g1", Some("payments"), false, 0);
        // Every member answered with the same id: each is its own message.
        let reply = |peer| at_minute(peer, Received, "r1", Some("payments"), false, 1);
        let s = store(&[copy("ann"), copy("bob"), reply("ann"), reply("bob")]);
        let change = s.star_message(&of(&copy("bob")), now()).unwrap().unwrap();
        assert_eq!(change.group, Some(payments().1));
        assert_eq!(s.star_message(&of(&copy("ann")), now()).unwrap(), None);
        // The copy of a member it had not reached yet.
        s.record_message(&copy("cid")).unwrap();
        s.star_message(&of(&reply("bob")), now()).unwrap();
        let list = s.starred_messages(None).unwrap();
        assert_eq!(ids(&list), ["r1", "g1"], "the latest message first");
        assert_eq!(list[0].message.peer.to_string(), "team:bob");
        let peers: Vec<_> = list[1].peers.iter().map(AgentId::as_str).collect();
        assert_eq!(peers, ["ann", "bob", "cid"]);
        s.unstar_message(&of(&copy("cid"))).unwrap();
        let (ns, name) = payments();
        let chat = s.group_conversation(&ns, &name, 10).unwrap();
        let starred: Vec<_> = chat.iter().map(|e| e.starred_at.is_some()).collect();
        assert_eq!(starred, [false, false, true]);
    }

    #[test]
    fn the_list_can_be_of_one_chat() {
        let direct = at_minute("ann", Received, "d1", None, false, 0);
        let grouped = at_minute("ann", Received, "g1", Some("payments"), false, 1);
        let s = store(&[direct.clone(), grouped.clone()]);
        for m in [&direct, &grouped] {
            s.star_message(&of(m), now()).unwrap();
        }
        let of_chat = |kind, id| {
            let chat = Favorite::parse(kind, id).unwrap();
            ids(&s.starred_messages(Some(&chat)).unwrap()).join(" ")
        };
        assert_eq!(of_chat("agent", "team:ann"), "d1");
        assert_eq!(of_chat("group", "team:payments"), "g1");
        assert_eq!(of_chat("agent", "team:bob"), "");
    }

    #[test]
    fn there_are_so_many_stars_at_most() {
        let messages: Vec<_> = (0..=MAX_STARRED)
            .map(|n| at_minute("ann", Received, &format!("m{n}"), None, false, 0))
            .collect();
        let s = store(&messages);
        for m in &messages[1..] {
            assert!(s.star_message(&of(m), now()).unwrap().is_some());
        }
        let first = of(&messages[0]);
        assert!(matches!(
            s.star_message(&first, now()),
            Err(StoreError::Conflict(_))
        ));
        assert_eq!(
            s.star_message(&of(&messages[1]), now()).unwrap(),
            None,
            "not a new one"
        );
        s.unstar_message(&of(&messages[1])).unwrap();
        assert!(s.star_message(&first, now()).unwrap().is_some());
    }

    #[test]
    fn a_starred_message_outlives_the_others_and_says_what_is_missing() {
        let m = |id, minute| at_minute("ann", Received, id, None, false, minute);
        let s = store(&[m("m1", 0), m("m2", 1), m("star", 2), m("m4", 3)]);
        s.star_message(&of(&m("star", 2)), now()).unwrap();
        // Another conversation, with nothing missing.
        s.record_message(&at_minute("bob", Received, "b1", None, false, 4))
            .unwrap();
        s.star_message(
            &of(&at_minute("bob", Received, "b1", None, false, 4)),
            now(),
        )
        .unwrap();
        age(&s);
        s.record_message(&m("m5", 5)).unwrap();
        let ann = AgentIdentity::parse("team:ann").unwrap();
        let chat = s.conversation(&ann, 10).unwrap();
        assert_eq!(ids(&chat), ["star", "m5"]);
        assert_eq!(gaps(&chat), [true, true]);
        let bob = AgentIdentity::parse("team:bob").unwrap();
        assert_eq!(gaps(&s.conversation(&bob, 10).unwrap()), [false]);

        // Without its star it stays until the next message, and its place
        // is still told.
        s.unstar_message(&of(&m("star", 2))).unwrap();
        assert_eq!(ids(&s.conversation(&ann, 10).unwrap()), ["star", "m5"]);
        s.record_message(&m("m6", 6)).unwrap();
        let chat = s.conversation(&ann, 10).unwrap();
        assert_eq!(
            (ids(&chat), gaps(&chat)),
            (vec!["m5", "m6"], vec![true, false])
        );
    }

    #[test]
    fn a_starred_informative_copy_outlives_its_week() {
        let copy = |id, minute| at_minute("ann", Received, id, Some("payments"), true, minute);
        let s = store(&[copy("c1", 0), copy("c2", 1), copy("c3", 2)]);
        s.star_message(&of(&copy("c2", 1)), now()).unwrap();
        let week = Duration::days(8).num_minutes();
        s.record_message(&at_minute(
            "ann",
            Received,
            "r1",
            Some("payments"),
            false,
            week,
        ))
        .unwrap();
        let (ns, name) = payments();
        let chat = s.group_conversation(&ns, &name, 10).unwrap();
        assert_eq!(
            (ids(&chat), gaps(&chat)),
            (vec!["c2", "r1"], vec![true, true])
        );
    }

    #[test]
    fn a_message_comes_with_those_around_it() {
        let m = |n: i64| at_minute("ann", Received, &format!("m{n}"), None, false, n);
        let s = store(&(0..10).map(m).collect::<Vec<_>>());
        s.record_message(&at_minute(
            "ann",
            Received,
            "other",
            Some("payments"),
            false,
            11,
        ))
        .unwrap();
        let around = |n, each| {
            let c = s.message_context(&of(&m(n)), each).unwrap();
            (ids(&c.entries).join(" "), c.more_before, c.more_after)
        };
        assert_eq!(around(5, 2), ("m3 m4 m5 m6 m7".into(), true, true));
        assert_eq!(around(0, 2), ("m0 m1 m2".into(), false, true));
        assert_eq!(around(9, 2), ("m7 m8 m9".into(), true, false));
        assert_eq!(around(2, 2), ("m0 m1 m2 m3 m4".into(), false, true));
        let missing = MessageRef::parse("team:ann", "received", "nope").unwrap();
        assert!(matches!(
            s.message_context(&missing, 2),
            Err(StoreError::NotFound(_))
        ));

        // In a group, by any copy, with whole entries.
        let copy = |peer| at_minute(peer, Sent, "g2", Some("payments"), false, 12);
        for peer in ["ann", "bob"] {
            s.record_message(&copy(peer)).unwrap();
        }
        let c = s.message_context(&of(&copy("bob")), 5).unwrap();
        assert_eq!(ids(&c.entries), ["other", "g2"]);
        assert_eq!(c.entries[1].peers.len(), 2);
        assert!(!c.more_before && !c.more_after);
    }

    #[test]
    fn stars_change_no_count_and_no_order() {
        let m = |id, minute| at_minute("ann", Received, id, None, false, minute);
        let s = store(&[m("m1", 0), at_minute("bob", Received, "b1", None, false, 1)]);
        let before = s.activity().unwrap();
        s.star_message(&of(&m("m1", 0)), now()).unwrap();
        s.message_context(&of(&m("m1", 0)), 5).unwrap();
        assert_eq!(s.activity().unwrap(), before);
        s.unstar_message(&of(&m("m1", 0))).unwrap();
        assert_eq!(s.activity().unwrap(), before);
    }

    #[test]
    fn stars_outlive_their_agent_and_group() {
        let s = SqliteStore::in_memory().unwrap();
        let (ns, name) = payments();
        s.create_namespace(&ns, "", now()).unwrap();
        s.create_group(&ns, &name, "", now()).unwrap();
        let m = at_minute("ann", Received, "g1", Some("payments"), false, 0);
        s.record_message(&m).unwrap();
        s.star_message(&of(&m), now()).unwrap();
        s.delete_group(&ns, &name).unwrap();
        s.delete_namespace(&ns).unwrap();
        assert_eq!(ids(&s.starred_messages(None).unwrap()), ["g1"]);
        assert_eq!(s.message_context(&of(&m), 5).unwrap().entries.len(), 1);
    }

    /// The database of the version before stars, with messages in it.
    fn previous(path: &std::path::Path) -> usize {
        let before = MIGRATIONS.iter().position(|m| *m == MIGRATION).unwrap();
        let c = Connection::open(path).unwrap();
        for sql in &MIGRATIONS[..before] {
            c.execute_batch(sql).unwrap();
        }
        c.pragma_update(None, "user_version", before as i64)
            .unwrap();
        let old = at_minute("ann", Received, "m1", None, false, 0);
        c.execute(
            PREVIOUS_INSERT,
            params![
                "team:ann",
                "received",
                "m1",
                serde_json::to_string(&old.envelope).unwrap(),
                true,
                None::<String>,
                ts(old.at),
                None::<String>,
                false
            ],
        )
        .unwrap();
        before
    }

    /// As koined 0.29.0 writes and reads them.
    const PREVIOUS_INSERT: &str = "INSERT OR IGNORE INTO operator_messages (peer, direction, message_id, envelope, verified, by_admin, at, group_id, fyi)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)";

    #[test]
    fn an_upgrade_keeps_the_messages_and_the_older_version_still_works() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("k.db");
        previous(&path);
        let ann = AgentIdentity::parse("team:ann").unwrap();
        let m1 = MessageRef::parse("team:ann", "received", "m1").unwrap();
        {
            let s = SqliteStore::open(&path).unwrap();
            let chat = s.conversation(&ann, 10).unwrap();
            assert_eq!((ids(&chat), chat[0].starred_at), (vec!["m1"], None));
            assert!(!chat[0].gap_before);
            s.star_message(&m1, now()).unwrap();
        }
        // Rolled back: the statements of the version before.
        {
            let c = Connection::open(&path).unwrap();
            let envelope: String = c
                .query_row("SELECT envelope FROM operator_messages", [], |r| r.get(0))
                .unwrap();
            let n = c
                .execute(
                    PREVIOUS_INSERT,
                    params![
                        "team:ann",
                        "sent",
                        "m2",
                        envelope,
                        true,
                        "admin",
                        ts(now()),
                        None::<String>,
                        false
                    ],
                )
                .unwrap();
            assert_eq!(n, 1);
            let read: i64 = c
                .query_row(
                    "SELECT COUNT(*) FROM (SELECT peer, direction, envelope, verified, by_admin, at, group_id FROM (
                         SELECT * FROM operator_messages
                         WHERE peer = 'team:ann' AND group_id IS NULL ORDER BY id DESC LIMIT 200
                     ) ORDER BY id)",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(read, 2);
        }
        // And forward again: the star is still there.
        let s = SqliteStore::open(&path).unwrap();
        assert_eq!(ids(&s.starred_messages(None).unwrap()), ["m1"]);
        assert_eq!(s.conversation(&ann, 10).unwrap().len(), 2);
    }
}
