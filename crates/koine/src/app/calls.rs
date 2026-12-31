//! The tool calls the client has open, to notice the ones that wait for
//! somebody in its terminal instead of running.
//!
//! What a client asks for sure is told soon. A command is told only when
//! nothing of it seems to run: an alert for each long build would be
//! ignored. The look at the processes is a guess, so it only brings an
//! alert forward or keeps it off the phone; it never hides a call for ever.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use koine_protocol::MessageId;
use koine_protocol::confirmation::cover;
use koine_protocol::waiting::{Wait, WaitKind};
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use super::waiting::{SLEPT, Waits};

/// A call that waits for somebody is told after this.
const SOON: Duration = Duration::from_secs(20);
/// One that may be running, after this.
const LONG: Duration = Duration::from_secs(10 * 60);
/// Any other tool is mentioned, in the panel only, after this.
const A_WHILE: Duration = Duration::from_secs(60);
/// How often the open calls are looked at.
const LOOK_EVERY: Duration = Duration::from_secs(5);
/// Looks in a row without a process before a command counts as not
/// running: between two processes there may be none for a moment.
const MISSES: u8 = 2;
/// Calls of the same turn open within this of each other.
const SAME_TURN: Duration = Duration::from_secs(2);
/// Most calls followed; more are ignored.
const MAX_OPEN: usize = 16;

/// What an open call is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Nature {
    /// The client asks somebody, for sure.
    Asks,
    /// It takes a moment unless the client asks: an edit.
    Short,
    /// A command: it may run for long.
    Command,
    /// Any other tool: it may take long too, and leaves no process to see.
    Other,
}

/// One call, as the client's hooks tell it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Call {
    /// Its id in the client.
    pub id: String,
    /// The conversation it belongs to.
    pub conversation: String,
    /// The tool.
    pub tool: String,
    /// The command; covered before it is kept.
    #[serde(default)]
    pub command: Option<String>,
    /// What to expect of it.
    pub nature: Nature,
    /// The operator approved it in the panel.
    #[serde(default)]
    pub approved: bool,
    /// The command as it is, to find its prompt on screen and to ask the
    /// operator about it; never in what waits.
    #[serde(default)]
    pub exact: Option<String>,
    /// Its directory.
    #[serde(default)]
    pub cwd: String,
}

/// Whether something the client started since a moment ago still runs.
pub trait Processes: Send + Sync {
    /// `None` when it cannot tell.
    fn started_within(&self, age: Duration) -> Option<bool>;
}

struct Open {
    call: Call,
    at: Instant,
    since: DateTime<Utc>,
    misses: u8,
    /// Whether koine sees it running.
    runs: bool,
    wait: Option<Wait>,
    /// Its prompt is with the operator, as a request.
    asked: bool,
}

#[derive(Default)]
struct State {
    open: Vec<Open>,
    last_end: Option<Instant>,
    last_look: Option<DateTime<Utc>>,
}

/// How a call stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    Nothing,
    /// In the panel only.
    Quiet,
    Told,
}

/// The open calls. Cheap to clone.
#[derive(Clone)]
pub struct Calls {
    state: Arc<Mutex<State>>,
    waits: Waits,
}

impl Calls {
    /// No calls yet; what waits goes to `waits`.
    pub fn new(waits: Waits) -> Self {
        Self {
            state: Arc::default(),
            waits,
        }
    }

    fn change(&self, f: impl FnOnce(&mut State)) {
        let mut state = self.state.lock().expect("open calls");
        f(&mut state);
        let waits = state.open.iter().filter_map(|o| o.wait.clone()).collect();
        self.waits.set_calls(waits);
    }

    /// A call begins.
    pub fn open(&self, mut call: Call) {
        call.command = call.command.as_deref().map(cover);
        let (at, since) = (Instant::now(), Utc::now());
        self.change(|s| {
            s.open.retain(|o| o.call.id != call.id);
            if s.open.len() < MAX_OPEN {
                s.open.push(Open {
                    call,
                    at,
                    since,
                    misses: 0,
                    runs: false,
                    wait: None,
                    asked: false,
                });
            }
        });
    }

    /// The call `id` ended.
    pub fn close(&self, id: &str) {
        self.change(|s| {
            s.open.retain(|o| o.call.id != id);
            s.last_end = Some(Instant::now());
        });
    }

