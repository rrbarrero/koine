//! Which topics each kind of MQTT session may read, subscribe to or write.
//! Everything outside the koine grammar or outside the agent's namespace is
//! denied.

use koine_protocol::{AgentIdentity, Topic};

/// Access mosquitto-go-auth asks about (Mosquitto ACL flags).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// `1`: receive a message on a concrete topic.
    Read,
    /// `2`: publish.
    Write,
    /// `4`: subscribe to a topic filter.
    Subscribe,
}

impl Access {
    /// From Mosquitto's `acc` value; anything else is not a valid request.
    pub fn from_acc(acc: i64) -> Option<Self> {
        match acc {
            1 => Some(Self::Read),
            2 => Some(Self::Write),
            4 => Some(Self::Subscribe),
            _ => None,
        }
    }
}

/// Kind of MQTT session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The bridge's main session (`<ns>:<agent_id>`).
    Main,
    /// A short-lived probe (`<ns>:<agent_id>:probe:<8hex>`): only what is
    /// needed before starting.
    Probe,
}

/// Whether `identity`, in a session of kind `role`, may access `topic`.
pub fn allowed(identity: &AgentIdentity, role: Role, topic: &str, access: Access) -> bool {
    let Some((ns, topic)) = Topic::parse(topic) else {
        return false;
    };
    if &ns != identity.namespace() {
        return false;
    }
    let me = identity.agent_id();
    let reading = matches!(access, Access::Read | Access::Subscribe);
    match (role, reading) {
        (Role::Probe, true) => match topic {
            Topic::Card(_) | Topic::AllCards | Topic::Roster => true,
            Topic::ProbeAck(id) => &id == me,
            _ => false,
        },
        (Role::Probe, false) => matches!(topic, Topic::Probe(id) if &id == me),
        (Role::Main, true) => match topic {
            Topic::Card(_) | Topic::AllCards | Topic::Broadcast | Topic::Groups | Topic::Roster => {
                true
            }
            Topic::Inbox(id) | Topic::Probe(id) | Topic::ProbeAck(id) => &id == me,
            // Screens are for the control plane alone.
            Topic::Screen(_) => false,
        },
        (Role::Main, false) => match topic {
            Topic::Inbox(_) | Topic::Broadcast => true,
            Topic::Card(id) | Topic::Probe(id) | Topic::ProbeAck(id) | Topic::Screen(id) => {
                &id == me
            }
            // Only the control plane (a superuser) writes groups and roster.
            Topic::AllCards | Topic::Groups | Topic::Roster => false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Access::{Read, Subscribe, Write};
    use Role::{Main, Probe};

    fn a() -> AgentIdentity {
        AgentIdentity::parse("ns:a").unwrap()
    }

    fn t(rest: &str) -> String {
        format!("koine/v1/ns/{rest}")
    }

    #[test]
    fn main_session_reads_its_own_and_shared_topics() {
        for topic in [
            "agents/a/inbox",
            "agents/a/probe",
            "agents/a/probe/ack",
            "agents/b/card",
            "agents/+/card",
            "broadcast",
            "groups",
            "roster",
        ] {
            assert!(allowed(&a(), Main, &t(topic), Subscribe), "{topic}");
            assert!(
                allowed(&a(), Main, &t(topic), Read) || topic.contains('+'),
                "{topic}"
            );
        }
    }

    #[test]
    fn main_session_cannot_read_others_inboxes_or_wildcards() {
        for topic in [
            "agents/b/inbox",
            "agents/+/inbox",
            "agents/#",
            "#",
            "agents/b/probe",
            "agents/a/screen",
            "agents/b/screen",
            "agents/+/screen",
        ] {
            assert!(!allowed(&a(), Main, &t(topic), Subscribe), "{topic}");
            assert!(!allowed(&a(), Main, &t(topic), Read), "{topic}");
        }
        assert!(!allowed(&a(), Main, "#", Subscribe));
        assert!(!allowed(&a(), Main, "koine/v1/+/broadcast", Subscribe));
    }

    #[test]
    fn main_session_writes() {
        for ok in [
            "agents/a/card",
            "agents/b/inbox",
            "broadcast",
            "agents/a/probe/ack",
            "agents/a/probe",
            "agents/a/screen",
        ] {
            assert!(allowed(&a(), Main, &t(ok), Write), "{ok}");
        }
        for denied in [
            "agents/b/card",
            "agents/+/card",
            "agents/b/probe/ack",
            "groups",
            "roster",
            "agents/b/screen",
        ] {
            assert!(!allowed(&a(), Main, &t(denied), Write), "{denied}");
            assert!(!allowed(&a(), Probe, &t(denied), Write), "{denied}");
        }
        assert!(!allowed(&a(), Probe, &t("groups"), Subscribe));
    }

    #[test]
    fn other_namespaces_are_off_limits() {
        for (topic, access) in [
            ("koine/v1/other/broadcast", Write),
            ("koine/v1/other/broadcast", Subscribe),
            ("koine/v1/other/agents/a/inbox", Read),
            ("koine/v1/other/agents/b/inbox", Write),
            ("koine/v1/other/agents/+/card", Subscribe),
        ] {
            assert!(!allowed(&a(), Main, topic, access), "{topic}");
        }
    }

    #[test]
    fn probe_session_is_minimal() {
        for ok in [
            "agents/b/card",
            "agents/+/card",
            "agents/a/probe/ack",
            "roster",
        ] {
            assert!(allowed(&a(), Probe, &t(ok), Subscribe), "{ok}");
        }
        assert!(allowed(&a(), Probe, &t("agents/a/probe"), Write));
        for (topic, access) in [
            ("agents/a/inbox", Subscribe),
            ("agents/a/inbox", Read),
            ("broadcast", Subscribe),
            ("agents/a/probe", Subscribe),
            ("agents/a/card", Write),
            ("agents/b/inbox", Write),
            ("broadcast", Write),
            ("agents/b/probe", Write),
        ] {
            assert!(
                !allowed(&a(), Probe, &t(topic), access),
                "{topic} {access:?}"
            );
        }
    }

    #[test]
    fn acc_values() {
        assert_eq!(Access::from_acc(1), Some(Read));
        assert_eq!(Access::from_acc(2), Some(Write));
        assert_eq!(Access::from_acc(4), Some(Subscribe));
        assert_eq!(Access::from_acc(3), None);
        assert_eq!(Access::from_acc(0), None);
    }
}
