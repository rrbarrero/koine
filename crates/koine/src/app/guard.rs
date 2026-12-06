//! Storm guards of the bridge. The control plane drops excess traffic
//! silently; these limits fail first and tell the model why, and keep a
//! burst of messages from starting a model turn each.

use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};

use chrono::{DateTime, Duration, Utc};
use koine_protocol::AgentId;

/// Below the control plane's 30 per minute, so the bridge refuses first.
pub const DEFAULT_SENDS_PER_MIN: u32 = 20;
/// Turns started for incoming messages per hour, when nobody configures it.
pub const DEFAULT_TURNS_PER_HOUR: u32 = 30;
/// Messages to one agent within [`PAIR_WINDOW`]; below the control plane's 20.
const PAIR_MAX: usize = 15;
const PAIR_WINDOW: Duration = Duration::minutes(10);
/// The same text to the same recipient within this window is refused.
const DUPLICATE_WINDOW: Duration = Duration::seconds(60);
/// Turns that may start back to back before the hourly rate applies: a
/// third of the hourly budget, at least 10.
const TURN_BURST_MIN: f64 = 10.0;

/// A token bucket; time is passed in.
#[derive(Debug, Clone)]
struct Bucket {
    per_sec: f64,
    burst: f64,
    tokens: f64,
    at: Option<DateTime<Utc>>,
}

impl Bucket {
    fn new(per_sec: f64, burst: f64) -> Self {
        Self {
            per_sec,
            burst,
            tokens: burst,
            at: None,
        }
    }

    fn refill(&mut self, now: DateTime<Utc>) {
        if let Some(at) = self.at {
            let secs = (now - at).num_milliseconds().max(0) as f64 / 1000.0;
            self.tokens = (self.tokens + secs * self.per_sec).min(self.burst);
        }
        self.at = Some(now);
    }

    /// Seconds until `n` tokens are available.
    fn wait(&self, n: f64) -> u64 {
        ((n - self.tokens) / self.per_sec).ceil().max(1.0) as u64
    }

    /// Takes `n` tokens, or none: `Err(retry_after_secs)`.
    fn take(&mut self, n: f64, now: DateTime<Utc>) -> Result<(), u64> {
        self.refill(now);
        if n > self.burst {
            return Err(self.wait(self.burst).max(1));
        }
        if self.tokens < n {
            return Err(self.wait(n));
        }
        self.tokens -= n;
        Ok(())
    }
}

/// Where an outgoing message goes, for the guard.
#[derive(Debug, Clone, Copy)]
pub enum Outgoing<'a> {
    /// A direct message or reply to one agent.
    Agent(&'a AgentId),
    /// One copy per member of a working group.
    Group {
        /// Name of the group, for duplicate detection.
        name: &'a str,
        /// Members that get a copy.
        recipients: &'a [AgentId],
    },
    /// The namespace broadcast, reaching about `recipients` agents.
    Broadcast {
        /// Agents it reaches.
        recipients: usize,
    },
}

/// Limits on what this bridge sends.
#[derive(Debug)]
pub struct OutboundGuard {
    minute: Bucket,
    pairs: HashMap<AgentId, VecDeque<DateTime<Utc>>>,
    recent: VecDeque<(u64, DateTime<Utc>)>,
}

impl OutboundGuard {
    /// Guard allowing `per_minute` messages per minute, each copy counted.
    pub fn new(per_minute: u32) -> Self {
        let per_minute = f64::from(per_minute.max(1));
        Self {
            minute: Bucket::new(per_minute / 60.0, per_minute),
            pairs: HashMap::new(),
            recent: VecDeque::new(),
        }
    }

    /// Admits one outgoing message or explains why not. A refusal consumes
    /// nothing. Messages to the operator only count toward the rate.
    pub fn admit(
        &mut self,
        to: Outgoing<'_>,
        text: &str,
        now: DateTime<Utc>,
    ) -> Result<(), String> {
        let key = {
            let mut h = DefaultHasher::new();
            match to {
                Outgoing::Agent(id) => ("agent", id.as_str()).hash(&mut h),
                Outgoing::Group { name, .. } => ("group", name).hash(&mut h),
                Outgoing::Broadcast { .. } => ("broadcast", "").hash(&mut h),
            }
            text.trim().hash(&mut h);
            h.finish()
        };
        while self
            .recent
            .front()
            .is_some_and(|&(_, at)| now - at >= DUPLICATE_WINDOW)
        {
            self.recent.pop_front();
        }
        if self.recent.iter().any(|&(k, _)| k == key) {
            return Err(format!(
                "not sent: the same text went to the same recipient less than {}s ago. \
                 Do not repeat messages; if you are in a loop with another agent, stop and tell the user.",
                DUPLICATE_WINDOW.num_seconds()
            ));
        }
        let peers: Vec<&AgentId> = match to {
            Outgoing::Agent(id) => vec![id],
            Outgoing::Group { recipients, .. } => recipients.iter().collect(),
            Outgoing::Broadcast { .. } => Vec::new(),
        };
        for peer in peers.iter().filter(|p| !p.is_operator()) {
            let sent = self.pairs.entry((*peer).clone()).or_default();
            while sent.front().is_some_and(|&at| now - at >= PAIR_WINDOW) {
                sent.pop_front();
            }
            if sent.len() >= PAIR_MAX {
                return Err(format!(
                    "not sent: already {PAIR_MAX} messages to {peer} in the last {} minutes. \
                     This looks like a loop: stop messaging {peer} and tell the user.",
                    PAIR_WINDOW.num_minutes()
                ));
            }
        }
        let cost = match to {
            Outgoing::Agent(_) => 1,
            Outgoing::Group { recipients, .. } => recipients.len(),
            Outgoing::Broadcast { recipients } => recipients,
        }
        .max(1);
        if let Err(retry) = self.minute.take(cost as f64, now) {
            return Err(format!(
                "not sent: sending too fast (limit {:.0} messages per minute, this one counts {cost}). \
                 Retry in {retry}s; if you are in a loop with another agent, stop and tell the user.",
                self.minute.burst
            ));
        }
        for peer in peers.iter().filter(|p| !p.is_operator()) {
            self.pairs
                .entry((*peer).clone())
                .or_default()
                .push_back(now);
        }
        self.pairs.retain(|_, sent| !sent.is_empty());
        self.recent.push_back((key, now));
        Ok(())
    }
}

