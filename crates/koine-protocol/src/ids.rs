//! Validated identifiers. Every constructor checks the format, so a value of
//! these types is always safe to put in an MQTT topic, a client id or a
//! storage key: none of them can carry `/`, `:`, `+`, `#`, spaces or `..`.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// A string that does not have the format its identifier type requires.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid {kind} `{value}`: {reason}")]
pub struct InvalidId {
    /// Name of the identifier type, e.g. `namespace`.
    pub kind: &'static str,
    /// The rejected input.
    pub value: String,
    /// Why it was rejected.
    pub reason: &'static str,
}

impl InvalidId {
    fn new(kind: &'static str, value: &str, reason: &'static str) -> Self {
        Self {
            kind,
            value: value.to_owned(),
            reason,
        }
    }
}

/// `^[a-z0-9][a-z0-9_-]{0,max-1}$`
fn check_slug(kind: &'static str, value: &str, max: usize) -> Result<(), InvalidId> {
    if value.is_empty() {
        return Err(InvalidId::new(kind, value, "must not be empty"));
    }
    if value.len() > max {
        return Err(InvalidId::new(kind, value, "too long"));
    }
    let mut bytes = value.bytes();
    let first = bytes.next().unwrap_or_default();
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return Err(InvalidId::new(
            kind,
            value,
            "must start with a lowercase letter or digit",
        ));
    }
    if !bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-') {
        return Err(InvalidId::new(
            kind,
            value,
            "only lowercase letters, digits, `_` and `-` are allowed",
        ));
    }
    Ok(())
}

fn check_namespace(value: &str) -> Result<(), InvalidId> {
    check_slug("namespace", value, 32)
}

fn check_agent_id(value: &str) -> Result<(), InvalidId> {
    check_slug("agent id", value, 64)
}

fn check_alias(value: &str) -> Result<(), InvalidId> {
    check_slug("alias", value, 32)
}

fn check_group(value: &str) -> Result<(), InvalidId> {
    check_slug("group", value, 32)
}

/// `^[A-Za-z0-9_-]{1,64}$` (UUIDs fit).
fn check_message_id(value: &str) -> Result<(), InvalidId> {
    const KIND: &str = "message id";
    if value.is_empty() || value.len() > 64 {
        return Err(InvalidId::new(KIND, value, "must be 1 to 64 characters"));
    }
    if !value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(InvalidId::new(
            KIND,
            value,
            "only ASCII letters, digits, `_` and `-` are allowed",
        ));
    }
    Ok(())
}

/// 64 lowercase hex characters.
fn check_sha256(value: &str) -> Result<(), InvalidId> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(InvalidId::new(
            "sha256",
            value,
            "must be 64 lowercase hex characters",
        ));
    }
    Ok(())
}

