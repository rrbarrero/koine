//! Agents that may be stuck, as their bridges say. Kept in memory: a bridge
//! repeats its report while something waits, so koined knows again shortly
//! after a restart. The sessions where koine stopped have nobody to repeat
//! them, so those are stored. Commands never reach logs or notifications.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Utc};
use koine_protocol::confirmation::cover;
use koine_protocol::waiting::{FORGET_SECS, MAX_WAITS, Wait, WaitKind, WaitReport};
use koine_protocol::{AgentCard, AgentIdentity, MessageId, Namespace};
use serde::Serialize;
use tokio::sync::broadcast;

use super::live::LiveCards;
use crate::ports::{Clock, StoreError, WaitStore};

/// How long an agent may be away from its open session: a restart or a lost
/// connection comes back before.
const AWAY: Duration = Duration::seconds(120);
/// Clients that stop their bridge by themselves when a session is idle, with
/// its window open: OpenCode 2 after an hour. It comes back when somebody
/// uses the session, so nobody waits and there is nothing to do. One that
/// really died looks the same from here, and is not told either.
const STOP_WHEN_IDLE: [&str; 1] = ["opencode"];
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
    /// The operator put its notice away, on every device.
    pub hidden: bool,
    /// The open session, if koine stopped in it: its launcher, name and
    /// host. The agent's card may be gone.
    pub session: Option<OpenSession>,
}

/// A session a launcher has open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpenSession {
    /// The launcher.
    pub launcher: AgentIdentity,
    /// The session's name.
    pub name: String,
    /// The host.
    pub host: String,
}

struct Heard {
    waits: Vec<Wait>,
    at: DateTime<Utc>,
}

/// A client in a project of a host.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Place {
    /// Its namespace.
    pub namespace: Namespace,
    /// The host.
    pub host: String,
    /// The client, as its bridge's kind.
    pub client: String,
    /// The project's directory.
    pub project: String,
}

impl Place {
    /// Whether its client may stop the bridge with nothing wrong.
    fn may_idle(&self) -> bool {
        STOP_WHEN_IDLE.contains(&self.client.as_str())
    }

    fn of(card: &AgentCard) -> Self {
        Self {
            namespace: card.namespace.clone(),
            host: card.host.clone(),
            client: card.kind.as_str().to_owned(),
            project: card.cwd.clone(),
        }
    }
}

/// An open session where koine stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stopped {
    /// Whose bridge it was.
    pub agent: AgentIdentity,
    /// The wait's id.
    pub id: MessageId,
    /// Since when.
    pub since: DateTime<Utc>,
    /// Whether the operator was notified.
    pub announced: bool,
    /// The session.
    pub place: Place,
}

/// An agent away from its session, which is still open.
struct Away {
    stopped: Stopped,
    /// Since when its launcher is away too, if it is.
    unseen: Option<DateTime<Utc>>,
    /// How many times it was looked for. What an earlier koined kept is
    /// not believed at the first look: the cards may still be arriving.
    looks: u32,
}

impl Away {
    fn shows(&self, now: DateTime<Utc>) -> bool {
        self.looks >= 2
            && now - self.stopped.since >= AWAY
            && self.unseen.is_none_or(|at| now - at < AWAY)
    }
}

/// A wait whose notification was taken off the phone because its agent, or
/// the launcher of its session, went away: as good as never told.
struct Withdrawn {
    agent: AgentIdentity,
    /// koine stopped in the session: its agent is away by nature.
    stopped: bool,
    /// Since when it waits again.
    back: Option<DateTime<Utc>>,
    /// Since when its agent is connected.
    online: Option<DateTime<Utc>>,
}

#[derive(Default)]
struct State {
    /// What the phone has: whose it is, and whether koine stopped.
    phone: HashMap<MessageId, (AgentIdentity, bool)>,
    withdrawn: HashMap<MessageId, Withdrawn>,
    /// The withdrawn ones as stored.
    kept_withdrawn: Vec<(MessageId, AgentIdentity, bool)>,
    away: HashMap<AgentIdentity, Away>,
    /// Who was last in each open session.
    known: HashMap<Place, AgentIdentity>,
    /// Notifications the phone may still have and should not.
    taken_back: HashSet<MessageId>,
    /// The notices put away.
    hidden: HashSet<MessageId>,
    /// The stopped sessions as stored.
    kept: Vec<Stopped>,
    heard: HashMap<AgentIdentity, Heard>,
    /// What was last shown, to say when it changes.
    shown: Vec<Waiter>,
}

