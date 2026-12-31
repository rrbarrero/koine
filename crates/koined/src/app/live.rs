//! Live view of the retained agent cards for the admin panel. A watcher
//! on the broker feeds it; each panel session reads a snapshot and then
//! follows the changes.

use std::collections::{BTreeMap, HashSet};
use std::sync::Mutex;

use koine_protocol::{AgentCard, AgentIdentity};
use tokio::sync::broadcast;

/// Changes kept for slow readers before they must take a new snapshot.
pub const CHANGES_CAPACITY: usize = 256;

/// One change to the set of cards.
#[derive(Debug, Clone, PartialEq)]
pub enum CardChange {
    /// A card was published or replaced.
    Updated(Box<AgentCard>),
    /// A card was cleared.
    Removed(AgentIdentity),
}

/// Current cards plus a feed of changes.
pub struct LiveCards {
    cards: Mutex<BTreeMap<AgentIdentity, AgentCard>>,
    changes: broadcast::Sender<CardChange>,
}

impl Default for LiveCards {
    fn default() -> Self {
        Self {
            cards: Mutex::default(),
            changes: broadcast::channel(CHANGES_CAPACITY).0,
        }
    }
}

impl LiveCards {
    /// Every card now, by identity.
    pub fn snapshot(&self) -> Vec<AgentCard> {
        self.cards
            .lock()
            .expect("cards")
            .values()
            .cloned()
            .collect()
    }

    /// The card of `identity`, if any.
    pub fn get(&self, identity: &AgentIdentity) -> Option<AgentCard> {
        self.cards.lock().expect("cards").get(identity).cloned()
    }

    /// The current cards and a receiver of every later change, taken
    /// together so no change falls between them.
    pub fn follow(&self) -> (Vec<AgentCard>, broadcast::Receiver<CardChange>) {
        let cards = self.cards.lock().expect("cards");
        (cards.values().cloned().collect(), self.changes.subscribe())
    }

    /// Applies one change; unchanged cards are not announced.
    pub fn apply(&self, change: CardChange) {
        let mut cards = self.cards.lock().expect("cards");
        let changed = match &change {
            CardChange::Updated(card) => {
                cards.insert(card.identity(), (**card).clone()).as_ref() != Some(&**card)
            }
            CardChange::Removed(identity) => cards.remove(identity).is_some(),
        };
        if changed {
            // No receivers is fine: nobody has the panel open.
            let _ = self.changes.send(change);
        }
    }

    /// After a reconnect the broker resends every retained card: those
    /// not resent were cleared while the watcher was away.
    pub fn retain_only(&self, present: &HashSet<AgentIdentity>) {
        let gone: Vec<AgentIdentity> = self
            .cards
            .lock()
            .expect("cards")
            .keys()
            .filter(|id| !present.contains(*id))
            .cloned()
            .collect();
        for id in gone {
            self.apply(CardChange::Removed(id));
        }
    }
}

#[cfg(test)]
mod tests {
    use koine_protocol::{AgentId, AgentKind, Namespace};

    use super::*;

    fn card(id: &str, online: bool) -> AgentCard {
        AgentCard {
            id: AgentId::parse(id).unwrap(),
            alias: None,
            namespace: Namespace::parse("ns").unwrap(),
            kind: AgentKind::Generic,
            host: "h".into(),
            cwd: "/".into(),
            description: String::new(),
            online,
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
    fn followers_get_the_snapshot_then_only_real_changes() {
        let live = LiveCards::default();
        live.apply(CardChange::Updated(Box::new(card("a", true))));
        let (snapshot, mut rx) = live.follow();
        assert_eq!(snapshot, [card("a", true)]);
        live.apply(CardChange::Updated(Box::new(card("a", true))));
        live.apply(CardChange::Updated(Box::new(card("a", false))));
        live.apply(CardChange::Removed(card("b", true).identity()));
        live.apply(CardChange::Removed(card("a", true).identity()));
        assert_eq!(
            rx.try_recv().unwrap(),
            CardChange::Updated(Box::new(card("a", false)))
        );
        assert_eq!(
            rx.try_recv().unwrap(),
            CardChange::Removed(card("a", true).identity())
        );
        assert!(
            rx.try_recv().is_err(),
            "repeats and unknown removals are silent"
        );
        assert!(live.snapshot().is_empty());
    }

    #[test]
    fn retain_only_removes_cards_cleared_while_away() {
        let live = LiveCards::default();
        live.apply(CardChange::Updated(Box::new(card("a", true))));
        live.apply(CardChange::Updated(Box::new(card("b", true))));
        let (_, mut rx) = live.follow();
        live.retain_only(&HashSet::from([card("a", true).identity()]));
        assert_eq!(live.snapshot(), [card("a", true)]);
        assert_eq!(
            rx.try_recv().unwrap(),
            CardChange::Removed(card("b", true).identity())
        );
    }

    #[test]
    fn quota_changes_emit_only_when_value_changes() {
        let live = LiveCards::default();
        let mut c = card("a", true);
        live.apply(CardChange::Updated(Box::new(c.clone())));
        let (_, mut rx) = live.follow();

        let q1 = koine_protocol::AgentQuota {
            source: AgentKind::Antigravity,
            plan: Some("Google AI Pro".into()),
            measured_at: chrono::DateTime::parse_from_rfc3339("2026-12-06T10:00:00Z")
                .unwrap()
                .to_utc(),
            windows: vec![
                koine_protocol::QuotaWindow::normalized("gemini-5h", None, 0.8, None, None, false)
                    .unwrap(),
            ],
            account: None,
        };
        c.quota = Some(q1);
        live.apply(CardChange::Updated(Box::new(c.clone())));
        assert_eq!(
            rx.try_recv().unwrap(),
            CardChange::Updated(Box::new(c.clone()))
        );

        // Identical card with same quota emits nothing.
        live.apply(CardChange::Updated(Box::new(c)));
        assert!(rx.try_recv().is_err());
    }
}