/// Declares a string newtype that is validated on construction and on
/// deserialization.
macro_rules! string_id {
    ($(#[$meta:meta])* $name:ident, $check:path) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            /// Validates `value` and wraps it.
            pub fn parse(value: impl Into<String>) -> Result<Self, InvalidId> {
                let value = value.into();
                $check(&value)?;
                Ok(Self(value))
            }

            /// The validated string.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = InvalidId;
            fn try_from(value: String) -> Result<Self, InvalidId> {
                Self::parse(value)
            }
        }

        impl FromStr for $name {
            type Err = InvalidId;
            fn from_str(value: &str) -> Result<Self, InvalidId> {
                Self::parse(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> String {
                value.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

string_id!(
    /// Isolation domain for agents: `^[a-z0-9][a-z0-9_-]{0,31}$`.
    Namespace,
    check_namespace
);

string_id!(
    /// Agent id inside a namespace: `^[a-z0-9][a-z0-9_-]{0,63}$`.
    AgentId,
    check_agent_id
);

string_id!(
    /// Short name to address an agent by: `^[a-z0-9][a-z0-9_-]{0,31}$`.
    Alias,
    check_alias
);

string_id!(
    /// Name of a working group inside a namespace:
    /// `^[a-z0-9][a-z0-9_-]{0,31}$`.
    GroupName,
    check_group
);

string_id!(
    /// Id of a message: `^[A-Za-z0-9_-]{1,64}$`.
    MessageId,
    check_message_id
);

string_id!(
    /// Hex-encoded SHA-256 digest (64 lowercase hex characters).
    Sha256,
    check_sha256
);

/// Agent id of the administrator writing from the admin panel. It is
/// reserved: no agent can authenticate with it, so only the control plane
/// publishes its card and signs its messages.
pub const OPERATOR_ID: &str = "operator";

impl AgentId {
    /// The reserved [`OPERATOR_ID`].
    pub fn operator() -> Self {
        Self(OPERATOR_ID.to_owned())
    }

    /// Whether this is the reserved [`OPERATOR_ID`].
    pub fn is_operator(&self) -> bool {
        self.0 == OPERATOR_ID
    }
}

/// Name of the namespace used when none is configured.
pub const DEFAULT_NAMESPACE: &str = "default";

impl Default for Namespace {
    fn default() -> Self {
        Self(DEFAULT_NAMESPACE.to_owned())
    }
}

impl Alias {
    /// Alias typed by hand: trimmed and lowercased. `Ok(None)` if blank.
    pub fn normalize(raw: &str) -> Result<Option<Self>, InvalidId> {
        let value = raw.trim().to_lowercase();
        if value.is_empty() {
            return Ok(None);
        }
        Self::parse(value).map(Some)
    }
}

/// Canonical identity of an agent on the broker: `<namespace>:<agent_id>`.
/// Used as MQTT username and as the main MQTT client id. Neither part can
/// contain `:`, so the mapping is injective across namespaces.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AgentIdentity {
    namespace: Namespace,
    agent_id: AgentId,
}

impl AgentIdentity {
    /// Identity of `agent_id` inside `namespace`.
    pub fn new(namespace: Namespace, agent_id: AgentId) -> Self {
        Self {
            namespace,
            agent_id,
        }
    }

    /// Parses `<namespace>:<agent_id>` (exactly one `:`).
    pub fn parse(value: &str) -> Result<Self, InvalidId> {
        let mut parts = value.split(':');
        match (parts.next(), parts.next(), parts.next()) {
            (Some(ns), Some(id), None) => Ok(Self::new(Namespace::parse(ns)?, AgentId::parse(id)?)),
            _ => Err(InvalidId::new(
                "agent identity",
                value,
                "must be `<namespace>:<agent_id>`",
            )),
        }
    }

    /// The namespace part.
    pub fn namespace(&self) -> &Namespace {
        &self.namespace
    }

    /// The agent id part.
    pub fn agent_id(&self) -> &AgentId {
        &self.agent_id
    }
}

impl fmt::Display for AgentIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.namespace, self.agent_id)
    }
}

impl TryFrom<String> for AgentIdentity {
    type Error = InvalidId;
    fn try_from(value: String) -> Result<Self, InvalidId> {
        Self::parse(&value)
    }
}

impl From<AgentIdentity> for String {
    fn from(value: AgentIdentity) -> String {
        value.to_string()
    }
}

impl FromStr for AgentIdentity {
    type Err = InvalidId;
    fn from_str(value: &str) -> Result<Self, InvalidId> {
        Self::parse(value)
    }
}

/// MQTT client id of a short-lived liveness probe:
/// `<namespace>:<agent_id>:probe:<8hex>`. It has three `:`, so it can never
/// equal a main client id (`<namespace>:<agent_id>`, exactly one `:`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProbeClientId {
    identity: AgentIdentity,
    nonce: u32,
}

impl ProbeClientId {
    /// Probe client id for `identity` with a caller-chosen random `nonce`.
    pub fn new(identity: AgentIdentity, nonce: u32) -> Self {
        Self { identity, nonce }
    }

    /// Parses `<namespace>:<agent_id>:probe:<8 lowercase hex>`.
    pub fn parse(value: &str) -> Result<Self, InvalidId> {
        let invalid = || {
            InvalidId::new(
                "probe client id",
                value,
                "must be `<namespace>:<agent_id>:probe:<8hex>`",
            )
        };
        let mut parts = value.split(':');
        let (Some(ns), Some(id), Some("probe"), Some(nonce), None) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) else {
            return Err(invalid());
        };
        if nonce.len() != 8
            || !nonce
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(invalid());
        }
        let nonce = u32::from_str_radix(nonce, 16).map_err(|_| invalid())?;
        let identity = AgentIdentity::new(Namespace::parse(ns)?, AgentId::parse(id)?);
        Ok(Self { identity, nonce })
    }

    /// Identity of the agent that owns the probe.
    pub fn identity(&self) -> &AgentIdentity {
        &self.identity
    }
}

