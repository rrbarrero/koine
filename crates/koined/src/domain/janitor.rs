//! When a retained card may be forgotten. The age of an absence is counted
//! from the janitor's own observations, never from the card's `since`.
//!
//! - Any probe answer protects the card and resets its observation.
//! - An `online: false` card is forgotten after the TTL.
//! - An `online: true` card (its bridge may have died before its last will
//!   fired) also needs at least two failed probes in distinct passes.
//! - A card that changed (new `since` or `online`) starts a new observation.

use chrono::{DateTime, Duration, Utc};
use koine_protocol::{AgentCard, AgentIdentity};

/// Minimum failed probes before an `online: true` card is forgotten.
pub const MIN_FAILED_PROBES_ONLINE: u32 = 2;

/// What the janitor knows about one absent agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    /// The agent.
    pub identity: AgentIdentity,
    /// `since` of the card being observed.
    pub card_since: DateTime<Utc>,
    /// `online` of the card being observed.
    pub card_online: bool,
    /// First pass in which nobody answered.
    pub first_absent: DateTime<Utc>,
    /// Passes in which nobody answered.
    pub failed_probes: u32,
    /// Last pass that looked at it.
    pub last_checked: DateTime<Utc>,
}

/// Outcome of one pass for one card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// The agent answered: forget any observation.
    Reset,
    /// Keep watching.
    Keep(Observation),
    /// Old enough to forget, after a last check.
    Forget(Observation),
}

/// Decides what to do with `card` given the previous observation and
/// whether its owner answered a probe in this pass.
pub fn observe(
    previous: Option<&Observation>,
    card: &AgentCard,
    answered: bool,
    now: DateTime<Utc>,
    ttl: Duration,
) -> Step {
    if answered {
        return Step::Reset;
    }
    let same_card =
        previous.is_some_and(|p| p.card_since == card.since && p.card_online == card.online);
    let mut obs = match previous {
        Some(p) if same_card => p.clone(),
        _ => Observation {
            identity: card.identity(),
            card_since: card.since,
            card_online: card.online,
            first_absent: now,
            failed_probes: 0,
            last_checked: now,
        },
    };
    obs.failed_probes += 1;
    obs.last_checked = now;
    let old_enough = now - obs.first_absent >= ttl;
    let enough_probes = !card.online || obs.failed_probes >= MIN_FAILED_PROBES_ONLINE;
    if old_enough && enough_probes {
        Step::Forget(obs)
    } else {
        Step::Keep(obs)
    }
}

#[cfg(test)]
mod tests {
    use koine_protocol::{AgentId, AgentKind, Namespace};

    use super::*;

    fn card(online: bool, since_secs: i64) -> AgentCard {
        AgentCard {
            id: AgentId::parse("a").unwrap(),
            alias: None,
            namespace: Namespace::parse("ns").unwrap(),
            kind: AgentKind::Generic,
            host: "h".into(),
            cwd: "/".into(),
            description: String::new(),
            online,
            since: DateTime::UNIX_EPOCH + Duration::seconds(since_secs),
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

    fn at(hours: i64) -> DateTime<Utc> {
        DateTime::UNIX_EPOCH + Duration::days(100) + Duration::hours(hours)
    }

    const TTL: Duration = Duration::hours(10);

    fn run(card: &AgentCard, passes: &[(i64, bool)]) -> Step {
        let mut prev: Option<Observation> = None;
        let mut last = Step::Reset;
        for &(hour, answered) in passes {
            last = observe(prev.as_ref(), card, answered, at(hour), TTL);
            prev = match &last {
                Step::Reset => None,
                Step::Keep(o) | Step::Forget(o) => Some(o.clone()),
            };
        }
        last
    }

    #[test]
    fn offline_card_is_forgotten_after_the_ttl_counted_by_the_janitor() {
        // The card's `since` is ancient; that does not count.
        let c = card(false, 0);
        assert!(matches!(run(&c, &[(0, false)]), Step::Keep(_)));
        assert!(matches!(run(&c, &[(0, false), (9, false)]), Step::Keep(_)));
        assert!(matches!(
            run(&c, &[(0, false), (10, false)]),
            Step::Forget(_)
        ));
    }

    #[test]
    fn online_card_needs_two_failed_probes_and_the_ttl() {
        let c = card(true, 0);
        // A single pass, even long after, is not enough.
        assert!(matches!(run(&c, &[(0, false)]), Step::Keep(_)));
        assert!(matches!(run(&c, &[(0, false), (5, false)]), Step::Keep(_)));
        assert!(matches!(
            run(&c, &[(0, false), (10, false)]),
            Step::Forget(_)
        ));
    }

    #[test]
    fn an_answer_resets_the_observation() {
        let c = card(true, 0);
        assert_eq!(run(&c, &[(0, false), (5, true)]), Step::Reset);
        // After the reset, the TTL starts again.
        assert!(matches!(
            run(&c, &[(0, false), (5, true), (11, false), (12, false)]),
            Step::Keep(_)
        ));
    }

    #[test]
    fn a_changed_card_starts_a_new_observation() {
        let old = card(true, 0);
        let first = observe(None, &old, false, at(0), TTL);
        let Step::Keep(obs) = first else { panic!() };
        let reconnected = card(true, 3600);
        let Step::Keep(fresh) = observe(Some(&obs), &reconnected, false, at(20), TTL) else {
            panic!("a new card must not be forgotten right away")
        };
        assert_eq!((fresh.first_absent, fresh.failed_probes), (at(20), 1));
    }
}
