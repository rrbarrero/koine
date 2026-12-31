//! Presence records retained on `koine/v1/<ns>/agents/<id>/card`.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::{AgentId, AgentIdentity, Alias, Namespace};
use crate::signing::PublicKey;

/// Kind of client behind a bridge. Unknown values deserialize into
/// [`AgentKind::Other`] instead of failing, so a card from a newer bridge is
/// never dropped by an older one.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentKind {
    /// Claude Code.
    Claude,
    /// OpenAI Codex.
    Codex,
    /// OpenCode (v1 or v2 service).
    Opencode,
    /// Antigravity (CLI, App, IDE).
    Antigravity,
    /// ZeroClaw.
    Zeroclaw,
    /// Any MCP client without direct push.
    Generic,
    /// A kind this version does not know.
    #[serde(untagged)]
    Other(String),
}

impl AgentKind {
    /// Wire name of the kind.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Opencode => "opencode",
            Self::Antigravity => "antigravity",
            Self::Zeroclaw => "zeroclaw",
            Self::Generic => "generic",
            Self::Other(other) => other,
        }
    }
}

/// Presence record of an agent. The broker replaces it with an
/// `online: false` copy (last will) when the bridge dies.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentCard {
    /// Agent id inside its namespace.
    pub id: AgentId,
    /// Short name to address the agent by. `None` means "use the derived one"
    /// (see [`crate::alias::derive`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<Alias>,
    /// Namespace the agent lives in.
    #[serde(default)]
    pub namespace: Namespace,
    /// Client behind the bridge.
    pub kind: AgentKind,
    /// Host name of the machine running the bridge.
    pub host: String,
    /// Working directory of the agent.
    pub cwd: String,
    /// Free-form description.
    #[serde(default)]
    pub description: String,
    /// Whether the bridge is connected.
    pub online: bool,
    /// When this card was published.
    pub since: DateTime<Utc>,
    /// Build of the bridge (`<version> (<commit>)`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
    /// Ed25519 key that verifies this agent's envelope signatures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key: Option<PublicKey>,
    /// Whether this bridge can wake a new turn from a signed message.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wake: bool,
    /// Whether this bridge follows group modes: it keeps the group in
    /// replies, copies replies and group messages as its group's mode
    /// asks, and takes informative (`fyi`) copies.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub group_modes: bool,
    /// Whether this bridge gives its agent the norms of its groups.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub norms: bool,
    /// On the operator's card: whether this koined knows what each message
    /// to the user is for ([`crate::envelope::ForUser`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub for_user: bool,
    /// On the operator's card: whether this koined takes requests that the
    /// client also asks in its terminal, with a text or questions.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prompts: bool,
    /// Client hooks for which this bridge is accepting approval requests.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approvals: Vec<String>,
    /// What a host's launcher offers (only on a launcher's card).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher: Option<crate::launch::LauncherInfo>,
    /// Remaining client quota reported by this agent, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota: Option<crate::quota::AgentQuota>,
    /// Operating system of the machine running the bridge, as Rust names
    /// it (`std::env::consts::OS`: `linux`, `macos`, `windows`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    /// CPU architecture of that machine (`std::env::consts::ARCH`:
    /// `x86_64`, `aarch64`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
    /// Why this agent's bridge last ended with an error, published by the
    /// next start and cleared once a session ends cleanly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_failure: Option<LastFailure>,
    /// Set while the bridge starts no turns because a quota window is
    /// below its reserve.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_pause: Option<crate::reserve::QuotaPause>,
    /// What this bridge can notice when its agent may be stuck: the
    /// `WATCH_*` of [`crate::waiting`]. Empty in older bridges and without
    /// koined.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub watches: Vec<String>,
}

/// A bridge run that ended with an error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastFailure {
    /// When it ended.
    pub at: DateTime<Utc>,
    /// The error, shortened and with secrets removed.
    pub error: String,
}

impl LastFailure {
    /// Longest `error` a card carries, in characters.
    pub const MAX_ERROR_CHARS: usize = 400;

    /// Cuts `error` to [`Self::MAX_ERROR_CHARS`], ending it with `…`.
    pub fn truncate(&mut self) {
        if self.error.chars().count() > Self::MAX_ERROR_CHARS {
            self.error = self
                .error
                .chars()
                .take(Self::MAX_ERROR_CHARS - 1)
                .chain(['…'])
                .collect();
        }
    }
}

/// `(os, arch)` of the machine this runs on, for a card's `os` and `arch`.
pub fn local_platform() -> (Option<String>, Option<String>) {
    let name = |s: &str| (!s.is_empty()).then(|| s.to_owned());
    (name(std::env::consts::OS), name(std::env::consts::ARCH))
}

impl AgentCard {
    /// Canonical `<namespace>:<agent_id>` identity of the card's agent.
    pub fn identity(&self) -> AgentIdentity {
        AgentIdentity::new(self.namespace.clone(), self.id.clone())
    }

