//! Notices that the agent may be stuck and tells koined, so that the
//! operator hears of it wherever the prompt is. It only looks: it never
//! answers a prompt nor changes what the client does.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use koine_protocol::MessageId;
use koine_protocol::waiting::{REPEAT_SECS, Wait, WaitKind, WaitReport};
use tokio::sync::watch;
use tokio::time::Instant;

use super::calls::Calls;
use super::inbox::Inbox;
use crate::ports::TaskApiError;

/// How long messages wait to be read before it is worth telling.
pub const UNREAD_AFTER: Duration = Duration::from_secs(10 * 60);
/// Times longer for an agent that keeps calling tools: it is busy, not
/// stuck.
const BUSY_TIMES: u32 = 3;
/// A call this recent means it is busy.
const BUSY_WITHIN: Duration = Duration::from_secs(5 * 60);
/// Longer than this between two looks, the machine slept.
pub(super) const SLEPT: Duration = Duration::from_secs(60);
/// How often the inbox is looked at.
const LOOK_EVERY: Duration = Duration::from_secs(10);
/// After a report that failed.
const RETRY: Duration = Duration::from_secs(30);
/// After a koined that does not know these reports.
const RETRY_OLD: Duration = Duration::from_secs(10 * 60);

/// Where koined takes what waits.
#[async_trait]
pub trait WaitingApi: Send + Sync {
    /// Replaces what waits for this agent.
    async fn report(&self, report: &WaitReport) -> Result<(), TaskApiError>;
}

/// What waits now. Cheap to clone.
#[derive(Clone)]
pub struct Waits(watch::Sender<Vec<Wait>>);

impl Default for Waits {
    fn default() -> Self {
        Self(watch::channel(Vec::new()).0)
    }
}

impl Waits {
    /// Sets the calls that wait in the client.
    pub(super) fn set_calls(&self, calls: Vec<Wait>) {
        self.0.send_if_modified(|all| {
            let mine = |w: &&Wait| w.kind == WaitKind::Terminal;
            if all.iter().filter(mine).eq(calls.iter()) {
                return false;
            }
            all.retain(|w| w.kind != WaitKind::Terminal);
            all.extend(calls);
            true
        });
    }

    /// All of them.
    #[cfg(test)]
    pub(super) fn now(&self) -> Vec<Wait> {
        self.0.borrow().clone()
    }

    /// Sets the wait for unread messages, or that there is none.
    fn set_unread(&self, wait: Option<Wait>) {
        self.0.send_if_modified(|all| {
            if all.iter().find(|w| w.kind == WaitKind::Unread) == wait.as_ref() {
                return false;
            }
            all.retain(|w| w.kind != WaitKind::Unread);
            all.extend(wait);
            true
        });
    }
}

/// When each unread message was first seen here. The sender's time does not
/// count: after a restart, old messages arrive again.
struct UnreadWatch {
    after: Duration,
    seen: HashMap<String, Instant>,
    wait: Option<Wait>,
    last: Option<DateTime<Utc>>,
}

impl UnreadWatch {
    fn new(after: Duration) -> Self {
        Self {
            after,
            seen: HashMap::new(),
            wait: None,
            last: None,
        }
    }

