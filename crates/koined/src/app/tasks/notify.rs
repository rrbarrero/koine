//! Wakes the agents tasks concern. Notices for one agent that come close
//! together go out as one message, so a burst of changes costs one turn.
//! A coordinator is woken at most a few times an hour; what waits is sent
//! when the hour allows. An agent that is not connected gets its notices
//! once it is.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use koine_protocol::AgentIdentity;
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::app::reserves::Waker;

/// Something an agent should know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// Who.
    pub to: AgentIdentity,
    /// Whether it is for the agent as a coordinator (counted against
    /// [`crate::domain::task::TaskLimits::coordinator_wakes_per_hour`]).
    pub coordinator: bool,
    /// One line, written by koined.
    pub line: String,
}

/// How long notices gather before they are sent.
pub const GATHER: Duration = Duration::from_secs(5);
/// How long to wait before trying an agent that was not connected again.
pub const RETRY: Duration = Duration::from_secs(60);
/// Notices older than this are dropped: the agent reads the tasks anyway.
pub const GIVE_UP: Duration = Duration::from_secs(24 * 3600);
/// Most lines in one message; older ones are summarized.
pub const MAX_LINES: usize = 20;
const HOUR: Duration = Duration::from_secs(3600);

struct Pending {
    lines: Vec<String>,
    /// Older lines dropped to keep at most [`MAX_LINES`].
    dropped: usize,
    coordinator: bool,
    first: Instant,
    due: Instant,
}

/// The message for `lines`.
pub fn text(lines: &[String], dropped: usize) -> String {
    let cut = lines.len().saturating_sub(MAX_LINES);
    let skipped = cut + dropped;
    let mut out = String::from("koine tasks:\n");
    if skipped > 0 {
        out.push_str(&format!(
            "- ({skipped} earlier notices; list_tasks shows where things stand)\n"
        ));
    }
    for line in &lines[cut..] {
        out.push_str("- ");
        out.push_str(line);
        out.push('\n');
    }
    out.push_str("list_tasks, get_task and get_subtask show the details.");
    out
}

