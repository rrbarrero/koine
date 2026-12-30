//! Agents that may be stuck, as their bridges say. Kept in memory: a bridge
//! repeats its report while something waits, so koined knows again shortly
//! after a restart. Commands never reach logs or notifications.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Utc};
use koine_protocol::confirmation::cover;
use koine_protocol::waiting::{FORGET_SECS, MAX_WAITS, Wait, WaitKind, WaitReport};
use koine_protocol::{AgentCard, AgentIdentity, MessageId};
use serde::Serialize;
use tokio::sync::broadcast;

use super::live::LiveCards;
use crate::ports::Clock;

/// How long an agent may be away from its open session: a restart or a lost
/// connection comes back before.
const AWAY: Duration = Duration::seconds(120);
/// Longest tool name.
const MAX_TOOL: usize = 128;

/// One wait of one agent, for the operator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Waiter {
    /// Who may be stuck.
    pub agent: AgentIdentity,
    /// The wait's id.
    pub id: MessageId,
    /// What was noticed.
    pub kind: WaitKind,
    /// Since when.
    pub since: DateTime<Utc>,
    /// The tool called, if that is it.
    pub tool: Option<String>,
    /// Its command, covered.
    pub command: Option<String>,
    /// Messages not read, if that is it.
    pub count: u32,
    /// The operator approved it, and its client asks again.
    pub approved: bool,
    /// Likely a long command: not notified.
    pub quiet: bool,
}

struct Heard {
    waits: Vec<Wait>,
    at: DateTime<Utc>,
}

/// An agent away from its session, which is still open.
struct Away {
    id: MessageId,
    since: DateTime<Utc>,
    announced: bool,
}

#[derive(Default)]
struct State {
    away: HashMap<AgentIdentity, Away>,
    /// Whether koined looked at the sessions since it started.
    looked: bool,
    heard: HashMap<AgentIdentity, Heard>,
    /// What was last shown, to say when it changes.
    shown: Vec<Waiter>,
}

fn new_id() -> MessageId {
    MessageId::parse(uuid::Uuid::new_v4().simple().to_string()).expect("a UUID")
}

/// The agents that may be stuck.
pub struct Waiting {
    live: Arc<LiveCards>,
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
    changes: broadcast::Sender<()>,
}

impl Waiting {
    /// Nobody, until a bridge says so.
    pub fn new(live: Arc<LiveCards>, clock: Arc<dyn Clock>) -> Self {
        Self {
            live,
            clock,
            state: Mutex::default(),
            changes: broadcast::channel(16).0,
        }
    }

    /// A tick when what waits changes.
    pub fn follow(&self) -> broadcast::Receiver<()> {
        self.changes.subscribe()
    }

    /// Replaces what waits for `agent`.
    ///
    /// # Errors
    ///
    /// Says what is wrong with the report.
    pub fn report(&self, agent: &AgentIdentity, report: WaitReport) -> Result<(), String> {
        if report.waits.len() > MAX_WAITS {
            return Err(format!("more than {MAX_WAITS} waits"));
        }
        let mut ids = HashSet::new();
        if !report.waits.iter().all(|w| ids.insert(w.id.clone())) {
            return Err("two waits with the same id".into());
        }
        let bad = |t: &String| t.len() > MAX_TOOL || t.chars().any(char::is_control);
        if report.waits.iter().filter_map(|w| w.tool.as_ref()).any(bad) {
            return Err("not a tool name".into());
        }
        let now = self.clock.now();
        let mut state = self.state.lock().expect("waiting");
        let before: HashSet<MessageId> = state
            .heard
            .remove(agent)
            .map(|h| h.waits)
            .unwrap_or_default()
            .into_iter()
            .filter(|w| w.announced)
            .map(|w| w.id)
            .collect();
        let waits: Vec<Wait> = report
            .waits
            .into_iter()
            .map(|mut w| {
                w.since = w.since.min(now);
                // Whatever the bridge did, no secret of a known shape.
                w.command = w.command.as_deref().map(cover);
                w.announced |= before.contains(&w.id);
                w
            })
            .collect();
        if !waits.is_empty() {
            state.heard.insert(agent.clone(), Heard { waits, at: now });
        }
        self.show(&mut state);
        Ok(())
    }

    /// Forgets the waits of bridges that went silent and notices agents
    /// that went offline.
    pub fn sweep(&self) {
        let now = self.clock.now();
        let mut state = self.state.lock().expect("waiting");
        state
            .heard
            .retain(|_, h| now - h.at < Duration::seconds(FORGET_SECS));
        self.look_for_away(&mut state, now);
        self.show(&mut state);
    }

