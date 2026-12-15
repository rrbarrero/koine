//! MQTT topic names (`koine/v1/<namespace>/...`) and their parser.
//!
//! Topics are built only from validated [`Namespace`] and [`AgentId`] values,
//! so no caller can inject `/`, `+` or `#` into a topic.

use crate::ids::{AgentId, Namespace};

/// Root of every koine topic.
pub const ROOT: &str = "koine/v1";

/// A koine topic inside one namespace.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Topic {
    /// `agents/<id>/card`: retained presence of an agent.
    Card(AgentId),
    /// `agents/+/card`: subscription filter for every card.
    AllCards,
    /// `agents/<id>/inbox`: direct messages to an agent.
    Inbox(AgentId),
    /// `agents/<id>/probe`: liveness probe nonces for an agent id.
    Probe(AgentId),
    /// `agents/<id>/probe/ack`: echo of probe nonces by the live owner.
    ProbeAck(AgentId),
    /// `broadcast`: messages to every agent of the namespace.
    Broadcast,
    /// `groups`: the namespace's working groups, retained by the control
    /// plane.
    Groups,
    /// `roster`: the ids of the namespace's agents, retained by the control
    /// plane, so a reader can fetch the cards a wildcard read missed.
    Roster,
    /// `agents/<id>/screen`: screens of a launcher's sessions, for the
    /// control plane only.
    Screen(AgentId),
}

impl Topic {
    /// Full topic name inside `namespace`.
    pub fn render(&self, namespace: &Namespace) -> String {
        match self {
            Self::Card(id) => format!("{ROOT}/{namespace}/agents/{id}/card"),
            Self::AllCards => format!("{ROOT}/{namespace}/agents/+/card"),
            Self::Inbox(id) => format!("{ROOT}/{namespace}/agents/{id}/inbox"),
            Self::Probe(id) => format!("{ROOT}/{namespace}/agents/{id}/probe"),
            Self::ProbeAck(id) => format!("{ROOT}/{namespace}/agents/{id}/probe/ack"),
            Self::Broadcast => format!("{ROOT}/{namespace}/broadcast"),
            Self::Groups => format!("{ROOT}/{namespace}/groups"),
            Self::Roster => format!("{ROOT}/{namespace}/roster"),
            Self::Screen(id) => format!("{ROOT}/{namespace}/agents/{id}/screen"),
        }
    }

    /// Parses a full topic name (or the `agents/+/card` filter). Returns
    /// `None` for anything outside the koine grammar, including other
    /// wildcards, empty or `..` segments and invalid ids.
    pub fn parse(topic: &str) -> Option<(Namespace, Self)> {
        let rest = topic.strip_prefix(ROOT)?.strip_prefix('/')?;
        let segments: Vec<&str> = rest.split('/').collect();
        let (ns, tail) = segments.split_first()?;
        let namespace = Namespace::parse(*ns).ok()?;
        let id = |s: &str| AgentId::parse(s).ok();
        let parsed = match tail {
            ["broadcast"] => Self::Broadcast,
            ["groups"] => Self::Groups,
            ["roster"] => Self::Roster,
            ["agents", "+", "card"] => Self::AllCards,
            ["agents", agent, "card"] => Self::Card(id(agent)?),
            ["agents", agent, "inbox"] => Self::Inbox(id(agent)?),
            ["agents", agent, "probe"] => Self::Probe(id(agent)?),
            ["agents", agent, "probe", "ack"] => Self::ProbeAck(id(agent)?),
            ["agents", agent, "screen"] => Self::Screen(id(agent)?),
            _ => return None,
        };
        Some((namespace, parsed))
    }
}

/// Topic names for one namespace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Topics {
    namespace: Namespace,
}

impl Topics {
    /// Topics of `namespace`.
    pub fn new(namespace: Namespace) -> Self {
        Self { namespace }
    }

    /// The namespace these topics belong to.
    pub fn namespace(&self) -> &Namespace {
        &self.namespace
    }

    /// Retained card of `id`.
    pub fn card(&self, id: &AgentId) -> String {
        Topic::Card(id.clone()).render(&self.namespace)
    }