    /// The model goes on in `conversation`: its earlier calls ended, also
    /// those somebody refused, which nobody tells.
    pub fn turn(&self, conversation: &str) {
        self.change(|s| {
            s.open
                .retain(|o| o.at.elapsed() < SAME_TURN || o.call.conversation != conversation);
        });
    }

    /// The model stopped in `conversation`: nothing of it is open.
    pub fn stopped(&self, conversation: &str) {
        self.change(|s| s.open.retain(|o| o.call.conversation != conversation));
    }

    /// Whether calls keep ending: one did in the last `span` and none is
    /// open.
    pub fn keep_ending(&self, span: Duration) -> bool {
        let state = self.state.lock().expect("open calls");
        state.open.is_empty() && state.last_end.is_some_and(|at| at.elapsed() < span)
    }

    /// The commands open for `age` whose prompt nobody was asked about.
    pub fn unasked(&self, age: Duration) -> Vec<Call> {
        let state = self.state.lock().expect("open calls");
        let of = |o: &&Open| !o.asked && o.call.exact.is_some() && o.at.elapsed() >= age;
        state
            .open
            .iter()
            .filter(of)
            .map(|o| o.call.clone())
            .collect()
    }

    /// Whether the operator is being asked about `id`: it does not wait in
    /// the terminal alone meanwhile.
    pub fn asked(&self, id: &str, asked: bool) {
        self.change(|s| {
            for open in s.open.iter_mut().filter(|o| o.call.id == id) {
                open.asked = asked;
                if asked {
                    open.wait = None;
                }
            }
        });
    }

    /// There is a menu on the client's screen: the last call begun is
    /// asking, whatever it is.
    pub fn menu_on_screen(&self) {
        self.change(|s| {
            let last = s.open.iter_mut().filter(|o| !o.asked).max_by_key(|o| o.at);
            if let Some(open) = last {
                open.call.nature = Nature::Asks;
            }
        });
    }

    /// Whether the call `id` is open.
    pub fn is_open(&self, id: &str) -> bool {
        let state = self.state.lock().expect("open calls");
        state.open.iter().any(|o| o.call.id == id)
    }

    /// Whether any is open.
    pub fn any_open(&self) -> bool {
        !self.state.lock().expect("open calls").open.is_empty()
    }

    /// Whether the open calls explain that the agent reads nothing, with
    /// nothing more to tell the operator: they run, have just begun, or the
    /// operator was already asked or told about one.
    pub fn explain(&self) -> bool {
        let state = self.state.lock().expect("open calls");
        let told = |o: &Open| o.asked || o.wait.as_ref().is_some_and(|w| !w.quiet);
        !state.open.is_empty()
            && (state.open.iter().any(told)
                || state
                    .open
                    .iter()
                    .all(|o| o.runs || o.at.elapsed() < SOON + LOOK_EVERY))
    }

    /// Looks at each open call. `at` stands still while the machine sleeps
    /// and `now` does not: after a sleep, what was not told counts again.
    fn look(&self, processes: &dyn Processes, at: Instant, now: DateTime<Utc>) {
        self.change(|s| {
            let slept = s
                .last_look
                .replace(now)
                .is_some_and(|last| (now - last).to_std().is_ok_and(|gap| gap > SLEPT));
            for open in &mut s.open {
                if slept && open.wait.is_none() {
                    open.at = at;
                }
                let age = at.saturating_duration_since(open.at);
                let level = level(open, age, processes);
                let quiet = level == Level::Quiet;
                match &mut open.wait {
                    // Told, and now it runs: that wait is over.
                    Some(w) if level == Level::Nothing || (quiet && !w.quiet) => open.wait = None,
                    Some(w) => w.quiet = quiet,
                    None if level == Level::Nothing => {}
                    None => {
                        let id = uuid::Uuid::new_v4().simple().to_string();
                        open.wait = Some(Wait {
                            id: MessageId::parse(id).expect("a UUID"),
                            kind: WaitKind::Terminal,
                            since: open.since,
                            tool: Some(open.call.tool.clone()),
                            command: open.call.command.clone(),
                            count: 0,
                            approved: open.call.approved,
                            quiet,
                            announced: false,
                        });
                    }
                }
            }
        });
    }
}

