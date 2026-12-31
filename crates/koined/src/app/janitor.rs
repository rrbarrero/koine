//! Janitor: forgets retained cards of agents that are gone for good.
//!
//! A pass is all or nothing: any broker error aborts it before observations
//! are saved, so an unreachable broker never counts as agents failing their
//! probes.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::Duration;
use futures_util::{StreamExt, TryStreamExt};
use koine_protocol::{AgentCard, AgentIdentity};

use super::audit::record;
use super::roster::CardReads;
use crate::domain::audit::{AuditAction, AuditEvent, JANITOR};
use crate::domain::janitor::{Observation, Step, observe};
use crate::ports::{CardBus, Clock, Store};

/// Probes in flight at once during a pass.
pub const PROBE_CONCURRENCY: usize = 16;

/// Default time a card must stay unanswered before it is forgotten (7 days).
pub const DEFAULT_TTL: Duration = Duration::days(7);

/// Janitor use case.
pub struct Janitor {
    store: Arc<dyn Store>,
    bus: Arc<dyn CardBus>,
    clock: Arc<dyn Clock>,
    ttl: Duration,
    reads: Arc<CardReads>,
}

impl Janitor {
    /// Janitor forgetting cards after `ttl`.
    pub fn new(
        store: Arc<dyn Store>,
        bus: Arc<dyn CardBus>,
        clock: Arc<dyn Clock>,
        ttl: Duration,
    ) -> Self {
        Self {
            store,
            bus,
            clock,
            ttl,
            reads: Arc::default(),
        }
    }

    /// Counts the cards its wildcard reads miss in `reads`.
    #[must_use]
    pub fn reporting_to(mut self, reads: Arc<CardReads>) -> Self {
        self.reads = reads;
        self
    }

    /// Runs one pass. Returns the identities whose cards were forgotten.
    pub async fn pass(&self) -> anyhow::Result<Vec<AgentIdentity>> {
        let now = self.clock.now();
        // The wildcard read finds cards of agents koined no longer knows,
        // but the broker caps it; every enrolled agent's card is read in
        // batches it does not cap.
        let enrolled: Vec<AgentIdentity> = self
            .store
            .list_agents()?
            .into_iter()
            .map(|a| a.identity)
            .collect();
        let read = self.bus.cards(&enrolled).await?;
        self.reads.record("janitor", read.missed);
        // koined keeps the operator's cards itself and never answers probes.
        let cards: Vec<AgentCard> = read
            .cards
            .into_iter()
            .filter(|c| !c.id.is_operator())
            .collect();
        let previous: HashMap<AgentIdentity, Observation> = self
            .store
            .observations()?
            .into_iter()
            .map(|o| (o.identity.clone(), o))
            .collect();
        // Probe every card concurrently (bounded): a silent agent costs a
        // full probe timeout, so probing one by one would make a pass last
        // minutes with many absent agents.
        let bus = self.bus.clone();
        let probes = cards.iter().map(|card| {
            let (bus, identity) = (bus.clone(), card.identity());
            async move { bus.alive(&identity).await }
        });
        let answers: Vec<bool> = futures_util::stream::iter(probes.collect::<Vec<_>>())
            .buffered(PROBE_CONCURRENCY)
            .try_collect()
            .await?;
        let mut next = Vec::new();
        let mut candidates = Vec::new();
        for (card, answered) in cards.iter().zip(answers) {
            match observe(
                previous.get(&card.identity()),
                card,
                answered,
                now,
                self.ttl,
            ) {
                Step::Reset => {}
                Step::Keep(obs) => next.push(obs),
                Step::Forget(obs) => candidates.push((card, obs)),
            }
        }
        // Last check, concurrently too: a reconnect or a new card during
        // this pass protects the agent.
        let checks = candidates.iter().map(|(card, _)| {
            let (bus, identity) = (bus.clone(), card.identity());
            async move {
                let alive = bus.alive(&identity).await?;
                let current = bus.card(&identity).await?;
                anyhow::Ok((alive, current))
            }
        });
        let checked: Vec<_> = futures_util::stream::iter(checks.collect::<Vec<_>>())
            .buffered(PROBE_CONCURRENCY)
            .try_collect()
            .await?;
        let mut forgotten = Vec::new();
        for ((card, obs), (alive, current)) in candidates.into_iter().zip(checked) {
            if alive || current.as_ref() != Some(card) {
                continue;
            }
            let identity = card.identity();
            self.bus.delete_card(&identity).await?;
            record(
                &*self.store,
                &AuditEvent::new(now, AuditAction::CardExpired, identity.to_string(), JANITOR),
            );
            tracing::info!(
                %identity,
                absent_since = %obs.first_absent,
                "forgot the card of an absent agent"
            );
            forgotten.push(identity);
        }
        // Observations of cards that disappeared are dropped with the rest.
        self.store.replace_observations(&next)?;
        Ok(forgotten)
    }
}

#[cfg(test)]
mod tests {
    use koine_protocol::{AgentCard, AgentId, AgentKind, Namespace};

    use super::*;
    use crate::adapters::outbound::sqlite::SqliteStore;
    use crate::testing::{FakeCards, FakeClock};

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

    struct World {
        bus: Arc<FakeCards>,
        clock: Arc<FakeClock>,
        store: Arc<SqliteStore>,
    }

    impl World {
        fn new(cards: &[AgentCard]) -> Self {
            let bus = Arc::new(FakeCards::default());
            for c in cards {
                bus.cards.lock().unwrap().insert(c.identity(), c.clone());
            }
            Self {
                bus,
                clock: Arc::new(FakeClock::new()),
                store: Arc::new(SqliteStore::in_memory().unwrap()),
            }
        }

