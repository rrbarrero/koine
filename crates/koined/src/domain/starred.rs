//! Starred messages of the operator: shared by the panel and the app, like
//! the favorite chats. One is kept until its star is removed.

use chrono::{DateTime, Utc};
use koine_protocol::{AgentIdentity, GroupName, MessageId};

use super::operator::{ChatEntry, Direction};

/// Most stars kept: a starred message is not pruned.
pub const MAX_STARRED: usize = 500;

/// Longest text of a message in the list of starred ones, in characters.
pub const LISTED_CHARS: usize = 500;

/// Which message of the operator's: the agent on the other side, which way
/// it went and its id. It never changes. A message sent to a group has one
/// copy per member; any of them names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageRef {
    /// The agent on the other side.
    pub peer: AgentIdentity,
    /// Which way it went.
    pub direction: Direction,
    /// The envelope's id.
    pub id: MessageId,
}

impl MessageRef {
    /// Reads the three as the API gives them.
    pub fn parse(peer: &str, direction: &str, id: &str) -> Result<Self, String> {
        Ok(Self {
            peer: AgentIdentity::parse(peer).map_err(|e| e.to_string())?,
            direction: Direction::parse(direction)
                .ok_or_else(|| format!("`{direction}` is not `sent` or `received`"))?,
            id: MessageId::parse(id).map_err(|e| e.to_string())?,
        })
    }
}

/// A star put on a message or taken from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StarChange {
    /// The message.
    pub message: MessageRef,
    /// The group whose conversation it belongs to.
    pub group: Option<GroupName>,
    /// When it was starred; `None`: its star was removed.
    pub starred_at: Option<DateTime<Utc>>,
}

/// A message among those around it in its conversation.
#[derive(Debug, Clone, PartialEq)]
pub struct MessageContext {
    /// The messages, oldest first.
    pub entries: Vec<ChatEntry>,
    /// Whether older ones are kept.
    pub more_before: bool,
    /// Whether newer ones are kept.
    pub more_after: bool,
}

/// The beginning of `text`, at most `max` characters, and whether it was
/// cut.
pub fn cut(text: &str, max: usize) -> (&str, bool) {
    match text.char_indices().nth(max) {
        Some((at, _)) => (&text[..at], true),
        None => (text, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_named_by_agent_direction_and_id() {
        let r = MessageRef::parse("team:bob", "received", "m1").unwrap();
        assert_eq!(r.peer.to_string(), "team:bob");
        assert_eq!((r.direction, r.id.as_str()), (Direction::Received, "m1"));
        for (peer, direction, id) in [
            ("bob", "sent", "m1"),
            ("team:bob", "both", "m1"),
            ("team:bob", "sent", ""),
            ("team:bob", "sent", "a/b"),
        ] {
            assert!(
                MessageRef::parse(peer, direction, id).is_err(),
                "{peer} {direction} {id}"
            );
        }
    }

    #[test]
    fn a_long_text_is_cut_at_a_character() {
        assert_eq!(cut("ñandú", 5), ("ñandú", false));
        assert_eq!(cut("ñandú", 4), ("ñand", true));
        assert_eq!(cut("", 4), ("", false));
    }
}
