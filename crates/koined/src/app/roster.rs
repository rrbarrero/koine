//! Rosters: koined publishes, retained, the ids of each namespace's agents
//! (the operator included), so whoever reads the cards can tell which ones
//! a wildcard read missed and fetch them by their exact topics.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use koine_protocol::{AgentId, AgentIdentity, Namespace, Roster};
use tokio::sync::Mutex;

use crate::ports::{RosterBus, Store};

/// Rosters of every namespace.
pub struct Rosters {
    store: Arc<dyn Store>,
    bus: Arc<dyn RosterBus>,
    /// What the broker retains now, by namespace; one sync at a time.
    published: Mutex<BTreeMap<Namespace, Roster>>,
}

impl Rosters {
    /// Rosters of the namespaces in `store`, published on `bus`.
    pub fn new(store: Arc<dyn Store>, bus: Arc<dyn RosterBus>) -> Self {
        Self {
            store,
            bus,
            published: Mutex::default(),
        }
    }

    /// The roster each namespace should have: its enabled agents and the
    /// operator.
    pub fn wanted(&self) -> anyhow::Result<BTreeMap<Namespace, Roster>> {
        let mut ids: BTreeMap<Namespace, Vec<AgentId>> = self
            .store
            .list_namespaces()?
            .into_iter()
            .map(|n| (n.name, vec![AgentId::operator()]))
            .collect();
        for agent in self.store.list_agents()? {
            if let (true, Some(list)) = (agent.enabled, ids.get_mut(agent.identity.namespace())) {
                list.push(agent.identity.agent_id().clone());
            }
        }
        Ok(ids
            .into_iter()
            .map(|(ns, agents)| (ns, Roster::new(agents)))
            .collect())
    }

    /// Every identity whose card koined expects on the broker.
    pub fn expected(&self) -> anyhow::Result<Vec<AgentIdentity>> {
        Ok(self
            .wanted()?
            .into_iter()
            .flat_map(|(ns, roster)| {
                roster
                    .agents
                    .into_iter()
                    .map(move |id| AgentIdentity::new(ns.clone(), id))
            })
            .collect())
    }

    /// Publishes the rosters that changed since the last publish and clears
    /// those of deleted namespaces. Called after changes and periodically,
    /// so a failed publish is retried.
    pub async fn sync(&self) -> anyhow::Result<()> {
        let mut published = self.published.lock().await;
        let wanted = self.wanted()?;
        let gone: Vec<Namespace> = published
            .keys()
            .filter(|ns| !wanted.contains_key(*ns))
            .cloned()
            .collect();
        for ns in gone {
            self.bus.clear_roster(&ns).await?;
            published.remove(&ns);
        }
        for (ns, roster) in wanted {
            if published.get(&ns) != Some(&roster) {
                self.bus.publish_roster(&ns, &roster).await?;
                published.insert(ns, roster);
            }
        }
        Ok(())
    }
}

/// How complete the wildcard reads of the cards are. The broker gives a
/// new subscription only the retained messages that fit the subscriber's
/// queue and tells nobody; readers count what they had to fetch one by one.
#[derive(Debug, Default)]
pub struct CardReads {
    short: AtomicU64,
    missed: AtomicU64,
}

impl CardReads {
    /// Records a wildcard read by `reader` that missed `missed` cards found
    /// afterwards by their exact topics.
    pub fn record(&self, reader: &str, missed: usize) {
        if missed == 0 {
            return;
        }
        self.short.fetch_add(1, Ordering::Relaxed);
        self.missed
            .fetch_add(u64::try_from(missed).unwrap_or(u64::MAX), Ordering::Relaxed);
        tracing::warn!(
            reader,
            missed,
            "the broker dropped retained cards from a wildcard read (its queue is full); \
             fetched them one by one"
        );
    }

    /// Value of `koined_card_reads_short_total`.
    pub fn short(&self) -> u64 {
        self.short.load(Ordering::Relaxed)
    }

    /// Value of `koined_cards_missed_total`.
    pub fn missed(&self) -> u64 {
        self.missed.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::World;
    use crate::testing::FakeGroupBus;

    fn roster(bus: &FakeGroupBus, ns: &str) -> Option<Vec<String>> {
        bus.roster(ns)
            .flatten()
            .map(|r| r.agents.iter().map(ToString::to_string).collect())
    }

    #[tokio::test]
    async fn each_namespace_lists_its_enabled_agents_and_the_operator() {
        let w = World::new();
        let invite = w.invite("ns");
        w.enrollment
            .enroll_machine(&invite, Some("m"))
            .await
            .unwrap();
        w.agent("ns", "b").await;
        w.agent("ns", "a").await;
        let bus = Arc::new(FakeGroupBus::default());
        let rosters = Rosters::new(w.store.clone(), bus.clone());
        rosters.sync().await.unwrap();
        assert_eq!(
            roster(&bus, "ns"),
            Some(vec!["a".into(), "b".into(), "operator".into()])
        );
        let published = bus.publishes.load(Ordering::SeqCst);
        rosters.sync().await.unwrap();
        assert_eq!(
            bus.publishes.load(Ordering::SeqCst),
            published,
            "an unchanged roster is not published again"
        );

        // A disabled agent leaves it; a deleted namespace clears it.
        let mut b = w
            .store
            .agent(&AgentIdentity::parse("ns:b").unwrap())
            .unwrap()
            .unwrap();
        b.enabled = false;
        w.store.save_agent(&b).unwrap();
        rosters.sync().await.unwrap();
        assert_eq!(
            roster(&bus, "ns"),
            Some(vec!["a".into(), "operator".into()])
        );
        let expected: Vec<String> = rosters
            .expected()
            .unwrap()
            .iter()
            .map(ToString::to_string)
            .filter(|id| id.starts_with("ns:"))
            .collect();
        assert_eq!(expected, ["ns:a", "ns:operator"]);
        let mut a = w
            .store
            .agent(&AgentIdentity::parse("ns:a").unwrap())
            .unwrap()
            .unwrap();
        a.enabled = false;
        w.store.save_agent(&a).unwrap();
        for m in w.store.list_machines().unwrap() {
            let mut m = m;
            m.enabled = false;
            w.store.save_machine(&m).unwrap();
        }
        w.store
            .delete_namespace(&Namespace::parse("ns").unwrap())
            .unwrap();
        rosters.sync().await.unwrap();
        assert_eq!(bus.roster("ns"), Some(None), "cleared");
    }

    #[test]
    fn short_reads_are_counted() {
        let reads = CardReads::default();
        reads.record("janitor", 0);
        assert_eq!((reads.short(), reads.missed()), (0, 0));
        reads.record("janitor", 3);
        reads.record("card watch", 2);
        assert_eq!((reads.short(), reads.missed()), (2, 5));
    }
}