/// Limits how many model turns incoming messages may start.
#[derive(Debug, Clone)]
pub struct TurnBudget {
    bucket: Bucket,
}

impl TurnBudget {
    /// Budget of `per_hour` turns, with a short burst.
    pub fn new(per_hour: u32) -> Self {
        let per_hour = f64::from(per_hour.max(1));
        Self {
            bucket: Bucket::new(
                per_hour / 3600.0,
                (per_hour / 3.0).max(TURN_BURST_MIN).min(per_hour),
            ),
        }
    }

    /// Takes one turn, or `Err(retry_after_secs)`.
    pub fn take(&mut self, now: DateTime<Utc>) -> Result<(), u64> {
        self.bucket.take(1.0, now)
    }

    /// Returns a turn taken for a push that did not start a model turn, so a
    /// failing delivery cannot drain the budget and stall the retries.
    pub fn refund(&mut self, now: DateTime<Utc>) {
        self.bucket.refill(now);
        self.bucket.tokens = (self.bucket.tokens + 1.0).min(self.bucket.burst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: i64) -> DateTime<Utc> {
        DateTime::UNIX_EPOCH + Duration::seconds(secs)
    }

    fn id(s: &str) -> AgentId {
        AgentId::parse(s).unwrap()
    }

    #[test]
    fn a_repeated_text_to_the_same_recipient_is_refused_for_a_minute() {
        let mut g = OutboundGuard::new(100);
        let b = id("b");
        assert!(g.admit(Outgoing::Agent(&b), "ok", at(0)).is_ok());
        assert!(g.admit(Outgoing::Agent(&b), " ok ", at(1)).is_err());
        assert!(g.admit(Outgoing::Agent(&id("c")), "ok", at(1)).is_ok());
        assert!(g.admit(Outgoing::Agent(&b), "ok", at(61)).is_ok());
    }

    #[test]
    fn the_rate_counts_every_copy_and_refusals_cost_nothing() {
        let mut g = OutboundGuard::new(3);
        let members = [id("a"), id("b"), id("c"), id("d")];
        let group = Outgoing::Group {
            name: "g",
            recipients: &members,
        };
        let err = g.admit(group, "hi", at(0)).unwrap_err();
        assert!(err.contains("counts 4"), "{err}");
        let three = Outgoing::Group {
            name: "g",
            recipients: &members[..3],
        };
        assert!(g.admit(three, "hi", at(0)).is_ok());
        let err = g.admit(Outgoing::Agent(&id("e")), "x", at(0)).unwrap_err();
        assert!(err.contains("Retry in 20s"), "{err}");
        assert!(g.admit(Outgoing::Agent(&id("e")), "x", at(20)).is_ok());
    }

    #[test]
    fn too_many_messages_to_one_peer_look_like_a_loop() {
        let mut g = OutboundGuard::new(1000);
        let b = id("b");
        for i in 0..15 {
            assert!(
                g.admit(Outgoing::Agent(&b), &format!("m{i}"), at(i))
                    .is_ok()
            );
        }
        let err = g.admit(Outgoing::Agent(&b), "m15", at(15)).unwrap_err();
        assert!(err.contains("loop"), "{err}");
        assert!(g.admit(Outgoing::Agent(&id("c")), "m15", at(15)).is_ok());
        for i in 0..30 {
            assert!(
                g.admit(
                    Outgoing::Agent(&AgentId::operator()),
                    &format!("r{i}"),
                    at(20 + i)
                )
                .is_ok(),
                "replies to the operator are not a pair"
            );
        }
        assert!(
            g.admit(Outgoing::Agent(&b), "later", at(600)).is_ok(),
            "the window slides"
        );
    }

    #[test]
    fn the_turn_budget_allows_a_burst_then_the_hourly_rate() {
        let mut t = TurnBudget::new(36);
        for _ in 0..12 {
            assert!(t.take(at(0)).is_ok());
        }
        assert_eq!(t.take(at(0)), Err(100), "one turn every 100 s");
        assert!(t.take(at(100)).is_ok());
        let mut low = TurnBudget::new(30);
        assert!(
            (0..10).all(|_| low.take(at(0)).is_ok()),
            "at least 10 back to back"
        );
        assert!(low.take(at(0)).is_err());
    }

    #[test]
    fn a_failed_push_returns_the_turn_it_took() {
        let mut t = TurnBudget::new(30);
        for _ in 0..10 {
            assert!(t.take(at(0)).is_ok());
        }
        assert!(t.take(at(0)).is_err(), "burst exhausted");
        t.refund(at(0));
        assert!(t.take(at(0)).is_ok(), "the failed attempt did not count");
    }
}