        fn janitor(&self) -> Janitor {
            Janitor::new(
                self.store.clone(),
                self.bus.clone(),
                self.clock.clone(),
                Duration::hours(10),
            )
        }

        fn deleted(&self) -> Vec<AgentIdentity> {
            self.bus.deleted.lock().unwrap().clone()
        }
    }

    fn id(s: &str) -> AgentIdentity {
        AgentIdentity::parse(&format!("ns:{s}")).unwrap()
    }

    #[tokio::test]
    async fn forgets_after_ttl_and_two_failed_probes() {
        let w = World::new(&[card("gone", true), card("off", false)]);
        let j = w.janitor();
        assert!(j.pass().await.unwrap().is_empty());
        w.clock.advance(Duration::hours(9));
        assert!(j.pass().await.unwrap().is_empty(), "TTL not reached");
        w.clock.advance(Duration::hours(1));
        let mut gone = j.pass().await.unwrap();
        gone.sort();
        assert_eq!(gone, vec![id("gone"), id("off")]);
        assert!(w.store.observations().unwrap().is_empty());
        let mut audited: Vec<_> = w
            .store
            .recent_events(10)
            .unwrap()
            .into_iter()
            .map(|e| (e.action, e.subject, e.actor))
            .collect();
        audited.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(
            audited,
            [
                (AuditAction::CardExpired, "ns:gone".into(), JANITOR.into()),
                (AuditAction::CardExpired, "ns:off".into(), JANITOR.into()),
            ]
        );
    }

    #[tokio::test]
    async fn an_answer_protects_and_resets() {
        let w = World::new(&[card("live", true)]);
        let j = w.janitor();
        j.pass().await.unwrap();
        w.bus.alive.lock().unwrap().insert(id("live"));
        w.clock.advance(Duration::hours(20));
        assert!(j.pass().await.unwrap().is_empty());
        assert!(
            w.store.observations().unwrap().is_empty(),
            "observation reset"
        );
        w.bus.alive.lock().unwrap().clear();
        w.clock.advance(Duration::hours(1));
        j.pass().await.unwrap();
        w.clock.advance(Duration::hours(1));
        assert!(
            j.pass().await.unwrap().is_empty(),
            "the TTL starts again after an answer"
        );
    }

    #[tokio::test]
    async fn broker_errors_abort_the_pass_without_counting() {
        let w = World::new(&[card("a", true)]);
        let j = w.janitor();
        j.pass().await.unwrap();
        let before = w.store.observations().unwrap();
        *w.bus.broken.lock().unwrap() = true;
        w.clock.advance(Duration::hours(20));
        assert!(j.pass().await.is_err());
        assert_eq!(w.store.observations().unwrap(), before, "nothing counted");
        *w.bus.broken.lock().unwrap() = false;
        // Only one failed probe so far: an online card survives this pass.
        assert!(
            j.pass().await.unwrap().len() == 1,
            "second probe, past the TTL"
        );
    }

    #[tokio::test]
    async fn observations_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("k.db");
        let bus = Arc::new(FakeCards::default());
        let c = card("gone", true);
        bus.cards.lock().unwrap().insert(c.identity(), c);
        let clock = Arc::new(FakeClock::new());
        let make = || {
            Janitor::new(
                Arc::new(SqliteStore::open(&path).unwrap()),
                bus.clone(),
                clock.clone(),
                Duration::hours(10),
            )
        };
        make().pass().await.unwrap();
        clock.advance(Duration::hours(10));
        // A new process, same database: the first absence is remembered.
        assert_eq!(make().pass().await.unwrap(), vec![id("gone")]);
    }

    #[tokio::test]
    async fn an_enrolled_agents_card_the_wildcard_read_misses_is_still_forgotten() {
        // The broker dropped bob's card from the wildcard read, as it does
        // past its queue limits; koined still knows bob.
        let w = World::new(&[card("bob", false), card("orphan", false)]);
        w.bus.dropped.lock().unwrap().insert(id("bob"));
        w.store
            .create_namespace(&Namespace::parse("ns").unwrap(), "", w.clock.now())
            .unwrap();
        let token = crate::app::enroll::new_agent_token(&crate::testing::CountingRandom::default());
        w.store
            .insert_agent(&crate::domain::agent::Agent::enroll(
                id("bob"),
                &token,
                None,
                w.clock.now(),
            ))
            .unwrap();
        let reads = Arc::new(CardReads::default());
        let j = w.janitor().reporting_to(reads.clone());
        assert!(j.pass().await.unwrap().is_empty());
        assert_eq!(w.store.observations().unwrap().len(), 2, "both observed");
        assert_eq!(
            (reads.short(), reads.missed()),
            (1, 1),
            "the miss is counted"
        );
        w.clock.advance(Duration::hours(10));
        let mut gone = j.pass().await.unwrap();
        gone.sort();
        // The orphan, unknown to koined, still comes from the wildcard read.
        assert_eq!(gone, vec![id("bob"), id("orphan")]);
    }

    #[tokio::test]
    async fn a_reconnect_during_the_pass_saves_the_card() {
        let w = World::new(&[card("back", false)]);
        let j = w.janitor();
        j.pass().await.unwrap();
        w.clock.advance(Duration::hours(10));
        // The card changed (a new bridge published) before deletion.
        let mut fresh = card("back", true);
        fresh.since = chrono::DateTime::UNIX_EPOCH + Duration::hours(1);
        w.bus.cards.lock().unwrap().insert(id("back"), fresh);
        j.pass().await.unwrap();
        assert!(w.deleted().is_empty());
    }
}