/// The sessions of the launchers that are connected.
fn open_sessions(cards: &[AgentCard]) -> HashMap<Place, OpenSession> {
    let mut all = HashMap::new();
    for card in cards.iter().filter(|c| c.online) {
        for s in card.launcher.iter().flat_map(|l| &l.sessions) {
            let place = Place {
                namespace: card.namespace.clone(),
                host: card.host.clone(),
                client: s.client.clone(),
                project: s.project.clone(),
            };
            let session = OpenSession {
                launcher: card.identity(),
                name: s.name.clone(),
                host: card.host.clone(),
            };
            all.insert(place, session);
        }
    }
    all
}

impl Withdrawn {
    /// Whether it is back for good, and not for a moment.
    fn due(&self, now: DateTime<Utc>) -> bool {
        self.back.is_some_and(|at| now - at >= AWAY)
    }
}

fn new_id() -> MessageId {
    MessageId::parse(uuid::Uuid::new_v4().simple().to_string()).expect("a UUID")
}

/// The agents that may be stuck.
pub struct Waiting {
    live: Arc<LiveCards>,
    clock: Arc<dyn Clock>,
    store: Option<Arc<dyn WaitStore>>,
    state: Mutex<State>,
    changes: broadcast::Sender<()>,
}

impl Waiting {
    /// Nobody, until a bridge says so.
    pub fn new(live: Arc<LiveCards>, clock: Arc<dyn Clock>) -> Self {
        Self {
            live,
            clock,
            store: None,
            state: Mutex::default(),
            changes: broadcast::channel(16).0,
        }
    }

    /// Goes on with the stopped sessions in `store`, and keeps them there.
    #[must_use]
    pub fn with_store(mut self, store: Arc<dyn WaitStore>) -> Self {
        match store.stopped() {
            Ok(kept) => {
                // As it is stored: what goes from here goes from there too.
                self.state
                    .get_mut()
                    .expect("waiting")
                    .kept
                    .clone_from(&kept);
                // Told by an earlier koined that took it for a stop.
                let (idle, kept): (Vec<_>, Vec<_>) =
                    kept.into_iter().partition(|s| s.place.may_idle());
                let told = idle.into_iter().filter(|s| s.announced).map(|s| s.id);
                self.state.get_mut().expect("waiting").taken_back = told.collect();
                let away = kept.into_iter().map(|stopped| {
                    let away = Away {
                        stopped,
                        unseen: None,
                        looks: 0,
                    };
                    (away.stopped.agent.clone(), away)
                });
                self.state.get_mut().expect("waiting").away = away.collect();
            }
            Err(e) => tracing::warn!("could not read the stopped sessions: {e}"),
        }
        match store.withdrawn_waits() {
            Ok(gone) => {
                let withdrawn = gone.into_iter().map(|(id, agent, stopped)| {
                    let withdrawn = Withdrawn {
                        agent,
                        stopped,
                        back: None,
                        online: None,
                    };
                    (id, withdrawn)
                });
                self.state.get_mut().expect("waiting").withdrawn = withdrawn.collect();
            }
            Err(e) => tracing::warn!("could not read the withdrawn notices: {e}"),
        }
        match store.hidden_waits() {
            Ok(hidden) => {
                self.state.get_mut().expect("waiting").hidden = hidden.into_iter().collect();
            }
            Err(e) => tracing::warn!("could not read the notices put away: {e}"),
        }
        self.store = Some(store);
        self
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
        self.look_for_back(&mut state, now);
        self.show(&mut state);
    }