impl fmt::Display for ProbeClientId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:probe:{:08x}", self.identity, self.nonce)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_accept_the_documented_format() {
        assert!(Namespace::parse("team-a_1").is_ok());
        assert!(AgentId::parse("0host-claude-repo").is_ok());
        assert!(Namespace::parse("a".repeat(32)).is_ok());
        assert!(AgentId::parse("a".repeat(64)).is_ok());
    }

    #[test]
    fn slugs_reject_injection_characters() {
        for bad in [
            "", "a/b", "a:b", "a+b", "a#b", "a b", "..", "a..", "-a", "_a", "A", "a.b", "ñ",
        ] {
            assert!(Namespace::parse(bad).is_err(), "namespace {bad:?}");
            assert!(AgentId::parse(bad).is_err(), "agent id {bad:?}");
        }
        assert!(Namespace::parse("a".repeat(33)).is_err());
        assert!(AgentId::parse("a".repeat(65)).is_err());
    }

    #[test]
    fn deserialization_validates() {
        assert!(serde_json::from_str::<AgentId>(r#""ok-id""#).is_ok());
        assert!(serde_json::from_str::<AgentId>(r#""bad/id""#).is_err());
        assert_eq!(
            serde_json::to_string(&AgentId::parse("ok-id").unwrap()).unwrap(),
            r#""ok-id""#
        );
    }

    #[test]
    fn message_id_accepts_uuids() {
        assert!(MessageId::parse("3f2b6c1e-8a4d-4c1b-9f0e-2d7a6b5c4e3f").is_ok());
        assert!(MessageId::parse("a/b").is_err());
        assert!(MessageId::parse("").is_err());
        assert!(MessageId::parse("x".repeat(65)).is_err());
    }

    #[test]
    fn sha256_requires_lowercase_hex() {
        assert!(Sha256::parse("a".repeat(64)).is_ok());
        assert!(Sha256::parse("A".repeat(64)).is_err());
        assert!(Sha256::parse("a".repeat(63)).is_err());
        assert!(Sha256::parse("g".repeat(64)).is_err());
    }

    #[test]
    fn alias_normalize_trims_and_lowercases() {
        assert_eq!(
            Alias::normalize("  P16 ").unwrap(),
            Some(Alias::parse("p16").unwrap())
        );
        assert_eq!(Alias::normalize("   ").unwrap(), None);
        assert!(Alias::normalize("a b").is_err());
    }

    #[test]
    fn identity_round_trips_and_is_injective() {
        let id = AgentIdentity::parse("team-a:dev-claude").unwrap();
        assert_eq!(id.namespace().as_str(), "team-a");
        assert_eq!(id.agent_id().as_str(), "dev-claude");
        assert_eq!(id.to_string(), "team-a:dev-claude");
        assert_ne!(id, AgentIdentity::parse("team-b:dev-claude").unwrap());
        for bad in ["team-a", "team-a:", ":x", "a:b:c", "a:b/c"] {
            assert!(AgentIdentity::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn probe_client_id_never_parses_as_identity() {
        let identity = AgentIdentity::parse("ns:agent").unwrap();
        let probe = ProbeClientId::new(identity.clone(), 0xdead_beef);
        let text = probe.to_string();
        assert_eq!(text, "ns:agent:probe:deadbeef");
        assert!(AgentIdentity::parse(&text).is_err());
        assert_eq!(ProbeClientId::parse(&text).unwrap(), probe);
        assert_eq!(probe.identity(), &identity);
        assert_eq!(
            ProbeClientId::new(identity, 1).to_string(),
            "ns:agent:probe:00000001"
        );
    }

    #[test]
    fn probe_client_id_rejects_malformed_values() {
        for bad in [
            "ns:agent",
            "ns:agent:probe",
            "ns:agent:probe:DEADBEEF",
            "ns:agent:probe:deadbee",
            "ns:agent:probe:deadbeef0",
            "ns:agent:probe:deadbeef:x",
            "ns:agent:prob:deadbeef",
            "ns:a/b:probe:deadbeef",
        ] {
            assert!(ProbeClientId::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn agent_id_containing_probe_word_does_not_collide_with_probes() {
        let id = AgentIdentity::parse("ns:agent-probe-deadbeef").unwrap();
        assert!(ProbeClientId::parse(&id.to_string()).is_err());
    }
}