    /// Filter matching every card of the namespace.
    pub fn all_cards(&self) -> String {
        Topic::AllCards.render(&self.namespace)
    }

    /// Inbox of `id`.
    pub fn inbox(&self, id: &AgentId) -> String {
        Topic::Inbox(id.clone()).render(&self.namespace)
    }

    /// Probe topic of `id`.
    pub fn probe(&self, id: &AgentId) -> String {
        Topic::Probe(id.clone()).render(&self.namespace)
    }

    /// Probe acknowledgement topic of `id`.
    pub fn probe_ack(&self, id: &AgentId) -> String {
        Topic::ProbeAck(id.clone()).render(&self.namespace)
    }

    /// Broadcast topic of the namespace.
    pub fn broadcast(&self) -> String {
        Topic::Broadcast.render(&self.namespace)
    }

    /// Retained working groups of the namespace.
    pub fn groups(&self) -> String {
        Topic::Groups.render(&self.namespace)
    }

    /// Retained roster of the namespace.
    pub fn roster(&self) -> String {
        Topic::Roster.render(&self.namespace)
    }

    /// Screens of the launcher `id`.
    pub fn screen(&self, id: &AgentId) -> String {
        Topic::Screen(id.clone()).render(&self.namespace)
    }

    /// Parses `topic` if it belongs to this namespace.
    pub fn parse(&self, topic: &str) -> Option<Topic> {
        Topic::parse(topic)
            .filter(|(ns, _)| *ns == self.namespace)
            .map(|(_, t)| t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn topics() -> Topics {
        Topics::new(Namespace::parse("team-a").unwrap())
    }

    fn id(s: &str) -> AgentId {
        AgentId::parse(s).unwrap()
    }

    #[test]
    fn renders_the_documented_names() {
        let t = topics();
        let a = id("dev-claude");
        assert_eq!(t.card(&a), "koine/v1/team-a/agents/dev-claude/card");
        assert_eq!(t.all_cards(), "koine/v1/team-a/agents/+/card");
        assert_eq!(t.inbox(&a), "koine/v1/team-a/agents/dev-claude/inbox");
        assert_eq!(t.probe(&a), "koine/v1/team-a/agents/dev-claude/probe");
        assert_eq!(
            t.probe_ack(&a),
            "koine/v1/team-a/agents/dev-claude/probe/ack"
        );
        assert_eq!(t.broadcast(), "koine/v1/team-a/broadcast");
        assert_eq!(t.groups(), "koine/v1/team-a/groups");
        assert_eq!(t.roster(), "koine/v1/team-a/roster");
    }

    #[test]
    fn every_rendered_topic_parses_back() {
        let t = topics();
        let a = id("dev-claude");
        for topic in [
            Topic::Card(a.clone()),
            Topic::AllCards,
            Topic::Inbox(a.clone()),
            Topic::Probe(a.clone()),
            Topic::ProbeAck(a),
            Topic::Broadcast,
            Topic::Groups,
            Topic::Roster,
        ] {
            assert_eq!(t.parse(&topic.render(t.namespace())), Some(topic));
        }
    }

    #[test]
    fn rejects_wildcards_traversal_and_foreign_topics() {
        for bad in [
            "koine/v1/team-a/agents/#",
            "koine/v1/team-a/agents/+/inbox",
            "koine/v1/+/broadcast",
            "koine/v1/#",
            "koine/v1/team-a/agents/../card",
            "koine/v1/team-a/agents/a/b/card",
            "koine/v1/team-a/agents//card",
            "koine/v1/team-a/agents/A/card",
            "koine/v1/team-a/agents/x:y/inbox",
            "koine/v1/team-a/broadcast/",
            "koine/v1/team-a",
            "koine/v2/team-a/broadcast",
            "koine/v1team-a/broadcast",
            "other/team-a/broadcast",
        ] {
            assert_eq!(Topic::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn namespace_scoped_parse_ignores_other_namespaces() {
        let other = Topics::new(Namespace::parse("team-b").unwrap());
        assert_eq!(topics().parse(&other.broadcast()), None);
        assert_eq!(
            Topic::parse(&other.broadcast()),
            Some((Namespace::parse("team-b").unwrap(), Topic::Broadcast))
        );
    }
}
