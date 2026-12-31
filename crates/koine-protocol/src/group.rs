//! Working groups: named sets of agents of one namespace working on the
//! same initiative. They organise agents; they are not a security boundary
//! (every agent of the namespace can still reach every other).
//!
//! The control plane publishes the namespace's groups, retained, on
//! [`crate::Topic::Groups`]; only it can write there.

use serde::{Deserialize, Serialize};

use crate::ids::{AgentId, GroupName};

/// Longest group description.
pub const MAX_DESCRIPTION_BYTES: usize = 4096;

/// Longest alias, in characters.
pub const MAX_ALIAS_CHARS: usize = 48;

/// Punctuation an alias may hold besides letters, digits and spaces.
const ALIAS_PUNCTUATION: &str = "-_.,:'()&+/#@";

/// The alias to keep for `text`: trimmed, or `None` when it is empty
/// (which means "show the name again").
pub fn alias(text: &str) -> Result<Option<&str>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if text.chars().count() > MAX_ALIAS_CHARS {
        return Err(format!(
            "a group alias has at most {MAX_ALIAS_CHARS} characters"
        ));
    }
    if let Some(c) = text
        .chars()
        .find(|c| !(c.is_alphanumeric() || *c == ' ' || ALIAS_PUNCTUATION.contains(*c)))
    {
        return Err(format!(
            "a group alias holds letters, digits, spaces and {ALIAS_PUNCTUATION}; not {c:?}"
        ));
    }
    Ok(Some(text))
}

/// What names and aliases are compared by: trimmed, case ignored.
pub fn alias_key(text: &str) -> String {
    text.trim().to_lowercase()
}

/// One working group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    /// Its name, unique in the namespace. It never changes: messages,
    /// tasks and attachments carry it.
    pub name: GroupName,
    /// Name the panel shows instead, set by an administrator. Members can
    /// address the group by it too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// What the group works on, for its members to read.
    #[serde(default)]
    pub description: String,
    /// Members, sorted.
    #[serde(default)]
    pub members: Vec<AgentId>,
    /// How messages flow in the group's conversation.
    #[serde(default)]
    pub mode: GroupMode,
    /// Goes up with each change of the group's norms: its members read them
    /// again from koined.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub norms: u64,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde asks for it.
fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// How messages flow in a group's conversation. The default saves turns:
/// a message written to the group reaches only the members it names (all
/// of them when it names none), replies reach only whoever was answered,
/// and members' messages to the group are not copied to the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupMode {
    /// A message from the panel that names members (`@alias`) reaches only
    /// them. Otherwise it reaches every member.
    #[serde(default = "yes")]
    pub mentions_only: bool,
    /// A member's reply to a group message also reaches the other members,
    /// as an informative copy.
    #[serde(default)]
    pub replies_to_group: bool,
    /// Members' messages to the group are also copied to the panel.
    #[serde(default)]
    pub panel_sees_agents: bool,
}

fn yes() -> bool {
    true
}

impl Default for GroupMode {
    fn default() -> Self {
        Self {
            mentions_only: true,
            replies_to_group: false,
            panel_sees_agents: false,
        }
    }
}

impl Group {
    /// Whether `id` belongs to the group.
    pub fn has(&self, id: &AgentId) -> bool {
        self.members.binary_search(id).is_ok()
    }
}

/// Every group of a namespace, as retained on its groups topic.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Groups {
    /// The groups, sorted by name.
    #[serde(default)]
    pub groups: Vec<Group>,
}

impl Groups {
    /// The group called `name`.
    pub fn get(&self, name: &GroupName) -> Option<&Group> {
        self.groups.iter().find(|g| &g.name == name)
    }

    /// The group called or aliased `text` (trimmed, case ignored).
    pub fn find(&self, text: &str) -> Option<&Group> {
        let key = alias_key(text);
        self.groups
            .iter()
            .find(|g| g.name.as_str() == key)
            .or_else(|| {
                self.groups
                    .iter()
                    .find(|g| g.alias.as_deref().is_some_and(|a| alias_key(a) == key))
            })
    }

    /// Names of the groups `id` belongs to.
    pub fn of(&self, id: &AgentId) -> Vec<&GroupName> {
        self.groups
            .iter()
            .filter(|g| g.has(id))
            .map(|g| &g.name)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(s: &str) -> AgentId {
        AgentId::parse(s).unwrap()
    }

    #[test]
    fn membership_and_lookup() {
        let groups: Groups = serde_json::from_str(
            r#"{"groups":[{"name":"payments","description":"Stripe","members":["api","web"]},{"name":"ops","members":["api"]}]}"#,
        )
        .unwrap();
        let payments = GroupName::parse("payments").unwrap();
        assert!(groups.get(&payments).unwrap().has(&id("web")));
        assert!(!groups.get(&payments).unwrap().has(&id("ops")));
        assert_eq!(groups.of(&id("api")).len(), 2);
        assert!(groups.of(&id("nobody")).is_empty());
        assert!(serde_json::from_str::<Groups>(r#"{"groups":[{"name":"Bad Name"}]}"#).is_err());
    }

    #[test]
    fn a_group_is_found_by_its_name_or_its_alias() {
        let groups: Groups = serde_json::from_str(
            r#"{"groups":[{"name":"ops","alias":"Backend team"},{"name":"web"}]}"#,
        )
        .unwrap();
        assert_eq!(groups.find("ops").unwrap().name.as_str(), "ops");
        assert_eq!(groups.find(" backend TEAM ").unwrap().name.as_str(), "ops");
        assert_eq!(groups.find("web").unwrap().alias, None);
        assert!(groups.find("backend").is_none());
        // Without an alias the group is written as before aliases existed.
        let json = serde_json::to_string(groups.find("web").unwrap()).unwrap();
        assert!(!json.contains("alias"));
    }

    #[test]
    fn an_alias_is_trimmed_bounded_and_plain() {
        assert_eq!(alias("  Backend team "), Ok(Some("Backend team")));
        assert_eq!(alias("   "), Ok(None));
        assert!(alias(&"x".repeat(MAX_ALIAS_CHARS + 1)).is_err());
        assert!(alias("bad\nalias").is_err());
        assert_eq!(alias("Pagos (Q4)"), Ok(Some("Pagos (Q4)")));
    }

    #[test]
    fn a_group_without_a_mode_saves_turns() {
        let groups: Groups = serde_json::from_str(r#"{"groups":[{"name":"ops"}]}"#).unwrap();
        assert_eq!(groups.groups[0].mode, GroupMode::default());
        assert!(groups.groups[0].mode.mentions_only);
        let partial: GroupMode = serde_json::from_str(r#"{"replies_to_group":true}"#).unwrap();
        assert!(partial.mentions_only && partial.replies_to_group && !partial.panel_sees_agents);
    }
}
