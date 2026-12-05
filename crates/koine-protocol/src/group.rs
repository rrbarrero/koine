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

/// One working group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    /// Its name, unique in the namespace.
    pub name: GroupName,
    /// What the group works on, for its members to read.
    #[serde(default)]
    pub description: String,
    /// Members, sorted.
    #[serde(default)]
    pub members: Vec<AgentId>,
    /// How messages flow in the group's conversation.
    #[serde(default)]
    pub mode: GroupMode,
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
    fn a_group_without_a_mode_saves_turns() {
        let groups: Groups = serde_json::from_str(r#"{"groups":[{"name":"ops"}]}"#).unwrap();
        assert_eq!(groups.groups[0].mode, GroupMode::default());
        assert!(groups.groups[0].mode.mentions_only);
        let partial: GroupMode = serde_json::from_str(r#"{"replies_to_group":true}"#).unwrap();
        assert!(partial.mentions_only && partial.replies_to_group && !partial.panel_sees_agents);
    }
}
