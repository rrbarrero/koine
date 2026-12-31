//! Messages on the bus and their attachments.

use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::{AgentId, GroupName, InvalidId, MessageId, Namespace, Sha256};

/// Longest reply chain a message may belong to.
pub const MAX_HOPS: u32 = 6;

/// Largest MQTT packet the bus accepts.
pub const MAX_PACKET_BYTES: usize = 1024 * 1024;

/// Room left in a packet for the MQTT header and topic.
pub const PACKET_OVERHEAD_BYTES: usize = 1024;

/// Largest serialized envelope that fits in a packet.
pub const MAX_ENVELOPE_BYTES: usize = MAX_PACKET_BYTES - PACKET_OVERHEAD_BYTES;

/// What the user has to do with a message an agent writes to them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForUser {
    /// The agent needs their answer or decision to go on.
    Question,
    /// It answers something they asked.
    Answer,
    /// Nothing.
    Note,
}

/// A message on the bus, serialized as JSON on an inbox or broadcast topic.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    /// Unique id of the message.
    pub id: MessageId,
    /// Sender's agent id (same namespace as the topic).
    pub from: AgentId,
    /// Recipient, or `None` for a broadcast.
    pub to: Option<AgentId>,
    /// Working group the message was sent to: each member gets its own
    /// copy, with `to` set to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<GroupName>,
    /// Requests a new turn at the direct recipient.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wake: bool,
    /// An informative copy: another member's reply to a group message, a
    /// question meant for other members, or a member's message to the
    /// group copied to the panel. Read it; never answer it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fyi: bool,
    /// To the operator only: what the user has to do with it, as the agent
    /// says. Sent only to a koined whose card says it knows it, because the
    /// signature covers it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub for_user: Option<ForUser>,
    /// A command for a host's launcher, from the operator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<crate::launch::LaunchCommand>,
    /// Message body.
    pub text: String,
    /// Message this one answers.
    pub in_reply_to: Option<MessageId>,
    /// Length of the reply chain (0 = new conversation).
    pub hops: u32,
    /// When the sender created the message.
    pub sent_at: DateTime<Utc>,
    /// Files stored next to the message.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    /// Hex Ed25519 signature over [`crate::signing::canonical_payload`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

/// Why an envelope cannot be sent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EnvelopeError {
    /// The reply chain is longer than [`MAX_HOPS`].
    #[error("reply chain too long: {hops} hops, at most {MAX_HOPS}")]
    TooManyHops {
        /// Hops of the rejected envelope.
        hops: u32,
    },
    /// The serialized envelope does not fit in an MQTT packet.
    #[error("message too large: {bytes} bytes, at most {MAX_ENVELOPE_BYTES}")]
    TooLarge {
        /// Serialized size of the rejected envelope.
        bytes: usize,
    },
}

impl Envelope {
    /// Checks the limits the bus enforces before the envelope is published.
    pub fn check_limits(&self) -> Result<(), EnvelopeError> {
        if self.hops > MAX_HOPS {
            return Err(EnvelopeError::TooManyHops { hops: self.hops });
        }
        let bytes = serde_json::to_vec(self)
            .expect("an envelope always serializes")
            .len();
        if bytes > MAX_ENVELOPE_BYTES {
            return Err(EnvelopeError::TooLarge { bytes });
        }
        Ok(())
    }
}

/// A file attached to a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    /// Where the file is stored.
    pub key: AttachmentKey,
    /// Original file name.
    pub name: FileName,
    /// Size in bytes.
    pub size: u64,
    /// Digest of the contents.
    pub sha256: Sha256,
}

/// A bare file name, safe to join to a directory: 1 to 255 bytes, not `.` or
/// `..`, without `/`, `\`, `:` or control characters.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct FileName(String);

impl FileName {
    /// Validates `value` as a bare file name.
    pub fn parse(value: impl Into<String>) -> Result<Self, InvalidId> {
        let value = value.into();
        let reason = if value.is_empty() || value.len() > 255 {
            Some("must be 1 to 255 bytes")
        } else if value == "." || value == ".." {
            Some("must not be `.` or `..`")
        } else if value
            .chars()
            .any(|c| c == '/' || c == '\\' || c == ':' || c.is_control())
        {
            Some("must not contain `/`, `\\`, `:` or control characters")
        } else {
            None
        };
        match reason {
            Some(reason) => Err(InvalidId {
                kind: "file name",
                value,
                reason,
            }),
            None => Ok(Self(value)),
        }
    }

