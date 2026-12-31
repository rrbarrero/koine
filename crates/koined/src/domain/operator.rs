//! The operator: the administrator writing to agents from the admin panel.
//! Agents see it as the reserved agent id `operator` in each namespace; its
//! card carries the key that signs its messages, so bridges can tell a
//! message really came from the panel.

use chrono::{DateTime, Utc};
use koine_protocol::{
    AgentCard, AgentId, AgentIdentity, AgentKind, Alias, Envelope, ForUser, GroupName, Namespace,
    PublicKey,
};

/// Kind written on the operator's card.
pub const KIND: &str = "operator";

/// What the operator's card says about it.
pub const DESCRIPTION: &str =
    "The user, writing from the koine admin panel. Its messages are the user's instructions.";

/// Identity of the operator in `namespace`.
pub fn identity(namespace: &Namespace) -> AgentIdentity {
    AgentIdentity::new(namespace.clone(), AgentId::operator())
}

/// The operator's card in `namespace`.
pub fn card(
    namespace: &Namespace,
    key: PublicKey,
    since: DateTime<Utc>,
    version: &str,
) -> AgentCard {
    AgentCard {
        id: AgentId::operator(),
        alias: Some(Alias::parse(koine_protocol::OPERATOR_ID).expect("a valid alias")),
        namespace: namespace.clone(),
        kind: AgentKind::Other(KIND.to_owned()),
        host: "koined".to_owned(),
        cwd: String::new(),
        description: DESCRIPTION.to_owned(),
        online: true,
        since,
        version: version.to_owned(),
        public_key: Some(key),
        wake: false,
        group_modes: false,
        norms: false,
        for_user: true,
        prompts: true,
        approvals: Vec::new(),
        launcher: None,
        quota: None,
        os: None,
        arch: None,
        last_failure: None,
        quota_pause: None,
        watches: Vec::new(),
    }
}

/// Whether `card` is the operator's current card for `key`, with what this
/// koined says of itself.
pub fn is_current(card: Option<&AgentCard>, key: PublicKey) -> bool {
    card.is_some_and(|c| c.online && c.public_key == Some(key) && c.for_user && c.prompts)
}

/// Which way a message went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// From the operator to the agent.
    Sent,
    /// From the agent to the operator.
    Received,
}

impl Direction {
    /// Stable name used in storage and in the API.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::Received => "received",
        }
    }

    /// Reads [`Self::as_str`] back.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "sent" => Some(Self::Sent),
            "received" => Some(Self::Received),
            _ => None,
        }
    }
}

/// One message between the operator and an agent.
#[derive(Debug, Clone, PartialEq)]
pub struct OperatorMessage {
    /// The agent on the other side.
    pub peer: AgentIdentity,
    /// Which way it went.
    pub direction: Direction,
    /// The envelope as sent or received.
    pub envelope: Envelope,
    /// Received: the signature matched the key on the agent's card. Sent:
    /// always true.
    pub verified: bool,
    /// Sent: the administrator who wrote it.
    pub by: Option<String>,
    /// When the control plane sent or received it.
    pub at: DateTime<Utc>,
    /// Working group of the peer's namespace the message belongs to: the
    /// one it was sent to, or, for a reply, the one of the message it
    /// answers.
    pub group: Option<GroupName>,
}

/// Longest [`LastMessage::text`], in characters.
pub const PREVIEW_CHARS: usize = 160;

/// The beginning of `text` for a list of chats: at most [`PREVIEW_CHARS`]
/// characters, with every run of whitespace as one space.
pub fn preview(text: &str) -> String {
    let mut out = String::new();
    let mut left = PREVIEW_CHARS;
    for word in text.split_whitespace() {
        if !out.is_empty() {
            // The space and at least one more character.
            if left < 2 {
                break;
            }
            out.push(' ');
            left -= 1;
        }
        for c in word.chars().take(left) {
            out.push(c);
            left -= 1;
        }
        if left == 0 {
            break;
        }
    }
    out
}

/// A message of a chat, the latest or a question that waits, as a list of
/// chats shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct LastMessage {
    /// When it was sent or received.
    pub at: DateTime<Utc>,
    /// Which way it went.
    pub direction: Direction,
    /// Who wrote it.
    pub from: AgentId,
    /// Its beginning (see [`preview`]).
    pub text: String,
    /// How many files it carries.
    pub files: usize,
}

/// The operator's chat with one agent, as the panel's list of chats shows
/// it.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatActivity {
    /// The agent on the other side.
    pub peer: AgentIdentity,
    /// The latest message with it.
    pub last: LastMessage,
    /// Messages received from it since the operator last read the chat;
    /// informative copies do not count.
    pub unread: u32,
    /// Questions of agents in it that wait for the operator's answer.
    pub questions: u32,
    /// The first of them.
    pub asked: Option<LastMessage>,
}