    /// Follows the withdrawn waits: those that are there again for good are
    /// told again, and those that ended are forgotten.
    fn look_for_back(&self, state: &mut State, now: DateTime<Utc>) {
        if state.withdrawn.is_empty() {
            return;
        }
        let waits: HashSet<MessageId> = self.current(state).into_iter().map(|w| w.id).collect();
        let State {
            withdrawn,
            hidden,
            away,
            ..
        } = &mut *state;
        withdrawn.retain(|id, w| {
            if waits.contains(id) {
                w.back.get_or_insert(now);
            } else {
                w.back = None;
            }
            if self.live.get(&w.agent).is_some_and(|c| c.online) {
                w.online.get_or_insert(now);
            } else {
                w.online = None;
            }
            let ended = if w.stopped {
                away.get(&w.agent).is_none_or(|a| &a.stopped.id != id)
            } else {
                w.back.is_none() && w.online.is_some_and(|at| now - at >= AWAY)
            };
            !ended && !hidden.contains(id) && self.is_agent(&w.agent)
        });
        if withdrawn.values().any(|w| w.due(now)) {
            // No receivers is fine: nobody is looking.
            let _ = self.changes.send(());
        }
        self.keep(state);
    }

    /// The agents whose client a launcher has open while their bridge is
    /// gone: it died, or the client never started it, as when it waits for
    /// somebody to trust its folder.
    fn look_for_away(&self, state: &mut State, now: DateTime<Utc>) {
        let cards = self.live.snapshot();
        let launchers = || cards.iter().filter(|c| c.online && c.launcher.is_some());
        // A launcher that is away says nothing of its sessions.
        let hosts: HashSet<(&Namespace, &str)> = launchers()
            .map(|c| (&c.namespace, c.host.as_str()))
            .collect();
        let sessions = open_sessions(&cards);
        let open: HashSet<Place> = sessions.into_keys().filter(|p| !p.may_idle()).collect();
        // The cards of agents that are gone are forgotten after a while:
        // who was in each session is remembered here.
        state.known.retain(|place, _| open.contains(place));
        let mut present: HashSet<Place> = HashSet::new();
        let mut agents: Vec<&AgentCard> = cards.iter().filter(|c| c.launcher.is_none()).collect();
        // Of several in a session, the last.
        agents.sort_by_key(|c| c.since);
        for card in agents {
            let place = Place::of(card);
            if !open.contains(&place) {
                continue;
            }
            if card.online {
                present.insert(place.clone());
            }
            state.known.insert(place, card.identity());
        }
        state.away.retain(|agent, a| {
            let place = &a.stopped.place;
            let known = hosts.contains(&(&place.namespace, place.host.as_str()));
            if known {
                a.unseen = None;
                a.looks = a.looks.saturating_add(1);
            } else {
                a.unseen.get_or_insert(now);
            }
            let back = present.contains(place) || self.live.get(agent).is_some_and(|c| c.online);
            !back && (!known || open.contains(place)) && self.is_agent(agent)
        });
        let held: HashSet<Place> = state
            .away
            .values()
            .map(|a| a.stopped.place.clone())
            .collect();
        for (place, agent) in &state.known {
            if present.contains(place) || held.contains(place) || !self.is_agent(agent) {
                continue;
            }
            let stopped = Stopped {
                agent: agent.clone(),
                id: new_id(),
                since: now,
                announced: false,
                place: place.clone(),
            };
            state.away.insert(
                agent.clone(),
                Away {
                    stopped,
                    unseen: None,
                    looks: 1,
                },
            );
        }
        self.keep(state);
    }

    /// Whether the agent still exists: one that was deleted is not missed.
    fn is_agent(&self, agent: &AgentIdentity) -> bool {
        self.store.as_ref().is_none_or(|s| {
            s.is_agent(agent).unwrap_or_else(|e| {
                tracing::warn!(%agent, "could not look the agent up: {e}");
                true
            })
        })
    }