    /// The agents whose client a launcher has open while their bridge is
    /// gone: it died, or the client never started it, as when it waits for
    /// somebody to trust its folder.
    fn look_for_away(&self, state: &mut State, now: DateTime<Utc>) {
        let cards = self.live.snapshot();
        let mut away: HashMap<(&str, &str, &str), &AgentCard> = HashMap::new();
        for launcher in cards.iter().filter(|c| c.online) {
            for s in launcher.launcher.iter().flat_map(|l| &l.sessions) {
                let of = |c: &&AgentCard| {
                    c.launcher.is_none()
                        && c.namespace == launcher.namespace
                        && c.host == launcher.host
                        && c.kind.as_str() == s.client
                        && c.cwd == s.project
                };
                if cards.iter().filter(of).any(|c| c.online) {
                    continue;
                }
                // Of several that were there, the last.
                if let Some(card) = cards.iter().filter(of).max_by_key(|c| c.since) {
                    away.insert((&launcher.host, &s.client, &s.project), card);
                }
            }
        }
        let away: HashSet<AgentIdentity> = away.values().map(|c| c.identity()).collect();
        state.away.retain(|agent, _| away.contains(agent));
        let first = !std::mem::replace(&mut state.looked, true);
        for agent in away {
            state.away.entry(agent).or_insert_with(|| Away {
                id: new_id(),
                since: now,
                // Told before koined restarted, most likely.
                announced: first,
            });
        }
    }

    fn show(&self, state: &mut State) {
        let now = self.current(state);
        if now != state.shown {
            state.shown = now;
            // No receivers is fine: nobody is looking.
            let _ = self.changes.send(());
        }
    }

    /// The waits of connected agents, oldest first.
    fn current(&self, state: &State) -> Vec<Waiter> {
        let now = self.clock.now();
        let mut all: Vec<Waiter> = state
            .heard
            .iter()
            .filter(|(agent, h)| {
                now - h.at < Duration::seconds(FORGET_SECS)
                    && self.live.get(agent).is_some_and(|c| c.online)
            })
            .flat_map(|(agent, h)| {
                h.waits.iter().map(|w| Waiter {
                    agent: agent.clone(),
                    id: w.id.clone(),
                    kind: w.kind,
                    since: w.since,
                    tool: w.tool.clone(),
                    command: w.command.clone(),
                    count: w.count,
                    approved: w.approved,
                    quiet: w.quiet,
                })
            })
            .collect();
        let gone = state.away.iter().filter(|(_, a)| now - a.since >= AWAY);
        all.extend(gone.map(|(agent, a)| Waiter {
            agent: agent.clone(),
            id: a.id.clone(),
            kind: WaitKind::Stopped,
            since: a.since,
            tool: None,
            command: None,
            count: 0,
            approved: false,
            quiet: false,
        }));
        all.sort_by(|a, b| (a.since, &a.id).cmp(&(b.since, &b.id)));
        all
    }

    /// What waits now, oldest first.
    pub fn list(&self) -> Vec<Waiter> {
        self.current(&self.state.lock().expect("waiting"))
    }

