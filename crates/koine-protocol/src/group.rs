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
}