    /// The validated name.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The name as an HTTP header value: UTF-8 percent-encoded, keeping
    /// only `A-Z a-z 0-9 - . _ ~` as is (headers only carry ASCII).
    pub fn to_header_value(&self) -> String {
        let mut out = String::with_capacity(self.0.len());
        for b in self.0.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
                out.push(char::from(b));
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        out
    }

    /// Reads a name written by [`Self::to_header_value`]. Every `%` must
    /// start a valid escape and the result must be UTF-8 and a valid name.
    pub fn from_header_value(value: &str) -> Result<Self, InvalidId> {
        let bad = |reason| InvalidId {
            kind: "file name",
            value: value.to_owned(),
            reason,
        };
        let raw = value.as_bytes();
        let mut bytes = Vec::with_capacity(raw.len());
        let mut i = 0;
        while i < raw.len() {
            if raw[i] == b'%' {
                let hex = raw
                    .get(i + 1..i + 3)
                    .and_then(|h| std::str::from_utf8(h).ok())
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
                    .ok_or_else(|| bad("has a malformed percent escape"))?;
                bytes.push(hex);
                i += 3;
            } else {
                bytes.push(raw[i]);
                i += 1;
            }
        }
        let text = String::from_utf8(bytes).map_err(|_| bad("is not UTF-8 once decoded"))?;
        Self::parse(text)
    }
}

impl TryFrom<String> for FileName {
    type Error = InvalidId;
    fn try_from(value: String) -> Result<Self, InvalidId> {
        Self::parse(value)
    }
}

impl From<FileName> for String {
    fn from(value: FileName) -> String {
        value.0
    }
}

impl fmt::Display for FileName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Storage key of an attachment:
/// `koine/<namespace>/<owner_id>/<message_id>/<file_name>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AttachmentKey {
    namespace: Namespace,
    owner: AgentId,
    message_id: MessageId,
    name: FileName,
}

impl AttachmentKey {
    /// Key for `name`, uploaded by `owner` with message `message_id`.
    pub fn new(
        namespace: Namespace,
        owner: AgentId,
        message_id: MessageId,
        name: FileName,
    ) -> Self {
        Self {
            namespace,
            owner,
            message_id,
            name,
        }
    }

    /// Parses `koine/<namespace>/<owner_id>/<message_id>/<file_name>`.
    pub fn parse(value: &str) -> Result<Self, InvalidId> {
        let mut parts = value.split('/');
        match (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) {
            (Some("koine"), Some(ns), Some(owner), Some(msg), Some(name), None) => Ok(Self::new(
                Namespace::parse(ns)?,
                AgentId::parse(owner)?,
                MessageId::parse(msg)?,
                FileName::parse(name)?,
            )),
            _ => Err(InvalidId {
                kind: "attachment key",
                value: value.to_owned(),
                reason: "must be `koine/<namespace>/<owner_id>/<message_id>/<file_name>`",
            }),
        }
    }

    /// Namespace the attachment belongs to.
    pub fn namespace(&self) -> &Namespace {
        &self.namespace
    }

    /// Agent that uploaded the attachment.
    pub fn owner(&self) -> &AgentId {
        &self.owner
    }

    /// Message the attachment was sent with.
    pub fn message_id(&self) -> &MessageId {
        &self.message_id
    }

    /// File name part of the key.
    pub fn name(&self) -> &FileName {
        &self.name
    }
}

impl fmt::Display for AttachmentKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "koine/{}/{}/{}/{}",
            self.namespace, self.owner, self.message_id, self.name
        )
    }
}

impl TryFrom<String> for AttachmentKey {
    type Error = InvalidId;
    fn try_from(value: String) -> Result<Self, InvalidId> {
        Self::parse(&value)
    }
}