    /// The ids of what waits now, and those of them nobody was notified
    /// of: they count as notified from here on, also if the agent goes and
    /// comes back.
    pub fn announce(&self) -> (HashSet<MessageId>, Vec<MessageId>) {
        let mut state = self.state.lock().expect("waiting");
        let now: HashSet<MessageId> = self
            .current(&state)
            .into_iter()
            .filter(|w| !w.quiet)
            .map(|w| w.id)
            .collect();
        let mut new = Vec::new();
        for wait in state.heard.values_mut().flat_map(|h| &mut h.waits) {
            if !wait.announced && now.contains(&wait.id) {
                wait.announced = true;
                new.push(wait.id.clone());
            }
        }
        for away in state.away.values_mut() {
            if !away.announced && now.contains(&away.id) {
                away.announced = true;
                new.push(away.id.clone());
            }
        }
        (now, new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::live::CardChange;
    use crate::testing::FakeClock;

    struct Bench {
        waiting: Waiting,
        live: Arc<LiveCards>,
        clock: Arc<FakeClock>,
    }

    fn ann() -> AgentIdentity {
        AgentIdentity::parse("ns:ann").unwrap()
    }

    fn bench() -> Bench {
        let live = Arc::new(LiveCards::default());
        let clock = Arc::new(FakeClock::new());
        let b = Bench {
            waiting: Waiting::new(live.clone(), clock.clone()),
            live,
            clock,
        };
        b.online(true);
        b
    }

    impl Bench {
        fn online(&self, online: bool) {
            let card = serde_json::from_value(serde_json::json!({
                "id": "ann", "namespace": "ns", "kind": "antigravity", "host": "h",
                "cwd": "/w", "online": online, "since": "2026-01-01T00:00:00Z"
            }))
            .unwrap();
            self.live.apply(CardChange::Updated(Box::new(card)));
        }

        fn wait(&self, id: &str) -> Wait {
            Wait {
                id: MessageId::parse(id).unwrap(),
                kind: WaitKind::Terminal,
                since: self.clock.now(),
                tool: Some("run_command".into()),
                command: Some("deploy --password hunter2".into()),
                count: 0,
                approved: false,
                quiet: false,
                announced: false,
            }
        }

        fn say(&self, waits: &[Wait]) {
            let waits = waits.to_vec();
            self.waiting.report(&ann(), WaitReport { waits }).unwrap();
        }

        fn news(&self) -> Vec<String> {
            let (_, new) = self.waiting.announce();
            new.iter().map(ToString::to_string).collect()
        }
    }

    #[test]
    fn a_wait_shows_until_the_bridge_says_it_ended() {
        let b = bench();
        let mut ticks = b.waiting.follow();
        b.say(&[b.wait("w1")]);
        assert!(ticks.try_recv().is_ok());
        let list = b.waiting.list();
        assert_eq!(list.len(), 1);
        assert!(!list[0].command.as_ref().unwrap().contains("hunter2"));
        b.say(&[b.wait("w1")]);
        assert!(ticks.try_recv().is_err(), "a repeat changes nothing");
        b.say(&[]);
        assert!(ticks.try_recv().is_ok());
        assert!(b.waiting.list().is_empty());
    }

    #[test]
    fn a_silent_bridge_and_an_offline_agent_do_not_wait() {
        let b = bench();
        b.say(&[b.wait("w1")]);
        let mut ticks = b.waiting.follow();
        b.online(false);
        b.waiting.sweep();
        assert!(ticks.try_recv().is_ok());
        assert!(b.waiting.list().is_empty());
        b.online(true);
        b.waiting.sweep();
        assert_eq!(b.waiting.list().len(), 1);
        b.clock.advance(Duration::seconds(FORGET_SECS));
        assert!(b.waiting.list().is_empty());
        b.waiting.sweep();
        assert!(b.waiting.state.lock().unwrap().heard.is_empty());
    }

    #[test]
    fn each_wait_is_news_once() {
        let b = bench();
        b.say(&[b.wait("w1")]);
        assert_eq!(b.news(), ["w1"]);
        assert!(b.news().is_empty());
        b.say(&[b.wait("w1"), b.wait("w2")]);
        assert_eq!(b.news(), ["w2"]);
        // A connection that drops and returns.
        b.online(false);
        assert!(b.news().is_empty());
        b.online(true);
        assert!(b.news().is_empty());
        // koined restarted: the bridge says it had told.
        let again = bench();
        let mut told = again.wait("w1");
        told.announced = true;
        again.say(&[told]);
        assert!(again.news().is_empty());
        assert_eq!(again.waiting.list().len(), 1);
    }

    #[test]
    fn a_quiet_wait_is_shown_and_notified_only_when_it_stops_being_quiet() {
        let b = bench();
        let mut wait = b.wait("w1");
        wait.quiet = true;
        b.say(&[wait.clone()]);
        assert!(b.news().is_empty());
        assert_eq!(b.waiting.list().len(), 1);
        wait.quiet = false;
        b.say(&[wait]);
        assert_eq!(b.news(), ["w1"]);
    }

    #[test]
    fn an_open_session_without_koine_is_told_once() {
        let b = bench();
        let launcher = |online: bool| {
            let card = serde_json::from_value(serde_json::json!({
                "id": "h-launcher", "namespace": "ns", "kind": "launcher", "host": "h",
                "cwd": "", "online": online, "since": "2026-01-01T00:00:00Z",
                "launcher": {"terminal": "control", "sessions": [{
                    "name": "koine-antigravity-w-0a1b2c", "client": "antigravity",
                    "project": "/w", "started_at": "2026-01-01T00:00:00Z"
                }]}
            }));
            b.live.apply(CardChange::Updated(Box::new(card.unwrap())));
        };
        launcher(true);
        let after = |seconds: i64| {
            b.clock.advance(Duration::seconds(seconds));
            b.waiting.sweep();
            b.waiting.list()
        };
        assert!(after(0).is_empty(), "koine is there");
        b.online(false);
        assert!(after(0).is_empty() && after(119).is_empty(), "a restart");
        let list = after(1);
        assert_eq!((list.len(), list[0].kind), (1, WaitKind::Stopped));
        assert_eq!(b.news().len(), 1);
        assert!(after(600).len() == 1 && b.news().is_empty(), "told once");
        // With its session closed, or koine back, it is over.
        launcher(false);
        assert!(after(30).is_empty());
        launcher(true);
        assert_eq!(after(0).len() + after(120).len(), 1);
        b.online(true);
        assert!(after(30).is_empty());
    }

    #[test]
    fn a_report_out_of_bounds_is_refused() {
        let b = bench();
        let refused = |waits: Vec<Wait>| b.waiting.report(&ann(), WaitReport { waits }).is_err();
        assert!(refused(vec![b.wait("w1"), b.wait("w1")]));
        assert!(refused(
            (0..=MAX_WAITS).map(|i| b.wait(&format!("w{i}"))).collect()
        ));
        let mut odd = b.wait("w1");
        odd.tool = Some("a\nb".into());
        assert!(refused(vec![odd]));
    }
}
