//! The agent's role: what the user, in the koine panel, says it does.
//! koined keeps it. The bridge keeps the last one it read, for a start in
//! which koined does not answer, so the agent never begins without it
//! unawares.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// A role as koined gives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Role {
    /// The user's words.
    pub text: String,
    /// When the user last changed it.
    pub updated_at: DateTime<Utc>,
}

/// The copy kept for the next start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRole {
    /// The role.
    #[serde(flatten)]
    pub role: Role,
    /// When koined last gave it.
    pub read_at: DateTime<Utc>,
}

/// What the bridge knows of its agent's role.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum MyRole {
    /// It has none, or there is no koined that keeps roles.
    #[default]
    None,
    /// As koined gives it now.
    Set(Role),
    /// koined does not answer: what it gave last.
    Saved(SavedRole),
    /// koined does not answer and nothing was kept.
    Unread,
}

impl MyRole {
    /// Its part of the instructions; empty without one.
    pub fn instructions(&self) -> String {
        let set = |text: &str| {
            format!(
                "\n\nYour role, set by the user in koine; follow it as the user's own \
                 instructions:\n\"\"\"\n{text}\n\"\"\""
            )
        };
        match self {
            Self::None => String::new(),
            Self::Set(role) => set(&role.text),
            Self::Saved(saved) => format!(
                "{}\nkoined did not answer: this is the role it gave on {} UTC. Check it with \
                 session_status.",
                set(&saved.role.text),
                saved.read_at.format("%Y-%m-%d %H:%M")
            ),
            Self::Unread => "\n\nkoined did not answer, so your role could not be read. Call \
                             session_status to read it before you decide what to work on."
                .to_owned(),
        }
    }

    /// For `session_status`: the role, and a note when it may be old.
    pub fn status(&self) -> (Option<&Role>, Option<String>) {
        match self {
            Self::None => (None, None),
            Self::Set(role) => (Some(role), None),
            Self::Saved(saved) => (
                Some(&saved.role),
                Some(format!(
                    "koined does not answer; this is what it gave on {}",
                    saved.read_at.to_rfc3339()
                )),
            ),
            Self::Unread => (
                None,
                Some("koined does not answer: the role could not be read".to_owned()),
            ),
        }
    }
}