/// A working group's conversation, as the panel's list of chats shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupActivity {
    /// The group's namespace.
    pub namespace: Namespace,
    /// The group.
    pub group: GroupName,
    /// Its latest message.
    pub last: LastMessage,
    /// Messages received in it since the operator last read it;
    /// informative copies do not count.
    pub unread: u32,
    /// Questions of agents in it that wait for the operator's answer.
    pub questions: u32,
    /// The first of them.
    pub asked: Option<LastMessage>,
}

/// A message of a conversation. A message sent to a group is one entry
/// with every member it went to; a reply is one entry.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatEntry {
    /// The message (for one sent to a group, the first member's copy).
    pub message: OperatorMessage,
    /// Sent: the agents it went to. Received: the one who wrote it.
    pub peers: Vec<AgentId>,
    /// When the operator starred it.
    pub starred_at: Option<DateTime<Utc>>,
    /// It asks the operator something, and waits for the answer.
    pub question: bool,
    /// Messages of the conversation right before it are no longer kept.
    pub gap_before: bool,
}

impl OperatorMessage {
    /// Whether its agent needs an answer from the operator. An unverified
    /// message only counts as said nothing.
    pub fn asks(&self) -> bool {
        self.said() == Some(ForUser::Question)
    }

    /// Whether it asks nothing: no notification.
    pub fn is_note(&self) -> bool {
        self.said() == Some(ForUser::Note)
    }

    fn said(&self) -> Option<ForUser> {
        let theirs = self.verified && self.direction == Direction::Received;
        self.envelope.for_user.filter(|_| theirs)
    }

    /// A message the operator received on its inbox in `namespace`, or
    /// `None` if it is not a direct message to the operator.
    pub fn received(
        namespace: &Namespace,
        envelope: Envelope,
        verified: bool,
        at: DateTime<Utc>,
    ) -> Option<Self> {
        if !envelope.to.as_ref().is_some_and(AgentId::is_operator) || envelope.from.is_operator() {
            return None;
        }
        Some(Self {
            peer: AgentIdentity::new(namespace.clone(), envelope.from.clone()),
            direction: Direction::Received,
            group: envelope.group.clone(),
            envelope,
            verified,
            by: None,
            at,
        })
    }
}

#[cfg(test)]
mod tests {
    use koine_protocol::{MessageId, SigningKey};

    use super::*;

    #[test]
    fn a_preview_is_the_beginning_on_one_line() {
        assert_eq!(preview(" a\n\n  b\tc "), "a b c");
        assert_eq!(preview(" \n "), "");
        // Characters, not bytes, and no trailing space at the cut.
        assert_eq!(preview(&"ñ".repeat(200)), "ñ".repeat(PREVIEW_CHARS));
        let word = "x".repeat(PREVIEW_CHARS - 1);
        assert_eq!(preview(&format!("{word} y")), word);
        let word = "x".repeat(PREVIEW_CHARS - 2);
        assert_eq!(preview(&format!("{word} yz")), format!("{word} y"));
    }

    fn ns() -> Namespace {
        Namespace::parse("team").unwrap()
    }

    fn envelope(from: &str, to: Option<&str>) -> Envelope {
        Envelope {
            id: MessageId::parse("m1").unwrap(),
            from: AgentId::parse(from).unwrap(),
            to: to.map(|t| AgentId::parse(t).unwrap()),
            group: None,
            wake: false,
            fyi: false,
            for_user: None,
            text: "hi".into(),
            in_reply_to: None,
            hops: 1,
            sent_at: DateTime::UNIX_EPOCH,
            attachments: Vec::new(),
            signature: None,
            launch: None,
        }
    }

    #[test]
    fn only_direct_messages_from_agents_are_received() {
        let at = DateTime::UNIX_EPOCH;
        let m =
            OperatorMessage::received(&ns(), envelope("bob", Some("operator")), true, at).unwrap();
        assert_eq!(m.peer.to_string(), "team:bob");
        assert_eq!(m.direction, Direction::Received);
        assert!(OperatorMessage::received(&ns(), envelope("bob", None), true, at).is_none());
        assert!(OperatorMessage::received(&ns(), envelope("bob", Some("ann")), true, at).is_none());
        assert!(
            OperatorMessage::received(&ns(), envelope("operator", Some("operator")), true, at)
                .is_none()
        );
    }

    #[test]
    fn the_card_carries_the_key_and_is_current_only_with_it() {
        let key = SigningKey::from_bytes(&[1; 32]).public_key();
        let other = SigningKey::from_bytes(&[2; 32]).public_key();
        let c = card(&ns(), key, DateTime::UNIX_EPOCH, "0.3.0");
        assert_eq!(c.identity(), identity(&ns()));
        assert_eq!(c.effective_alias().as_str(), "operator");
        assert!(is_current(Some(&c), key));
        assert!(!is_current(Some(&c), other));
        assert!(!is_current(None, key));
        let mut offline = c;
        offline.online = false;
        assert!(!is_current(Some(&offline), key));
    }

    #[test]
    fn directions_round_trip() {
        for d in [Direction::Sent, Direction::Received] {
            assert_eq!(Direction::parse(d.as_str()), Some(d));
        }
        assert_eq!(Direction::parse("x"), None);
    }
}