    /// Keeps the stopped sessions and the withdrawn waits for the next
    /// start, if they changed.
    fn keep(&self, state: &mut State) {
        let Some(store) = &self.store else { return };
        let mut gone: Vec<(MessageId, AgentIdentity, bool)> = state
            .withdrawn
            .iter()
            .map(|(id, w)| (id.clone(), w.agent.clone(), w.stopped))
            .collect();
        gone.sort_by(|a, b| a.0.cmp(&b.0));
        if gone != state.kept_withdrawn {
            match store.keep_withdrawn(&gone) {
                Ok(()) => state.kept_withdrawn = gone,
                Err(e) => tracing::warn!("could not keep the withdrawn notices: {e}"),
            }
        }
        let mut now: Vec<Stopped> = state.away.values().map(|a| a.stopped.clone()).collect();
        now.sort_by(|a, b| a.id.cmp(&b.id));
        if now == state.kept {
            return;
        }
        match store.keep_stopped(&now) {
            Ok(()) => state.kept = now,
            Err(e) => tracing::warn!("could not keep the stopped sessions: {e}"),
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
        let cards = if state.away.is_empty() {
            Vec::new()
        } else {
            self.live.snapshot()
        };
        let sessions = open_sessions(&cards);
        let launcher_is_there = |place: &Place| {
            cards.iter().any(|c| {
                c.online
                    && c.launcher.is_some()
                    && c.namespace == place.namespace
                    && c.host == place.host
            })
        };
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
                    hidden: state.hidden.contains(&w.id),
                    session: None,
                })
            })
            .collect();
        // Closed since the last look: over at once.
        let closed = |place: &Place| !sessions.contains_key(place) && launcher_is_there(place);
        let gone = state
            .away
            .iter()
            .filter(|(_, a)| a.shows(now) && !closed(&a.stopped.place));
        all.extend(gone.map(|(agent, a)| Waiter {
            agent: agent.clone(),
            id: a.stopped.id.clone(),
            kind: WaitKind::Stopped,
            since: a.stopped.since,
            tool: None,
            command: None,
            count: 0,
            approved: false,
            quiet: false,
            hidden: state.hidden.contains(&a.stopped.id),
            session: sessions.get(&a.stopped.place).cloned(),
        }));
        all.sort_by(|a, b| (a.since, &a.id).cmp(&(b.since, &b.id)));
        all
    }

    /// Notifications of an earlier koined that were wrong, to take off the
    /// phone, once.
    pub fn taken_back(&self) -> HashSet<MessageId> {
        std::mem::take(&mut self.state.lock().expect("waiting").taken_back)
    }

    /// What waits now, oldest first.
    pub fn list(&self) -> Vec<Waiter> {
        self.current(&self.state.lock().expect("waiting"))
    }

    /// Puts away the notice of wait `id`, on every device and until that
    /// wait ends. `false` if it does not wait.
    ///
    /// # Errors
    ///
    /// The storage failed: it was not put away.
    pub fn hide(&self, id: &str) -> Result<bool, StoreError> {
        let mut state = self.state.lock().expect("waiting");
        let Some(id) = self
            .current(&state)
            .into_iter()
            .map(|w| w.id)
            .find(|w| w.as_str() == id)
        else {
            return Ok(false);
        };
        if let Some(store) = &self.store {
            store.hide_wait(&id, self.clock.now())?;
        }
        state.hidden.insert(id);
        self.show(&mut state);
        Ok(true)
    }

    /// The ids of what waits now, and those of them nobody was notified
    /// of: they count as notified from here on. One that stops showing
    /// because its agent went away does not: it is told again once it is
    /// back for good.
    pub fn announce(&self) -> (HashSet<MessageId>, Vec<MessageId>) {
        let mut state = self.state.lock().expect("waiting");
        let shown: HashMap<MessageId, (AgentIdentity, bool)> = self
            .current(&state)
            .into_iter()
            .filter(|w| !w.quiet && !w.hidden)
            .map(|w| (w.id, (w.agent, w.kind == WaitKind::Stopped)))
            .collect();
        let now: HashSet<MessageId> = shown.keys().cloned().collect();
        for (id, (agent, stopped)) in std::mem::replace(&mut state.phone, shown) {
            let left = if stopped {
                state.away.get(&agent).is_some_and(|a| a.stopped.id == id)
            } else {
                self.live.get(&agent).is_none_or(|c| !c.online)
            };
            if left && !now.contains(&id) && !state.hidden.contains(&id) {
                let withdrawn = Withdrawn {
                    agent,
                    stopped,
                    back: None,
                    online: None,
                };
                state.withdrawn.insert(id, withdrawn);
            }
        }
        let mut new = Vec::new();
        let at = self.clock.now();
        state.withdrawn.retain(|id, w| {
            let again = w.due(at) && now.contains(id);
            if again {
                new.push(id.clone());
            }
            !again
        });
        for wait in state.heard.values_mut().flat_map(|h| &mut h.waits) {
            if !wait.announced && now.contains(&wait.id) {
                wait.announced = true;
                new.push(wait.id.clone());
            }
        }
        for Away { stopped, .. } in state.away.values_mut() {
            if !stopped.announced && now.contains(&stopped.id) {
                stopped.announced = true;
                new.push(stopped.id.clone());
            }
        }
        self.keep(&mut state);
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
        store: Arc<Kept>,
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
            store: Arc::default(),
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

    /// The launcher of ann's host, with her session open or not.
    fn launcher(b: &Bench, online: bool, open: bool) {
        let sessions = serde_json::json!([{
            "name": "koine-antigravity-w-0a1b2c", "client": "antigravity",
            "project": "/w", "started_at": "2026-01-01T00:00:00Z"
        }]);
        let sessions = if open {
            sessions
        } else {
            serde_json::json!([])
        };
        let card = serde_json::from_value(serde_json::json!({
            "id": "h-launcher", "namespace": "ns", "kind": "launcher", "host": "h",
            "cwd": "", "online": online, "since": "2026-01-01T00:00:00Z",
            "launcher": {"terminal": "control", "sessions": sessions}
        }));
        b.live.apply(CardChange::Updated(Box::new(card.unwrap())));
    }

    impl Bench {
        /// What shows `seconds` later, looking as often as koined does.
        fn after(&self, mut seconds: i64) -> Vec<Waiter> {
            while seconds > 0 {
                let step = seconds.min(30);
                self.clock.advance(Duration::seconds(step));
                self.waiting.sweep();
                seconds -= step;
            }
            self.waiting.sweep();
            self.waiting.list()
        }

        /// koined starts again, with what it stored and the cards that
        /// are there.
        fn restarts(&mut self) {
            let store = self.store.clone();
            let new = Waiting::new(self.live.clone(), self.clock.clone());
            self.waiting = new.with_store(store);
        }
    }

    #[derive(Default)]
    struct Kept {
        stopped: Mutex<Vec<Stopped>>,
        deleted: std::sync::atomic::AtomicBool,
        hidden: Mutex<Vec<MessageId>>,
        withdrawn: Mutex<Vec<(MessageId, AgentIdentity, bool)>>,
    }

    impl WaitStore for Kept {
        fn stopped(&self) -> Result<Vec<Stopped>, crate::ports::StoreError> {
            Ok(self.stopped.lock().unwrap().clone())
        }
        fn keep_stopped(&self, now: &[Stopped]) -> Result<(), crate::ports::StoreError> {
            *self.stopped.lock().unwrap() = now.to_vec();
            Ok(())
        }
        fn withdrawn_waits(
            &self,
        ) -> Result<Vec<(MessageId, AgentIdentity, bool)>, crate::ports::StoreError> {
            Ok(self.withdrawn.lock().unwrap().clone())
        }
        fn keep_withdrawn(
            &self,
            now: &[(MessageId, AgentIdentity, bool)],
        ) -> Result<(), crate::ports::StoreError> {
            *self.withdrawn.lock().unwrap() = now.to_vec();
            Ok(())
        }
        fn hidden_waits(&self) -> Result<Vec<MessageId>, crate::ports::StoreError> {
            Ok(self.hidden.lock().unwrap().clone())
        }
        fn hide_wait(
            &self,
            id: &MessageId,
            _: DateTime<Utc>,
        ) -> Result<(), crate::ports::StoreError> {
            self.hidden.lock().unwrap().push(id.clone());
            Ok(())
        }
        fn is_agent(&self, _: &AgentIdentity) -> Result<bool, crate::ports::StoreError> {
            Ok(!self.deleted.load(std::sync::atomic::Ordering::SeqCst))
        }
    }

    #[test]
    fn an_open_session_without_koine_is_told_once() {
        let b = bench();
        launcher(&b, true, true);
        assert!(b.after(0).is_empty(), "koine is there");
        b.online(false);
        assert!(
            b.after(0).is_empty() && b.after(119).is_empty(),
            "a restart"
        );
        let list = b.after(1);
        assert_eq!((list.len(), list[0].kind), (1, WaitKind::Stopped));
        assert_eq!(b.news().len(), 1);
        assert!(b.after(600).len() == 1 && b.news().is_empty(), "told once");
        // Its launcher restarts: the same notice stays.
        launcher(&b, false, true);
        let meanwhile = b.after(60);
        assert_eq!((meanwhile.len(), &meanwhile[0].id), (1, &list[0].id));
        assert_eq!(meanwhile[0].session, None, "nothing to close yet");
        launcher(&b, true, true);
        assert!(b.after(300) == list && b.news().is_empty());
        // The machine is off: there is no session to go to.
        launcher(&b, false, true);
        assert!(b.after(150).is_empty() && b.news().is_empty());
        launcher(&b, true, true);
        assert!(b.after(30) == list && b.news().is_empty());
        // Its notification was taken off meanwhile: it is told again.
        assert_eq!((b.after(120).len(), b.news().len()), (1, 1));
        assert!(b.after(600).len() == 1 && b.news().is_empty());
        // With koine back, or its session closed, it is over.
        b.online(true);
        assert!(b.after(0).is_empty());
        b.online(false);
        b.after(0);
        assert_eq!(b.after(120).len(), 1);
        assert_eq!(b.news().len(), 1, "another time is other news");
        launcher(&b, true, false);
        assert!(b.after(0).is_empty());
    }

    #[test]
    fn a_restart_of_koined_neither_loses_a_stopped_session_nor_repeats_it() {
        let mut b = bench();
        launcher(&b, true, true);
        b.restarts();
        b.after(0);
        b.online(false);
        assert!(b.after(0).is_empty() && b.after(60).is_empty());
        // Restarted before it was told: it is told, once, on time.
        b.restarts();
        assert!(b.after(30).is_empty());
        let list = b.after(30);
        assert_eq!((list.len(), b.news().len()), (1, 1));
        // Restarted after: shown and not told.
        b.restarts();
        assert_eq!(b.after(30), list);
        assert!(b.news().is_empty());
        // It came back while koined was down, and its card arrives after
        // the launcher's: no false notice.
        b.restarts();
        assert!(b.after(0).is_empty());
        b.online(true);
        assert!(b.after(300).is_empty());
        assert!(b.store.stopped.lock().unwrap().is_empty());
        // It stopped while koined was down.
        b.online(false);
        b.restarts();
        assert!(b.after(0).is_empty() && b.after(90).is_empty());
        assert_eq!((b.after(30).len(), b.news().len()), (1, 1));
    }

    /// A laptop that sleeps with a prompt open.
    #[test]
    fn a_wait_withdrawn_because_its_agent_left_is_told_again_once_it_is_back() {
        let mut b = bench();
        b.restarts();
        // The bridge says each minute what waits, and that it was told.
        let says = |b: &Bench, ids: &[&str], minutes: u32| {
            let mut news = Vec::new();
            for _ in 0..minutes {
                let mut waits: Vec<Wait> = ids.iter().map(|id| b.wait(id)).collect();
                waits.iter_mut().for_each(|w| w.announced = true);
                b.say(&waits);
                b.after(60);
                news.extend(b.news());
            }
            news
        };
        b.say(&[b.wait("w1"), b.wait("w2"), b.wait("w3")]);
        assert_eq!(b.news().len(), 3);
        assert!(b.waiting.hide("w3").unwrap());
        b.news();

        b.online(false);
        assert!(b.after(30).is_empty());
        assert!(b.waiting.announce().0.is_empty(), "off the phone");
        b.after(8 * 3600);
        // A moment of network is not being back.
        b.online(true);
        assert!(says(&b, &["w1", "w2", "w3"], 1).is_empty());
        b.online(false);
        b.after(300);
        b.news();
        // koined restarts while it sleeps.
        b.restarts();
        b.online(true);
        // w2 was answered at the machine on waking; w3 was put away.
        assert!(says(&b, &["w1", "w3"], 1).is_empty(), "not at once");
        assert_eq!(says(&b, &["w1", "w3"], 10), ["w1"], "once");
        assert!(b.store.withdrawn.lock().unwrap().is_empty());
        // One that ends by itself is not told again.
        b.say(&[]);
        assert!(b.news().is_empty() && b.after(300).is_empty());
        assert!(says(&b, &["w1"], 5).is_empty());
    }

    /// OpenCode 2 stops the bridge of an idle session: nobody waits.
    #[test]
    fn a_client_that_stops_its_bridge_when_idle_is_no_alarm() {
        let mut b = bench();
        let bob = AgentIdentity::parse("ns:bob").unwrap();
        let cards = |b: &Bench, online: bool| {
            for (id, kind, launcher) in [
                ("bob", "opencode", serde_json::Value::Null),
                (
                    "h-launcher",
                    "launcher",
                    serde_json::json!({"terminal": "control", "sessions": [{
                        "name": "koine-opencode-ai-0a1b2c", "client": "opencode",
                        "project": "/ai", "started_at": "2026-01-01T00:00:00Z"
                    }]}),
                ),
            ] {
                let card = serde_json::from_value(serde_json::json!({
                    "id": id, "namespace": "ns", "kind": kind, "host": "h", "cwd": "/ai",
                    "online": online || id != "bob", "since": "2026-01-01T00:00:00Z",
                    "launcher": launcher
                }));
                b.live.apply(CardChange::Updated(Box::new(card.unwrap())));
            }
        };
        cards(&b, true);
        b.after(0);
        cards(&b, false);
        assert!(b.after(3600).is_empty() && b.news().is_empty());

        // An earlier koined told of it: it goes, with its notification.
        let told = |id: &str, announced| Stopped {
            agent: bob.clone(),
            id: MessageId::parse(id).unwrap(),
            since: b.clock.now(),
            announced,
            place: Place {
                namespace: Namespace::parse("ns").unwrap(),
                host: "h".into(),
                client: "opencode".into(),
                project: "/ai".into(),
            },
        };
        *b.store.stopped.lock().unwrap() = vec![told("w1", true)];
        b.restarts();
        let back = b.waiting.taken_back();
        assert_eq!(
            back.iter().map(MessageId::as_str).collect::<Vec<_>>(),
            ["w1"]
        );
        assert!(b.waiting.taken_back().is_empty(), "once");
        assert!(b.after(300).is_empty() && b.news().is_empty());
        assert!(
            b.store.stopped.lock().unwrap().is_empty(),
            "nor for the next start"
        );
    }

    #[test]
    fn a_notice_put_away_stays_away_until_there_is_another() {
        let mut b = bench();
        launcher(&b, true, true);
        b.restarts();
        b.say(&[b.wait("w1")]);
        assert_eq!(b.news(), ["w1"]);
        assert!(!b.waiting.hide("other").unwrap());
        let mut ticks = b.waiting.follow();
        assert!(b.waiting.hide("w1").unwrap());
        assert!(ticks.try_recv().is_ok(), "the devices hear of it");
        assert!(b.waiting.list()[0].hidden);
        assert!(b.waiting.announce().0.is_empty(), "its notification ends");
        // koined restarts, and the bridge says it again.
        b.restarts();
        b.say(&[b.wait("w1"), b.wait("w2")]);
        let hidden: Vec<bool> = b.waiting.list().iter().map(|w| w.hidden).collect();
        assert_eq!(hidden.iter().filter(|h| **h).count(), 1);
        assert_eq!(b.news(), ["w2"], "another wait shows");
        b.say(&[]);

        // The same for a stopped session, over the weekend.
        b.online(false);
        b.after(0);
        let stopped = b.after(120).remove(0);
        let session = stopped.session.clone().unwrap();
        assert_eq!(session.launcher.to_string(), "ns:h-launcher");
        assert_eq!(
            (session.name.as_str(), session.host.as_str()),
            ("koine-antigravity-w-0a1b2c", "h")
        );
        assert!(b.waiting.hide(stopped.id.as_str()).unwrap());
        b.restarts();
        let list = b.after(3 * 24 * 3600);
        assert!(list.len() == 1 && list[0].hidden && b.news().is_empty());
        // Closed from the panel: gone without waiting for the next look.
        launcher(&b, true, false);
        assert!(b.waiting.list().is_empty());
    }

    #[test]
    fn a_stopped_session_is_told_after_its_card_is_forgotten() {
        let mut b = bench();
        launcher(&b, true, true);
        b.restarts();
        b.after(0);
        // The janitor may go before the next look.
        b.live.apply(CardChange::Removed(ann()));
        b.after(0);
        let list = b.after(120);
        assert_eq!((list.len(), b.news().len()), (1, 1));
        b.restarts();
        assert_eq!(b.after(30), list);
        // Deleted by the operator: nobody misses it.
        b.store
            .deleted
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(b.after(0).is_empty());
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