    /// The card's alias, or the derived one if the card carries none.
    pub fn effective_alias(&self) -> Alias {
        self.alias
            .clone()
            .unwrap_or_else(|| crate::alias::derive(&self.id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_json(kind: &str) -> String {
        format!(
            r#"{{"id":"a","kind":"{kind}","host":"h","cwd":"/","online":true,"since":"2026-01-01T00:00:00Z"}}"#
        )
    }

    #[test]
    fn unknown_kind_deserializes_as_other() {
        let card: AgentCard = serde_json::from_str(&minimal_json("future-ide")).unwrap();
        assert_eq!(card.kind, AgentKind::Other("future-ide".into()));
        let out = serde_json::to_value(&card).unwrap();
        assert_eq!(out["kind"], "future-ide");
    }

    #[test]
    fn known_kinds_round_trip_by_name() {
        for kind in [
            AgentKind::Claude,
            AgentKind::Codex,
            AgentKind::Opencode,
            AgentKind::Antigravity,
            AgentKind::Zeroclaw,
            AgentKind::Generic,
        ] {
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(json, format!("\"{}\"", kind.as_str()));
            assert_eq!(serde_json::from_str::<AgentKind>(&json).unwrap(), kind);
        }
    }

    #[test]
    fn optional_fields_default_and_are_omitted() {
        let card: AgentCard = serde_json::from_str(&minimal_json("codex")).unwrap();
        assert_eq!(card.namespace, Namespace::default());
        assert!(card.alias.is_none());
        assert!(card.description.is_empty());
        assert!(card.public_key.is_none());
        let out = serde_json::to_value(&card).unwrap();
        assert!(!card.wake);
        assert!(card.approvals.is_empty());
        for absent in [
            "alias",
            "version",
            "public_key",
            "wake",
            "quota",
            "approvals",
            "os",
            "arch",
            "last_failure",
        ] {
            assert!(out.get(absent).is_none(), "{absent} in {out}");
        }
        assert_eq!(card.identity().to_string(), "default:a");
    }

    #[test]
    fn card_without_platform_still_parses() {
        let card: AgentCard = serde_json::from_str(&minimal_json("claude")).unwrap();
        assert_eq!((card.os.as_deref(), card.arch.as_deref()), (None, None));
    }

    #[test]
    fn platform_round_trips() {
        let mut card: AgentCard = serde_json::from_str(&minimal_json("codex")).unwrap();
        card.os = Some("macos".into());
        card.arch = Some("aarch64".into());
        let json = serde_json::to_value(&card).unwrap();
        assert_eq!(json["os"], "macos");
        assert_eq!(json["arch"], "aarch64");
        assert_eq!(serde_json::from_value::<AgentCard>(json).unwrap(), card);
    }

    #[test]
    fn last_failure_round_trips() {
        let mut card: AgentCard = serde_json::from_str(&minimal_json("antigravity")).unwrap();
        assert!(card.last_failure.is_none());
        card.last_failure = Some(LastFailure {
            at: "2026-12-07T10:00:00Z".parse().unwrap(),
            error: "MCP handshake failed".into(),
        });
        let json = serde_json::to_value(&card).unwrap();
        assert_eq!(json["last_failure"]["error"], "MCP handshake failed");
        assert_eq!(json["last_failure"]["at"], "2026-12-07T10:00:00Z");
        assert_eq!(serde_json::from_value::<AgentCard>(json).unwrap(), card);
    }

    #[test]
    fn last_failure_truncates_long_errors() {
        let mut failure = LastFailure {
            at: chrono::DateTime::UNIX_EPOCH,
            error: "é".repeat(LastFailure::MAX_ERROR_CHARS + 10),
        };
        failure.truncate();
        assert_eq!(failure.error.chars().count(), LastFailure::MAX_ERROR_CHARS);
        assert!(failure.error.ends_with('…'));
        let short = "short".to_owned();
        failure.error.clone_from(&short);
        failure.truncate();
        assert_eq!(failure.error, short);
    }

    #[test]
    fn local_platform_names_this_machine() {
        let (os, arch) = local_platform();
        assert_eq!(os.as_deref(), Some(std::env::consts::OS));
        assert_eq!(arch.as_deref(), Some(std::env::consts::ARCH));
    }

    #[test]
    fn card_with_invalid_id_is_rejected() {
        let json = minimal_json("codex").replace(r#""id":"a""#, r#""id":"a/b""#);
        assert!(serde_json::from_str::<AgentCard>(&json).is_err());
    }

    #[test]
    fn approval_capability_round_trips() {
        let mut card: AgentCard = serde_json::from_str(&minimal_json("codex")).unwrap();
        card.approvals = vec!["codex".into()];
        let json = serde_json::to_value(&card).unwrap();
        assert_eq!(json["approvals"], serde_json::json!(["codex"]));
        assert_eq!(serde_json::from_value::<AgentCard>(json).unwrap(), card);
    }

    #[test]
    fn effective_alias_falls_back_to_derived() {
        let mut card: AgentCard = serde_json::from_str(&minimal_json("codex")).unwrap();
        assert_eq!(card.effective_alias(), crate::alias::derive(&card.id));
        card.alias = Some(Alias::parse("faro").unwrap());
        assert_eq!(card.effective_alias().as_str(), "faro");
    }
}
