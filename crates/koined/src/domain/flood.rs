//! Guard against message storms between agents. The broker asks the control
//! plane before every publish, so these limits hold whatever bridge version
//! each agent runs. Time is passed in, so limits are tested without waiting.

use std::collections::{BTreeMap, HashMap, VecDeque};

use chrono::{DateTime, Duration, Utc};
use koine_protocol::{AgentId, AgentIdentity, Namespace};

use super::rate::{Limiter, Rate};

/// Limits applied to agent publishes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FloodPolicy {
    /// Messages one agent may send; a namespace broadcast costs one per
    /// live agent of the namespace.
    pub sender: Rate,
    /// Messages two agents may exchange, both directions, within `pair_window`.
    pub pair_max: usize,
    /// Window of `pair_max`.
    pub pair_window: Duration,
    /// How long a pair stays cut after exceeding `pair_max`.
    pub pair_cooldown: Duration,
}

impl Default for FloodPolicy {
    fn default() -> Self {
        Self {
            sender: Rate {
                per_minute: 30.0,
                burst: 30.0,
            },
            pair_max: 20,
            pair_window: Duration::minutes(10),
            pair_cooldown: Duration::minutes(15),
        }
    }
}

/// Where a publish goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Destination<'a> {
    /// One agent's inbox.
    Agent(&'a AgentId),
    /// The namespace broadcast, reaching `recipients` agents.
    Broadcast {
        /// Live agents of the namespace, at least one.
        recipients: usize,
    },
}

/// Why a publish was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The sender is over its rate.
    Sender {
        /// Seconds until it may send again.
        retry_after: u64,
        /// Whether this is the first refusal of a run, worth logging.
        first: bool,
    },
    /// The pair exchanged too much and is cut until `until`. `tripped` is
    /// true for the publish that cut it.
    Pair {
        /// End of the cut.
        until: DateTime<Utc>,
        /// Whether this publish cut the pair.
        tripped: bool,
    },
}

/// Two agents of a namespace, in a fixed order.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pair {
    /// Their namespace.
    pub namespace: Namespace,
    /// The smaller id.
    pub a: AgentId,
    /// The larger id.
    pub b: AgentId,
}

impl Pair {
    /// The pair of `x` and `y` in `namespace`.
    pub fn new(namespace: Namespace, x: AgentId, y: AgentId) -> Self {
        let (a, b) = if x <= y { (x, y) } else { (y, x) };
        Self { namespace, a, b }
    }
}

#[derive(Debug, Default)]
struct PairState {
    sent: VecDeque<DateTime<Utc>>,
    cut_until: Option<DateTime<Utc>>,
}

/// A pair that is currently cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CutPair {
    /// The pair.
    pub pair: Pair,
    /// End of the cut.
    pub until: DateTime<Utc>,
}

/// An agent refused recently for its rate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitedSender {
    /// The agent.
    pub identity: AgentIdentity,
    /// Last refusal.
    pub at: DateTime<Utc>,
}

/// Pairs and senders are dropped from memory after this long without traffic.
const IDLE: Duration = Duration::minutes(30);
/// How long a sender refusal stays listed in the status.
const LIMITED_SHOWN: Duration = Duration::minutes(10);

/// Storm guard state for every agent of every namespace.
#[derive(Debug)]
pub struct FloodGuard {
    policy: FloodPolicy,
    senders: Limiter,
    pairs: HashMap<Pair, PairState>,
    limited: BTreeMap<AgentIdentity, DateTime<Utc>>,
}

impl FloodGuard {
    /// Guard applying `policy`.
    pub fn new(policy: FloodPolicy) -> Self {
        Self {
            policy,
            senders: Limiter::new(policy.sender),
            pairs: HashMap::new(),
            limited: BTreeMap::new(),
        }
    }

