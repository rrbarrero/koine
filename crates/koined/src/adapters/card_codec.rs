//! Decoding retained agent cards read from the broker.

use koine_protocol::{AgentCard, AgentIdentity, Topic};

use crate::app::live::CardChange;

/// Decodes a message on a card topic. `None` for other topics and
/// malformed cards (a card must sit on its own topic).
pub fn decode_card(topic: &str, payload: &[u8]) -> Option<CardChange> {
    let (ns, Topic::Card(owner)) = Topic::parse(topic)? else {
        return None;
    };
    if payload.is_empty() {
        return Some(CardChange::Removed(AgentIdentity::new(ns, owner)));
    }
    match serde_json::from_slice::<AgentCard>(payload) {
        Ok(card) if card.id == owner && card.namespace == ns => {
            Some(CardChange::Updated(Box::new(card)))
        }
        _ => {
            tracing::warn!(%topic, "ignoring malformed card");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use koine_protocol::{AgentId, AgentKind, Namespace};

    use super::*;

    fn card(ns: &str, id: &str) -> AgentCard {
        AgentCard {
            id: AgentId::parse(id).unwrap(),
            alias: None,
            namespace: Namespace::parse(ns).unwrap(),
            kind: AgentKind::Generic,
            host: "h".into(),
            cwd: "/".into(),
            description: String::new(),
            online: true,
            since: chrono::DateTime::UNIX_EPOCH,
            version: String::new(),
            public_key: None,
            wake: false,
            group_modes: false,
            launcher: None,
        }
    }

    #[test]
    fn cards_decode_only_on_their_own_topic() {
        let c = card("ns", "a");
        let body = serde_json::to_vec(&c).unwrap();
        assert_eq!(
            decode_card("koine/v1/ns/agents/a/card", &body),
            Some(CardChange::Updated(Box::new(c.clone())))
        );
        assert_eq!(
            decode_card("koine/v1/ns/agents/a/card", b""),
            Some(CardChange::Removed(c.identity()))
        );
        assert_eq!(decode_card("koine/v1/ns/agents/b/card", &body), None);
        assert_eq!(decode_card("koine/v1/other/agents/a/card", &body), None);
        assert_eq!(decode_card("koine/v1/ns/agents/a/inbox", &body), None);
        assert_eq!(decode_card("koine/v1/ns/agents/a/card", b"{"), None);
    }
}