    /// The wait, given the messages the agent could have read by now and
    /// whether it is busy. `at` stands still while the machine sleeps and
    /// `now` does not: after a sleep, what was not late yet counts again.
    fn look(
        &mut self,
        unread: &[String],
        busy: bool,
        at: Instant,
        now: DateTime<Utc>,
    ) -> Option<Wait> {
        let slept = self
            .last
            .replace(now)
            .is_some_and(|last| (now - last).to_std().is_ok_and(|gap| gap > SLEPT));
        if slept && self.wait.is_none() {
            self.seen.clear();
        }
        // One already told does not end because the agent moves a little.
        let after = if busy && self.wait.is_none() {
            self.after * BUSY_TIMES
        } else {
            self.after
        };
        self.seen.retain(|id, _| unread.contains(id));
        for id in unread {
            self.seen.entry(id.clone()).or_insert(at);
        }
        let late = || {
            self.seen
                .values()
                .map(|seen| at - *seen)
                .filter(|age| *age >= after)
        };
        let Some(oldest) = late().max() else {
            self.wait = None;
            return None;
        };
        let count = u32::try_from(late().count()).unwrap_or(u32::MAX);
        let wait = self.wait.get_or_insert_with(|| Wait {
            id: MessageId::parse(uuid::Uuid::new_v4().simple().to_string()).expect("a UUID"),
            kind: WaitKind::Unread,
            since: now - oldest,
            tool: None,
            command: None,
            count,
            approved: false,
            quiet: false,
            announced: false,
        });
        wait.count = count;
        Some(wait.clone())
    }
}

/// Follows the inbox until the bridge ends: messages are late `after` that
/// long, [`UNREAD_AFTER`] in a bridge.
pub async fn watch_unread(inbox: Inbox, waits: Waits, calls: Calls, after: Duration) {
    let mut watch = UnreadWatch::new(after);
    let mut tick = tokio::time::interval(LOOK_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let unread = inbox.left_unread(Utc::now()).await;
        // One still open is no sign of work: it may be the prompt.
        let busy = !calls.any_open()
            && (inbox.called_within(BUSY_WITHIN) || calls.keep_ending(BUSY_WITHIN));
        waits.set_unread(watch.look(&unread, busy, Instant::now(), Utc::now()));
    }
}