fn level(open: &mut Open, age: Duration, processes: &dyn Processes) -> Level {
    if open.asked {
        return Level::Nothing;
    }
    let after = |limit: Duration, level| if age >= limit { level } else { Level::Nothing };
    match open.call.nature {
        Nature::Asks | Nature::Short => return after(SOON, Level::Told),
        Nature::Other => return after(A_WHILE, Level::Quiet),
        Nature::Command => {}
    }
    if age < SOON {
        return Level::Nothing;
    }
    match processes.started_within(age) {
        Some(true) => {
            open.misses = 0;
            open.runs = true;
            after(LONG, Level::Quiet)
        }
        Some(false) => {
            open.misses = open.misses.saturating_add(1);
            if open.misses >= MISSES {
                open.runs = false;
                Level::Told
            } else {
                // As it was: one look is not enough to change it.
                match &open.wait {
                    Some(w) if w.quiet => Level::Quiet,
                    Some(_) => Level::Told,
                    None => Level::Nothing,
                }
            }
        }
        None if age >= LONG => Level::Told,
        None => Level::Quiet,
    }
}

/// Looks at the open calls until the bridge ends.
pub async fn watch_calls(calls: Calls, processes: Arc<dyn Processes>) {
    let mut tick = tokio::time::interval(LOOK_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        if !calls.any_open() {
            continue;
        }
        let (calls, processes) = (calls.clone(), processes.clone());
        // It runs `ps`.
        let look = move || calls.look(&*processes, Instant::now(), Utc::now());
        if tokio::task::spawn_blocking(look).await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU8, Ordering};

    use super::*;

    /// 0: cannot tell, 1: something runs, 2: nothing does.
    #[derive(Default)]
    struct Fake(AtomicU8);

    impl Processes for Fake {
        fn started_within(&self, _: Duration) -> Option<bool> {
            match self.0.load(Ordering::Relaxed) {
                0 => None,
                n => Some(n == 1),
            }
        }
    }

    struct Bench {
        calls: Calls,
        waits: Waits,
        fake: Fake,
        now: DateTime<Utc>,
    }

    fn call(id: &str, nature: Nature) -> Call {
        Call {
            id: id.into(),
            conversation: "c".into(),
            tool: "run_command".into(),
            command: Some("deploy --password hunter2".into()),
            nature,
            approved: false,
            exact: Some("deploy --password hunter2".into()),
            cwd: "/w".into(),
        }
    }

    impl Bench {
        fn new(processes: u8) -> Self {
            let waits = Waits::default();
            Self {
                calls: Calls::new(waits.clone()),
                waits,
                fake: Fake(AtomicU8::new(processes)),
                now: Utc::now(),
            }
        }

        /// Looks every five seconds, for `seconds`.
        async fn run(&mut self, seconds: u64) {
            for _ in 0..seconds / 5 {
                tokio::time::advance(LOOK_EVERY).await;
                self.now += LOOK_EVERY;
                self.calls.look(&self.fake, Instant::now(), self.now);
            }
        }

        fn told(&self) -> Vec<(MessageId, bool)> {
            let all = self.waits.now();
            all.into_iter().map(|w| (w.id, w.quiet)).collect()
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_running_command_explains_unread_messages_and_a_prompt_is_told_itself() {
        let mut b = Bench::new(1);
        assert!(!b.calls.explain(), "nothing open");
        b.calls.open(call("a", Nature::Command));
        for _ in 0..40 * 12 {
            assert!(b.calls.explain());
            b.run(5).await;
        }
        assert!(b.told().iter().all(|(_, quiet)| *quiet));
        // It ends and the next begins.
        b.calls.close("a");
        b.calls.open(call("b", Nature::Command));
        assert!(b.calls.explain());
        // This one shows a prompt: its own notice says it.
        b.fake.0.store(2, Ordering::Relaxed);
        b.run(60).await;
        assert!(b.told().iter().any(|(_, quiet)| !quiet) && b.calls.explain());
        // Not seen, either way: it explains nothing.
        let mut b = Bench::new(0);
        b.calls.open(call("a", Nature::Command));
        b.run(60).await;
        assert!(!b.calls.explain());
        let mut b = Bench::new(1);
        b.calls.open(call("a", Nature::Other));
        b.run(60).await;
        assert!(!b.calls.explain());
    }

    #[tokio::test(start_paused = true)]
    async fn what_asks_for_sure_is_told_soon_and_until_it_ends() {
        for nature in [Nature::Asks, Nature::Short] {
            let mut b = Bench::new(1);
            b.calls.open(call("a", nature));
            b.run(15).await;
            assert!(b.told().is_empty());
            b.run(5).await;
            assert!(!b.told()[0].1, "to the phone too");
            let wait = b.waits.now().remove(0);
            assert_eq!(wait.command.unwrap(), "deploy --password [hidden]");
            b.calls.close("a");
            assert!(b.told().is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn any_other_tool_is_told_only_with_a_menu_on_screen() {
        let mut b = Bench::new(2);
        b.calls.open(call("a", Nature::Command));
        b.calls.open(call("b", Nature::Other));
        b.calls.asked("a", true);
        b.run(55).await;
        assert!(b.told().is_empty());
        b.run(5).await;
        assert!(b.told()[0].1, "only the panel");
        b.run(3600).await;
        assert!(b.told()[0].1, "however long it takes");
        b.calls.menu_on_screen();
        b.run(5).await;
        assert!(!b.told()[0].1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_command_that_runs_never_reaches_the_phone() {
        let mut b = Bench::new(1);
        b.calls.open(call("a", Nature::Command));
        b.run(595).await;
        assert!(b.told().is_empty());
        b.run(3600).await;
        let told = b.told();
        assert_eq!((told.len(), told[0].1), (1, true), "only the panel");
    }

    #[tokio::test(start_paused = true)]
    async fn a_command_with_nothing_running_waits_for_somebody() {
        let mut b = Bench::new(2);
        b.calls.open(call("a", Nature::Command));
        b.run(20).await;
        assert!(b.told().is_empty(), "one look is not enough");
        b.run(5).await;
        let told = b.told();
        assert!(!told[0].1);
        // Somebody says yes in the terminal: it runs, and the wait is over.
        b.fake.0.store(1, Ordering::Relaxed);
        b.run(5).await;
        assert!(b.told().is_empty());
        // A gap between two of its processes is not a prompt.
        b.fake.0.store(2, Ordering::Relaxed);
        b.run(5).await;
        assert!(b.told().is_empty());
        b.run(5).await;
        assert_ne!(b.told()[0].0, told[0].0, "a later prompt is another wait");
    }

    #[tokio::test(start_paused = true)]
    async fn without_a_look_at_the_processes_the_phone_waits_longer() {
        let mut b = Bench::new(0);
        b.calls.open(call("a", Nature::Command));
        b.run(20).await;
        let first = b.told();
        assert!(first[0].1);
        b.run(580).await;
        assert_eq!(b.told(), [(first[0].0.clone(), false)], "the same wait");
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_call_ends_with_the_next_turn_or_the_end() {
        let b = Bench::new(2);
        b.calls.open(call("a", Nature::Asks));
        b.calls.open(call("b", Nature::Asks));
        b.calls.turn("c");
        assert!(b.calls.any_open(), "calls of one turn open together");
        tokio::time::advance(SAME_TURN).await;
        b.calls.turn("another conversation");
        assert!(b.calls.any_open());
        b.calls.turn("c");
        assert!(!b.calls.any_open());
        b.calls.open(call("a", Nature::Asks));
        b.calls.stopped("c");
        assert!(!b.calls.any_open());
    }

    #[tokio::test(start_paused = true)]
    async fn what_the_operator_is_asked_about_does_not_wait_too() {
        let mut b = Bench::new(2);
        b.calls.open(call("a", Nature::Command));
        b.run(25).await;
        assert_eq!(b.told().len(), 1);
        assert_eq!(b.calls.unasked(SOON).len(), 1);
        b.calls.asked("a", true);
        assert!(b.told().is_empty() && b.calls.unasked(SOON).is_empty());
        b.run(30).await;
        assert!(b.told().is_empty());
        b.calls.asked("a", false);
        b.run(5).await;
        assert_eq!(b.told().len(), 1, "it could not be asked after all");
    }

    #[tokio::test(start_paused = true)]
    async fn a_sleep_counts_for_nothing() {
        let mut b = Bench::new(2);
        b.calls.open(call("a", Nature::Asks));
        b.run(15).await;
        b.now += chrono::Duration::hours(4);
        b.run(15).await;
        assert!(b.told().is_empty());
        b.run(10).await;
        assert_eq!(b.told().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn an_open_call_is_no_sign_of_work() {
        let b = Bench::new(1);
        let span = Duration::from_secs(300);
        assert!(!b.calls.keep_ending(span));
        b.calls.close("a");
        assert!(b.calls.keep_ending(span));
        b.calls.open(call("b", Nature::Command));
        assert!(!b.calls.keep_ending(span));
        b.calls.close("b");
        tokio::time::advance(span).await;
        assert!(!b.calls.keep_ending(span));
    }
}
