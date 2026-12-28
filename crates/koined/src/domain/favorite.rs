//! Favorite chats of the operator: shared by the panel and the app, like
//! what has been read.

use std::fmt;

use koine_protocol::{AgentIdentity, GroupName, Namespace};

/// Most favorites kept.
pub const MAX_FAVORITES: usize = 200;

/// A chat marked as favorite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Favorite {
    /// The chat with an agent.
    Agent(AgentIdentity),
    /// The conversation of a working group.
    Group(Namespace, GroupName),
}

impl Favorite {
    /// Reads the `kind` (`agent` or `group`) and the `<namespace>:<name>`
    /// of the API.
    pub fn parse(kind: &str, id: &str) -> Result<Self, String> {
        match kind {
            "agent" => AgentIdentity::parse(id)
                .map(Self::Agent)
                .map_err(|e| e.to_string()),
            "group" => {
                let (ns, name) = id
                    .split_once(':')
                    .ok_or_else(|| format!("`{id}` is not <namespace>:<group>"))?;
                Ok(Self::Group(
                    Namespace::parse(ns).map_err(|e| e.to_string())?,
                    GroupName::parse(name).map_err(|e| e.to_string())?,
                ))
            }
            _ => Err(format!("`{kind}` is not `agent` or `group`")),
        }
    }

    /// Its kind in the API.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Agent(_) => "agent",
            Self::Group(..) => "group",
        }
    }
}

/// The `<namespace>:<name>` of the chat.
impl fmt::Display for Favorite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Agent(id) => id.fmt(f),
            Self::Group(ns, name) => write!(f, "{ns}:{name}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favorites_round_trip_and_reject_anything_else() {
        for (kind, id) in [("agent", "team:m-bob"), ("group", "team:payments")] {
            let f = Favorite::parse(kind, id).unwrap();
            assert_eq!((f.kind(), f.to_string().as_str()), (kind, id));
        }
        for (kind, id) in [
            ("host", "team:m-bob"),
            ("agent", "m-bob"),
            ("group", "payments"),
            ("group", "team:Payments"),
            ("group", "a:b:c"),
        ] {
            assert!(Favorite::parse(kind, id).is_err(), "{kind} {id}");
        }
    }
}