/// Sends what arrives on `notices` through `waker` until the channel
/// closes. A coordinator gets at most `wakes_per_hour` messages an hour.
pub async fn deliver(
    mut notices: mpsc::UnboundedReceiver<Notice>,
    waker: Arc<dyn Waker>,
    wakes_per_hour: usize,
) {
    let mut pending: BTreeMap<AgentIdentity, Pending> = BTreeMap::new();
    let mut sent: HashMap<AgentIdentity, VecDeque<Instant>> = HashMap::new();
    loop {
        let next = pending.values().map(|p| p.due).min();
        tokio::select! {
            notice = notices.recv() => {
                let Some(notice) = notice else { return };
                let now = Instant::now();
                let p = pending.entry(notice.to).or_insert_with(|| Pending {
                    lines: Vec::new(),
                    dropped: 0,
                    coordinator: false,
                    first: now,
                    due: now + GATHER,
                });
                p.coordinator |= notice.coordinator;
                if !p.lines.contains(&notice.line) {
                    p.lines.push(notice.line);
                    // Kept small while the agent is offline or over its
                    // wakes: only the newest lines, and how many went.
                    if p.lines.len() > MAX_LINES {
                        p.lines.remove(0);
                        p.dropped += 1;
                    }
                }
            }
            () = sleep_until(next) => {
                let now = Instant::now();
                let due: Vec<AgentIdentity> = pending
                    .iter()
                    .filter(|(_, p)| p.due <= now)
                    .map(|(a, _)| a.clone())
                    .collect();
                for agent in due {
                    let Some(p) = pending.get_mut(&agent) else { continue };
                    if p.coordinator {
                        let times = sent.entry(agent.clone()).or_default();
                        while times.front().is_some_and(|t| now.duration_since(*t) >= HOUR) {
                            times.pop_front();
                        }
                        if times.len() >= wakes_per_hour {
                            p.due = times.front().map_or(now + RETRY, |t| *t + HOUR);
                            continue;
                        }
                    }
                    match waker.wake(&agent, text(&p.lines, p.dropped)).await {
                        Ok(()) => {
                            if p.coordinator {
                                sent.entry(agent.clone()).or_default().push_back(now);
                            }
                            pending.remove(&agent);
                        }
                        Err(e) if now.duration_since(p.first) >= GIVE_UP => {
                            tracing::warn!(%agent, "dropping task notices: {e}");
                            pending.remove(&agent);
                        }
                        Err(e) => {
                            tracing::debug!(%agent, "task notices wait: {e}");
                            p.due = now + RETRY;
                        }
                    }
                }
            }
        }
    }
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;

    use super::*;

    #[derive(Default)]
    struct Recorder {
        sent: Mutex<Vec<(String, String)>>,
        offline: Mutex<bool>,
    }

    #[async_trait]
    impl Waker for Recorder {
        async fn wake(&self, agent: &AgentIdentity, text: String) -> Result<(), String> {
            if *self.offline.lock().unwrap() {
                return Err("offline".into());
            }
            self.sent.lock().unwrap().push((agent.to_string(), text));
            Ok(())
        }
    }

    fn notice(to: &str, coordinator: bool, line: &str) -> Notice {
        Notice {
            to: AgentIdentity::parse(to).unwrap(),
            coordinator,
            line: line.into(),
        }
    }

    async fn settle(d: Duration) {
        tokio::time::sleep(d).await;
        // Let the deliverer run what became due.
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn notices_close_together_make_one_message() {
        let rec = Arc::new(Recorder::default());
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(deliver(rx, rec.clone(), 6));
        tx.send(notice("ns:lead", true, "Subtask tk-1-1 is done."))
            .unwrap();
        tx.send(notice("ns:lead", true, "Subtask tk-1-2 is done."))
            .unwrap();
        tx.send(notice("ns:lead", true, "Subtask tk-1-2 is done."))
            .unwrap();
        tx.send(notice("ns:web", false, "You were given subtask tk-1-3."))
            .unwrap();
        settle(GATHER + Duration::from_millis(10)).await;
        let sent = rec.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        let lead = &sent.iter().find(|(a, _)| a == "ns:lead").unwrap().1;
        assert_eq!(lead.matches("is done").count(), 2, "{lead}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_coordinator_is_woken_a_few_times_an_hour() {
        let rec = Arc::new(Recorder::default());
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(deliver(rx, rec.clone(), 2));
        for i in 0..3 {
            tx.send(notice("ns:lead", true, &format!("change {i}")))
                .unwrap();
            settle(GATHER * 2).await;
        }
        assert_eq!(rec.sent.lock().unwrap().len(), 2, "the third waits");
        // Members are not limited here (their bridge limits their turns).
        tx.send(notice("ns:web", false, "given")).unwrap();
        settle(GATHER * 2).await;
        assert_eq!(rec.sent.lock().unwrap().len(), 3);
        settle(HOUR).await;
        let sent = rec.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 4);
        assert!(sent[3].1.contains("change 2"));
    }

    #[tokio::test(start_paused = true)]
    async fn an_agent_that_is_not_connected_gets_them_later() {
        let rec = Arc::new(Recorder::default());
        *rec.offline.lock().unwrap() = true;
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(deliver(rx, rec.clone(), 6));
        tx.send(notice("ns:web", false, "given")).unwrap();
        settle(GATHER * 2).await;
        assert!(rec.sent.lock().unwrap().is_empty());
        *rec.offline.lock().unwrap() = false;
        settle(RETRY).await;
        assert_eq!(rec.sent.lock().unwrap().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn an_unreachable_agent_keeps_only_the_latest_lines() {
        let rec = Arc::new(Recorder::default());
        *rec.offline.lock().unwrap() = true;
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(deliver(rx, rec.clone(), 6));
        for i in 0..MAX_LINES + 3 {
            tx.send(notice("ns:web", false, &format!("line {i}")))
                .unwrap();
        }
        settle(GATHER * 2).await;
        *rec.offline.lock().unwrap() = false;
        settle(RETRY).await;
        let sent = rec.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        let t = &sent[0].1;
        assert!(t.contains("3 earlier notices"), "{t}");
        assert_eq!(t.matches("- line").count(), MAX_LINES, "{t}");
        assert!(!t.contains("line 2\n") && t.contains(&format!("line {}", MAX_LINES + 2)));
    }
}