/// Tells koined what waits: when it changes and, while something does,
/// every minute, so that a koined that restarted knows again.
pub async fn tell(waits: Waits, api: Arc<dyn WaitingApi>) {
    let mut changes = waits.0.subscribe();
    let mut known: HashSet<MessageId> = HashSet::new();
    // koined starts with nothing.
    let mut told_none = true;
    loop {
        let mut now = changes.borrow_and_update().clone();
        let mut again = None;
        if !(now.is_empty() && told_none) {
            for wait in &mut now {
                wait.announced = known.contains(&wait.id);
            }
            let report = WaitReport { waits: now };
            match api.report(&report).await {
                Ok(()) => {
                    told_none = report.waits.is_empty();
                    // A quiet one is still news the day it is not.
                    let told = report.waits.into_iter().filter(|w| !w.quiet);
                    known = told.map(|w| w.id).collect();
                    again = (!told_none).then(|| Duration::from_secs(REPEAT_SECS));
                }
                Err(TaskApiError::Unsupported) => again = Some(RETRY_OLD),
                Err(e) => {
                    tracing::debug!("could not say what waits: {e}");
                    again = Some(RETRY);
                }
            }
        }
        let pause = async {
            match again {
                Some(d) => tokio::time::sleep(d).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            changed = changes.changed() => if changed.is_err() { return },
            () = pause => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    /// Looks every ten seconds, as the bridge does.
    struct Clock {
        watch: UnreadWatch,
        at: Instant,
        now: DateTime<Utc>,
    }

    impl Clock {
        fn new() -> Self {
            Self {
                watch: UnreadWatch::new(UNREAD_AFTER),
                at: Instant::now(),
                now: Utc::now(),
            }
        }

        fn run(&mut self, unread: &[&str], busy: bool, minutes: u32) -> Option<Wait> {
            let mut wait = None;
            for _ in 0..minutes * 6 {
                wait = self.watch.look(&ids(unread), busy, self.at, self.now);
                self.at += LOOK_EVERY;
                self.now += LOOK_EVERY;
            }
            wait
        }
    }

    #[test]
    fn messages_are_late_after_ten_minutes_unread() {
        let mut c = Clock::new();
        let start = c.now;
        assert_eq!(c.run(&["a"], false, 5), None);
        assert_eq!(c.run(&["a", "b"], false, 5), None);
        let first = c.run(&["a", "b"], false, 1).unwrap();
        assert_eq!((first.count, first.since), (1, start));
        let more = c.run(&["a", "b"], false, 5).unwrap();
        assert_eq!(
            (more.id, more.since, more.count),
            (first.id.clone(), start, 2)
        );
        // It read them; what comes later counts from its own arrival.
        assert_eq!(c.run(&["c"], false, 10), None);
        let second = c.run(&["c"], false, 1).unwrap();
        assert_ne!(second.id, first.id, "another wait");
    }

    #[test]
    fn a_busy_agent_gets_longer() {
        let mut c = Clock::new();
        assert_eq!(c.run(&["a"], true, 30), None);
        let told = c.run(&["a"], true, 1).unwrap();
        // Once told, a call does not take it back: the message is there.
        assert_eq!(c.run(&["a"], true, 1).unwrap().id, told.id);
        assert_eq!(c.run(&[], true, 1), None);
    }

    #[test]
    fn a_sleep_does_not_make_messages_late() {
        let mut c = Clock::new();
        assert_eq!(c.run(&["a"], false, 9), None);
        c.now += chrono::Duration::hours(4);
        assert_eq!(c.run(&["a"], false, 10), None, "counts again");
        let told = c.run(&["a"], false, 1).unwrap();
        c.now += chrono::Duration::hours(4);
        assert_eq!(c.run(&["a"], false, 1).unwrap().id, told.id, "still true");
    }

    /// Records what it is told; fails while told to.
    #[derive(Default)]
    struct Koined {
        told: Mutex<Vec<Vec<(String, bool)>>>,
        fail: Mutex<Option<TaskApiError>>,
    }

    #[async_trait]
    impl WaitingApi for Koined {
        async fn report(&self, report: &WaitReport) -> Result<(), TaskApiError> {
            self.told.lock().unwrap().push(
                report
                    .waits
                    .iter()
                    .map(|w| (w.id.to_string(), w.announced))
                    .collect(),
            );
            self.fail.lock().unwrap().take().map_or(Ok(()), Err)
        }
    }

    fn wait(id: &str) -> Wait {
        Wait {
            id: MessageId::parse(id).unwrap(),
            kind: WaitKind::Unread,
            since: Utc::now(),
            tool: None,
            command: None,
            count: 1,
            approved: false,
            quiet: false,
            announced: false,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn koined_hears_of_changes_and_again_while_something_waits() {
        let (waits, koined) = (Waits::default(), Arc::new(Koined::default()));
        let task = tokio::spawn(tell(waits.clone(), koined.clone()));
        let told = || std::mem::take(&mut *koined.told.lock().unwrap());
        tokio::time::sleep(MINUTE * 5).await;
        assert!(told().is_empty(), "nothing waits, nothing is said");

        waits.set_unread(Some(wait("w1")));
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(told(), [[("w1".to_owned(), false)]]);
        tokio::time::sleep(MINUTE).await;
        assert_eq!(told(), [[("w1".to_owned(), true)]]);

        waits.set_unread(None);
        tokio::time::sleep(MINUTE * 5).await;
        assert_eq!(told(), [vec![]], "the end, once");

        // A koined that is away hears it as new when it returns.
        *koined.fail.lock().unwrap() = Some(TaskApiError::Failed("away".into()));
        waits.set_unread(Some(wait("w2")));
        tokio::time::sleep(RETRY + Duration::from_secs(1)).await;
        assert_eq!(
            told(),
            [[("w2".to_owned(), false)], [("w2".to_owned(), false)]]
        );
        // An older one is asked now and then.
        waits.set_unread(None);
        *koined.fail.lock().unwrap() = Some(TaskApiError::Unsupported);
        tokio::time::sleep(MINUTE * 9).await;
        assert_eq!(told().len(), 1);
        task.abort();
    }
}