    /// Decides one publish by `from`. A refused publish consumes nothing.
    /// Messages to the operator are not counted per pair: the operator is
    /// the person at the panel, who cannot take part in a loop.
    pub fn check(
        &mut self,
        from: &AgentIdentity,
        to: Destination<'_>,
        now: DateTime<Utc>,
    ) -> Result<(), Refusal> {
        self.prune(now);
        let pair = match to {
            Destination::Agent(id) if !id.is_operator() => Some(Pair::new(
                from.namespace().clone(),
                from.agent_id().clone(),
                id.clone(),
            )),
            _ => None,
        };
        if let Some(pair) = &pair
            && let Some(until) = self.pairs.get(pair).and_then(|p| p.cut_until)
            && until > now
        {
            return Err(Refusal::Pair {
                until,
                tripped: false,
            });
        }
        if let Some(pair) = &pair {
            let window = self.policy.pair_window;
            let state = self.pairs.entry(pair.clone()).or_default();
            while state.sent.front().is_some_and(|&t| now - t >= window) {
                state.sent.pop_front();
            }
            if state.sent.len() >= self.policy.pair_max {
                let until = now + self.policy.pair_cooldown;
                state.sent.clear();
                state.cut_until = Some(until);
                return Err(Refusal::Pair {
                    until,
                    tripped: true,
                });
            }
        }
        let cost = match to {
            Destination::Agent(_) => 1,
            Destination::Broadcast { recipients } => recipients.max(1),
        };
        if let Err(retry_after) = self.senders.take_n(&from.to_string(), cost as f64, now) {
            let first = self.limited.insert(from.clone(), now).is_none();
            return Err(Refusal::Sender { retry_after, first });
        }
        if let Some(pair) = pair {
            self.pairs.entry(pair).or_default().sent.push_back(now);
        }
        Ok(())
    }

    /// Lifts the cut of `pair`, if any. Returns whether it was cut.
    pub fn restore(&mut self, pair: &Pair, now: DateTime<Utc>) -> bool {
        self.pairs
            .remove(pair)
            .and_then(|p| p.cut_until)
            .is_some_and(|until| until > now)
    }

    /// Pairs cut right now, ordered.
    pub fn cut_pairs(&self, now: DateTime<Utc>) -> Vec<CutPair> {
        let mut cut: Vec<_> = self
            .pairs
            .iter()
            .filter_map(|(pair, state)| {
                let until = state.cut_until.filter(|&u| u > now)?;
                Some(CutPair {
                    pair: pair.clone(),
                    until,
                })
            })
            .collect();
        cut.sort_by(|x, y| x.pair.cmp(&y.pair));
        cut
    }

    /// Agents refused for their rate in the last minutes.
    pub fn limited_senders(&self, now: DateTime<Utc>) -> Vec<LimitedSender> {
        self.limited
            .iter()
            .filter(|&(_, &at)| now - at < LIMITED_SHOWN)
            .map(|(identity, &at)| LimitedSender {
                identity: identity.clone(),
                at,
            })
            .collect()
    }

