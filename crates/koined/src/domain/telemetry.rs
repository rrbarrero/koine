//! Operational events kept by koined: those bridges report about
//! themselves and those koined sees on the broker. Never message content.

use chrono::{DateTime, Utc};
use koine_protocol::telemetry::Event;
use koine_protocol::{AgentId, AgentIdentity};
use serde_json::{Map, Value};

/// Who reported an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The agent's bridge, about itself.
    Bridge,
    /// koined, from the broker's authorization checks.
    Broker,
}

impl Source {
    /// Stored name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bridge => "bridge",
            Self::Broker => "broker",
        }
    }

    /// Parses a stored name.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "bridge" => Some(Self::Bridge),
            "broker" => Some(Self::Broker),
            _ => None,
        }
    }
}

/// Type of the event koined records when a bridge reports lost events.
pub const LOST: &str = "lost";
/// Type of the broker's publish events.
pub const PUBLISH: &str = "publish";

/// Every event type that can be stored, for query filters.
pub const KINDS: &[&str] = &[
    "delivery", "turn", "start", "stop", "quota", "approval", "pause", "override", LOST, PUBLISH,
];

/// One stored event.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredEvent {
    /// Row id (0 before storing).
    pub id: i64,
    /// When it happened, by the reporter's clock.
    pub at: DateTime<Utc>,
    /// When koined received it.
    pub received_at: DateTime<Utc>,
    /// The agent it is about.
    pub agent: AgentIdentity,
    /// Who reported it.
    pub source: Source,
    /// Event type (`delivery`, `publish`...).
    pub kind: String,
    /// The event's other fields.
    pub data: Value,
}

impl StoredEvent {
    /// A bridge's event about `agent`.
    pub fn from_bridge(agent: &AgentIdentity, event: &Event, received_at: DateTime<Utc>) -> Self {
        let mut data = match serde_json::to_value(event) {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        };
        data.remove("type");
        data.remove("at");
        Self {
            id: 0,
            at: event.at(),
            received_at,
            agent: agent.clone(),
            source: Source::Bridge,
            kind: event.kind().to_owned(),
            data: Value::Object(data),
        }
    }

    /// `count` events `agent`'s bridge could not send.
    pub fn lost(agent: &AgentIdentity, count: u64, now: DateTime<Utc>) -> Self {
        Self {
            id: 0,
            at: now,
            received_at: now,
            agent: agent.clone(),
            source: Source::Bridge,
            kind: LOST.to_owned(),
            data: serde_json::json!({ "count": count }),
        }
    }

    /// A publish the broker asked koined to authorize.
    pub fn publish(publish: &Publish) -> Self {
        let to = match &publish.to {
            Recipient::Agent(id) => serde_json::json!({ "agent": id.as_str() }),
            Recipient::Broadcast => Value::String("broadcast".into()),
        };
        Self {
            id: 0,
            at: publish.at,
            received_at: publish.at,
            agent: publish.from.clone(),
            source: Source::Broker,
            kind: PUBLISH.to_owned(),
            data: serde_json::json!({ "to": to, "allowed": publish.allowed }),
        }
    }
}

/// Where a publish went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recipient {
    /// One agent's inbox (a group message is one publish per member).
    Agent(AgentId),
    /// The namespace's broadcast topic.
    Broadcast,
}

/// A publish to an inbox or the broadcast topic, as the broker's
/// authorization check sees it: no payload, so no size or content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Publish {
    /// When it was checked.
    pub at: DateTime<Utc>,
    /// Sender.
    pub from: AgentIdentity,
    /// Destination in the sender's namespace.
    pub to: Recipient,
    /// Whether koined allowed it (the storm guard may refuse it).
    pub allowed: bool,
}

/// Filters of an event query.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EventQuery {
    /// Only this agent.
    pub agent: Option<AgentIdentity>,
    /// Only this type.
    pub kind: Option<String>,
    /// Only events at or after.
    pub since: Option<DateTime<Utc>>,
    /// Only events before.
    pub until: Option<DateTime<Utc>>,
    /// Only events with a smaller id (paging, newest first).
    pub before_id: Option<i64>,
    /// Most events returned.
    pub limit: u32,
}

/// Most events one export returns.
pub const MAX_EXPORT: usize = 50_000;

/// Failed deliveries, by class.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct Failures {
    /// Worth retrying: network, 5xx, 408, 429, no session yet.
    pub transient: u64,
    /// The destination is broken (most 4xx).
    pub permanent: u64,
    /// The message alone was refused (413).
    pub rejected: u64,
    /// The client did not answer in time.
    pub timeout: u64,
}

impl Failures {
    /// All of them.
    pub fn total(&self) -> u64 {
        self.transient + self.permanent + self.rejected + self.timeout
    }
}

/// What a set of agents did in a time window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct Counters {
    /// Messages they published that the broker let through (a group
    /// message counts once per member it went to).
    pub sent: u64,
    /// Messages published to them.
    pub received: u64,
    /// Messages their bridges pushed into the client.
    pub delivered: u64,
    /// Pushes that failed, by class.
    pub failed: Failures,
    /// Messages that waited because the turn limit was reached.
    pub turns_refused: u64,
    /// Times a quota window fell below its reserve.
    pub quota_pauses: u64,
    /// Events their bridges could not send to koined.
    pub lost: u64,
}

impl Counters {
    /// Adds `other` to these.
    pub fn add(&mut self, other: &Self) {
        self.sent += other.sent;
        self.received += other.received;
        self.delivered += other.delivered;
        self.failed.transient += other.failed.transient;
        self.failed.permanent += other.failed.permanent;
        self.failed.rejected += other.failed.rejected;
        self.failed.timeout += other.failed.timeout;
        self.turns_refused += other.turns_refused;
        self.quota_pauses += other.quota_pauses;
        self.lost += other.lost;
    }
}

/// Counters of agents grouped under one name (a host or a group).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rollup<K> {
    /// The host or group.
    pub key: K,
    /// Agents in it.
    pub agents: usize,
    /// Their counters added up.
    pub counters: Counters,
}

/// Adds up `per_agent` under each key `keys_of` gives an agent (none, one,
/// or several: an agent may be in several groups). `members` are agents
/// known to belong to each key even without events, so the agent count is
/// right. Sorted by key.
pub fn roll_up<K: Ord + Clone>(
    per_agent: &std::collections::HashMap<AgentIdentity, Counters>,
    members: &[(AgentIdentity, Vec<K>)],
) -> Vec<Rollup<K>> {
    let mut out: std::collections::BTreeMap<K, Rollup<K>> = std::collections::BTreeMap::new();
    for (agent, keys) in members {
        let counters = per_agent.get(agent).copied().unwrap_or_default();
        for key in keys {
            let entry = out.entry(key.clone()).or_insert_with(|| Rollup {
                key: key.clone(),
                agents: 0,
                counters: Counters::default(),
            });
            entry.agents += 1;
            entry.counters.add(&counters);
        }
    }
    out.into_values().collect()
}
