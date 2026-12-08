//! The roster of a namespace: the ids of its agents, retained by the
//! control plane on the namespace's `roster` topic.
//!
//! A broker hands a new subscription only as many retained messages as fit
//! the subscriber's queue (Mosquitto: `max_inflight_messages` +
//! `max_queued_messages`) and drops the rest, so a wildcard read of the
//! cards can miss some. The roster says which cards to expect; readers
//! fetch the missing ones by their exact topics, [`CARDS_PER_READ`] at a
//! time.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::ids::AgentId;

/// Card topics subscribed at once when fetching cards one by one: each
/// such subscription gets at most this many retained messages, well below
/// any broker queue the bus is deployed with.
pub const CARDS_PER_READ: usize = 50;

/// Agents of a namespace, sorted and without repeats.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Roster {
    /// The agent ids, the operator's included.
    #[serde(default)]
    pub agents: Vec<AgentId>,
}

impl Roster {
    /// A roster of `agents`, sorted and deduplicated.
    pub fn new(agents: impl IntoIterator<Item = AgentId>) -> Self {
        let agents: BTreeSet<AgentId> = agents.into_iter().collect();
        Self {
            agents: agents.into_iter().collect(),
        }
    }

    /// The agents of the roster not in `seen`, in order.
    pub fn missing<'a>(&'a self, seen: &BTreeSet<&AgentId>) -> Vec<&'a AgentId> {
        self.agents.iter().filter(|id| !seen.contains(id)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(s: &str) -> AgentId {
        AgentId::parse(s).unwrap()
    }

    #[test]
    fn a_roster_is_sorted_without_repeats_and_round_trips() {
        let r = Roster::new([id("b"), id("a"), id("b")]);
        assert_eq!(r.agents, [id("a"), id("b")]);
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(json, r#"{"agents":["a","b"]}"#);
        assert_eq!(serde_json::from_str::<Roster>(&json).unwrap(), r);
        assert_eq!(
            serde_json::from_str::<Roster>("{}").unwrap(),
            Roster::default()
        );
    }

    #[test]
    fn missing_lists_the_agents_not_seen() {
        let r = Roster::new([id("a"), id("b"), id("c")]);
        let (a, c) = (id("a"), id("c"));
        assert_eq!(r.missing(&BTreeSet::from([&a, &c])), [&id("b")]);
    }
}