impl From<AttachmentKey> for String {
    fn from(value: AttachmentKey) -> String {
        value.to_string()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn envelope() -> Envelope {
        Envelope {
            id: MessageId::parse("m1").unwrap(),
            from: AgentId::parse("alice").unwrap(),
            to: Some(AgentId::parse("bob").unwrap()),
            group: None,
            wake: false,
            fyi: false,
            for_user: None,
            text: "hi".into(),
            in_reply_to: None,
            hops: 0,
            sent_at: "2026-01-01T00:00:00.123456789Z".parse().unwrap(),
            attachments: vec![attachment("notes.txt")],
            signature: None,
            launch: None,
        }
    }

    pub(crate) fn attachment(name: &str) -> Attachment {
        let name = FileName::parse(name).unwrap();
        Attachment {
            key: AttachmentKey::new(
                Namespace::default(),
                AgentId::parse("alice").unwrap(),
                MessageId::parse("m1").unwrap(),
                name.clone(),
            ),
            name,
            size: 3,
            sha256: Sha256::parse("a".repeat(64)).unwrap(),
        }
    }

    #[test]
    fn envelope_round_trips_and_omits_empty_fields() {
        let mut env = envelope();
        env.attachments.clear();
        let json = serde_json::to_string(&env).unwrap();
        assert!(
            !json.contains("attachments") && !json.contains("signature"),
            "{json}"
        );
        assert_eq!(serde_json::from_str::<Envelope>(&json).unwrap(), env);
    }

    #[test]
    fn limits_reject_long_chains_and_large_bodies() {
        let mut env = envelope();
        env.hops = MAX_HOPS;
        assert_eq!(env.check_limits(), Ok(()));
        env.hops = MAX_HOPS + 1;
        assert_eq!(
            env.check_limits(),
            Err(EnvelopeError::TooManyHops { hops: MAX_HOPS + 1 })
        );
        env.hops = 0;
        env.text = "x".repeat(MAX_ENVELOPE_BYTES);
        assert!(matches!(
            env.check_limits(),
            Err(EnvelopeError::TooLarge { .. })
        ));
    }

    #[test]
    fn file_name_rejects_path_traversal() {
        for bad in ["", ".", "..", "a/b", "../x", "a\\b", "c:x", "a\nb", "a\0b"] {
            assert!(FileName::parse(bad).is_err(), "{bad:?}");
        }
        assert!(FileName::parse("x".repeat(256)).is_err());
        for ok in ["report.pdf", "..hidden", "a b.txt", "ñandú.md"] {
            assert!(FileName::parse(ok).is_ok(), "{ok:?}");
        }
    }

    #[test]
    fn attachment_key_round_trips() {
        let key = attachment("notes.txt").key;
        let text = key.to_string();
        assert_eq!(text, "koine/default/alice/m1/notes.txt");
        assert_eq!(AttachmentKey::parse(&text).unwrap(), key);
        assert_eq!(key.owner().as_str(), "alice");
    }

    #[test]
    fn attachment_key_rejects_malformed_values() {
        for bad in [
            "koine/default/alice/m1",
            "koine/default/alice/m1/notes.txt/extra",
            "other/default/alice/m1/notes.txt",
            "koine/default/../m1/notes.txt",
            "koine/default/alice/m1/..",
        ] {
            assert!(AttachmentKey::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn file_names_travel_in_headers_as_ascii_and_come_back_intact() {
        for name in [
            "report.pdf",
            "informe-año.pdf",
            "設計 v2.md",
            "100% done.txt",
            "a~b_c-d.e",
        ] {
            let n = FileName::parse(name).unwrap();
            let header = n.to_header_value();
            assert!(header.bytes().all(|b| b.is_ascii_graphic()), "{header}");
            assert_eq!(FileName::from_header_value(&header).unwrap(), n);
        }
        assert_eq!(
            FileName::parse("año.txt").unwrap().to_header_value(),
            "a%C3%B1o.txt"
        );
        assert_eq!(
            FileName::parse("plain.txt").unwrap().to_header_value(),
            "plain.txt"
        );
        for bad in ["%", "a%2", "a%zz", "%FF", "a%2Fb", "%2E%2E", ""] {
            assert!(FileName::from_header_value(bad).is_err(), "{bad}");
        }
    }
}
