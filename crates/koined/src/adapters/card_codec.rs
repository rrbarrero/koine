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
        Ok(mut card) if card.id == owner && card.namespace == ns => {
            if let Some(quota) = &card.quota
                && !quota.is_valid()
            {
                tracing::warn!(%topic, "dropping invalid quota from card");
                card.quota = None;
            }
            // The panel shows it as text: keep it to the protocol's length.
            if let Some(failure) = &mut card.last_failure {
                failure.truncate();
            }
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
            norms: false,
            for_user: false,
            prompts: false,
            approvals: Vec::new(),
            launcher: None,
            quota: None,
            os: None,
            arch: None,
            last_failure: None,
            quota_pause: None,
            watches: Vec::new(),
        }
    }

    #[test]
    fn card_codec_keeps_valid_quota_and_drops_invalid_quota() {
        let mut c = card("ns", "a");
        let valid = koine_protocol::AgentQuota {
            source: AgentKind::Antigravity,
            plan: Some("Google AI Pro".into()),
            measured_at: chrono::DateTime::parse_from_rfc3339("2026-12-06T10:00:00Z")
                .unwrap()
                .to_utc(),
            windows: vec![
                koine_protocol::QuotaWindow::normalized(
                    "gemini-5h",
                    Some("Gemini 5h"),
                    0.75,
                    None,
                    Some(18_000),
                    false,
                )
                .unwrap(),
            ],
            account: None,
        };
        c.quota = Some(valid.clone());
        let body = serde_json::to_vec(&c).unwrap();
        assert_eq!(
            decode_card("koine/v1/ns/agents/a/card", &body),
            Some(CardChange::Updated(Box::new(c.clone())))
        );

        let mut bad = c.clone();
        bad.quota.as_mut().unwrap().windows[0].remaining = 1.5;
        let body = serde_json::to_vec(&bad).unwrap();
        let mut expected = c;
        expected.quota = None;
        assert_eq!(
            decode_card("koine/v1/ns/agents/a/card", &body),
            Some(CardChange::Updated(Box::new(expected)))
        );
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

    #[test]
    fn long_last_failures_are_cut() {
        let mut c = card("team", "a");
        c.last_failure = Some(koine_protocol::LastFailure {
            at: chrono::DateTime::UNIX_EPOCH,
            error: "x".repeat(5_000),
        });
        let payload = serde_json::to_vec(&c).unwrap();
        let Some(CardChange::Updated(card)) = decode_card("koine/v1/team/agents/a/card", &payload)
        else {
            panic!("decoded");
        };
        let error = &card.last_failure.unwrap().error;
        assert_eq!(
            error.chars().count(),
            koine_protocol::LastFailure::MAX_ERROR_CHARS
        );
    }
}