    fn prune(&mut self, now: DateTime<Utc>) {
        self.pairs.retain(|_, state| {
            state.cut_until.is_some_and(|u| u > now)
                || state.sent.back().is_some_and(|&t| now - t < IDLE)
        });
        self.limited.retain(|_, &mut at| now - at < LIMITED_SHOWN);
        self.senders.forget_idle(now - IDLE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: i64) -> DateTime<Utc> {
        DateTime::UNIX_EPOCH + Duration::seconds(secs)
    }

    fn id(s: &str) -> AgentIdentity {
        AgentIdentity::parse(&format!("default:{s}")).unwrap()
    }

    fn agent(s: &str) -> AgentId {
        AgentId::parse(s).unwrap()
    }

    fn policy() -> FloodPolicy {
        FloodPolicy {
            sender: Rate {
                per_minute: 6.0,
                burst: 3.0,
            },
            pair_max: 4,
            pair_window: Duration::minutes(10),
            pair_cooldown: Duration::minutes(15),
        }
    }

    #[test]
    fn a_sender_over_its_rate_is_refused_until_it_refills() {
        let mut g = FloodGuard::new(policy());
        let (a, b, c) = (id("a"), agent("b"), agent("c"));
        for to in [&b, &c, &b] {
            assert!(g.check(&a, Destination::Agent(to), at(0)).is_ok());
        }
        assert_eq!(
            g.check(&a, Destination::Agent(&c), at(0)),
            Err(Refusal::Sender {
                retry_after: 10,
                first: true
            })
        );
        assert!(matches!(
            g.check(&a, Destination::Agent(&c), at(1)),
            Err(Refusal::Sender { first: false, .. })
        ));
        assert_eq!(g.limited_senders(at(1))[0].identity, a);
        assert!(g.check(&a, Destination::Agent(&c), at(11)).is_ok());
    }

    #[test]
    fn a_broadcast_costs_one_per_recipient() {
        let mut g = FloodGuard::new(policy());
        let a = id("a");
        assert!(
            g.check(&a, Destination::Broadcast { recipients: 4 }, at(0))
                .is_err(),
            "four recipients exceed a burst of three"
        );
        assert!(
            g.check(&a, Destination::Broadcast { recipients: 3 }, at(0))
                .is_ok()
        );
    }

    #[test]
    fn a_ping_pong_cuts_the_pair_both_ways_and_spares_others() {
        let mut g = FloodGuard::new(FloodPolicy {
            sender: Rate {
                per_minute: 600.0,
                burst: 100.0,
            },
            ..policy()
        });
        let (a, b) = (id("a"), id("b"));
        for i in 0..4 {
            let (from, to) = if i % 2 == 0 { (&a, &b) } else { (&b, &a) };
            assert!(
                g.check(from, Destination::Agent(to.agent_id()), at(i))
                    .is_ok()
            );
        }
        let until = at(4) + Duration::minutes(15);
        assert_eq!(
            g.check(&a, Destination::Agent(b.agent_id()), at(4)),
            Err(Refusal::Pair {
                until,
                tripped: true
            })
        );
        assert_eq!(
            g.check(&b, Destination::Agent(a.agent_id()), at(5)),
            Err(Refusal::Pair {
                until,
                tripped: false
            })
        );
        assert!(g.check(&a, Destination::Agent(&agent("c")), at(5)).is_ok());
        assert_eq!(g.cut_pairs(at(6)).len(), 1);
        assert!(
            g.check(&a, Destination::Agent(b.agent_id()), until).is_ok(),
            "the cut ends"
        );
    }

    #[test]
    fn the_window_slides_and_the_operator_is_not_a_pair() {
        let mut g = FloodGuard::new(FloodPolicy {
            sender: Rate {
                per_minute: 600.0,
                burst: 100.0,
            },
            ..policy()
        });
        let (a, b) = (id("a"), agent("b"));
        for minute in 0..12 {
            assert!(
                g.check(&a, Destination::Agent(&b), at(minute * 180))
                    .is_ok(),
                "one message every 3 minutes stays under 4 per 10 minutes"
            );
        }
        for i in 0..10 {
            assert!(
                g.check(&a, Destination::Agent(&AgentId::operator()), at(i))
                    .is_ok()
            );
        }
    }

    #[test]
    fn restoring_a_pair_lifts_the_cut() {
        let mut g = FloodGuard::new(FloodPolicy {
            pair_max: 1,
            ..policy()
        });
        let (a, b) = (id("a"), agent("b"));
        assert!(g.check(&a, Destination::Agent(&b), at(0)).is_ok());
        assert!(g.check(&a, Destination::Agent(&b), at(1)).is_err());
        let pair = Pair::new(a.namespace().clone(), a.agent_id().clone(), b.clone());
        assert!(g.restore(&pair, at(2)));
        assert!(!g.restore(&pair, at(2)));
        assert!(g.check(&a, Destination::Agent(&b), at(30)).is_ok());
    }
}
