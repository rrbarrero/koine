//! Messages to an agent that is not connected wait in the broker, for days
//! if need be. What the sender hears of it, what whoever reads one late is
//! told, and how the sender takes one back.
//!
//! A withdrawal is an ordinary message that answers one of its sender's
//! own (`in_reply_to`), which no reply does: a bridge before this one just
//! shows its text.

use std::collections::VecDeque;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use koine_protocol::{AgentCard, AgentId, MessageId};
use tokio::sync::mpsc;

use crate::app::service::Sent;
use crate::ports::{Inbound, Verification};

/// From then on a message may no longer stand when it is read.
const LATE: TimeDelta = TimeDelta::hours(1);
/// A message this old was waiting in the broker: its withdrawal may come
/// right behind it.
const WAITED: TimeDelta = TimeDelta::minutes(1);
/// How long nothing else has to come to take the rest as read.
const QUIET: Duration = Duration::from_millis(700);
/// Most messages looked at together: fewer than the broker sends without
/// an acknowledgement.
const TOGETHER: usize = 15;
/// Messages sent that can be taken back.
const REMEMBERED: usize = 200;

/// How a withdrawal starts.
const TAKEN_BACK: &str = "Withdrawn:";

/// The text of a withdrawal of `id`.
pub fn withdrawal(id: &MessageId, why: Option<&str>) -> String {
    let why = why.map(str::trim).filter(|w| !w.is_empty());
    format!(
        "{TAKEN_BACK} my message {id} no longer stands{}. Do not act on it; if you already started, \
         stop and tell me how far you got. If you did not act on it, no answer is needed.",
        why.map_or_else(String::new, |w| format!(" ({w})"))
    )
}

/// Whether `later` takes `earlier` back: the same sender, as sure of it as
/// of the message itself.
pub fn takes_back(later: &Inbound, earlier: &Inbound) -> bool {
    later.envelope.in_reply_to.as_ref() == Some(&earlier.envelope.id)
        && later.envelope.from == earlier.envelope.from
        && later.envelope.text.starts_with(TAKEN_BACK)
        && (later.verified != Verification::Unverified || earlier.verified == later.verified)
}

fn waited(msg: &Inbound, now: DateTime<Utc>) -> bool {
    !msg.from_user && now - msg.envelope.sent_at > WAITED
}

/// `first` with what came right behind it, if it waited in the broker, less
/// what its sender took back. Those are settled: nobody reads them.
pub async fn gather(first: Inbound, rx: &mut mpsc::Receiver<Inbound>) -> Vec<Inbound> {
    if !waited(&first, Utc::now()) {
        return vec![first];
    }
    let mut all = vec![first];
    while all.len() < TOGETHER {
        match tokio::time::timeout(QUIET, rx.recv()).await {
            Ok(Some(msg)) => all.push(msg),
            _ => break,
        }
    }
    let mut kept: Vec<Inbound> = Vec::with_capacity(all.len());
    for msg in all {
        if let Some(at) = kept.iter().position(|m| takes_back(&msg, m)) {
            tracing::info!(id = %kept[at].envelope.id, "withdrawn before it was read");
            kept.remove(at).ack.settle();
            msg.ack.settle();
        } else {
            kept.push(msg);
        }
    }
    kept
}

fn age(since: TimeDelta) -> String {
    let (n, unit) = match since.num_hours() {
        h if h >= 48 => (since.num_days(), "days"),
        1 => (1, "hour"),
        h => (h, "hours"),
    };
    format!("{n} {unit}")
}

/// What to tell whoever reads `msg` now, if it was written long before.
pub fn note(msg: &Inbound, now: DateTime<Utc>) -> Option<String> {
    let since = now - msg.envelope.sent_at;
    (since >= LATE && !msg.from_user && !msg.envelope.fyi).then(|| {
        format!(
            "Written {} ago, on {} UTC. If it asks for work, things may have changed: before starting, \
             ask {} whether it still stands, and wait for the answer.",
            age(since),
            msg.envelope.sent_at.format("%Y-%m-%d %H:%M"),
            msg.envelope.from
        )
    })
}

/// The same, for messages given together.
pub fn reminder(messages: &[Inbound], now: DateTime<Utc>) -> Option<String> {
    let late: Vec<String> = messages
        .iter()
        .filter(|m| note(m, now).is_some())
        .map(|m| {
            let since = age(now - m.envelope.sent_at);
            format!("{} from {} ({since} ago)", m.envelope.id, m.envelope.from)
        })
        .collect();
    (!late.is_empty()).then(|| {
        format!(
            "[koine] Written long before you read them: {}. If one asks for work, things may have \
             changed: before starting, ask its sender whether it still stands, and wait for the answer.",
            late.join(", ")
        )
    })
}

/// What to tell the sender of `sent` about who is not there to read it.
pub fn not_connected(sent: &Sent, cards: &[AgentCard]) -> Option<String> {
    let away: Vec<String> = sent
        .recipients
        .iter()
        .filter(|id| !id.is_operator())
        .filter_map(|id| match cards.iter().find(|c| &c.id == id) {
            Some(card) if card.online => None,
            Some(card) => Some(card.effective_alias().to_string()),
            None => Some(id.to_string()),
        })
        .collect();
    (!away.is_empty()).then(|| {
        format!(
            "[koine] Not connected now: {}. The message waits and is read when the session opens again, \
             maybe days later: do not count on it, nor say that it is being done. If it cannot wait, \
             take it back with withdraw (message_id={}) and choose who is online in list_agents, or \
             tell the user.",
            away.join(", "),
            sent.message_id
        )
    })
}

/// What this bridge sent, to take it back.
#[derive(Debug, Default)]
pub struct Outbox(VecDeque<(MessageId, Vec<AgentId>)>);

impl Outbox {
    /// Keeps whom `sent` went to; nobody named, to the whole namespace.
    pub fn keep(&mut self, sent: &Sent) {
        if self.0.len() == REMEMBERED {
            self.0.pop_front();
        }
        let to = sent.recipients.clone();
        self.0.push_back((sent.message_id.clone(), to));
    }

    /// Whom it went to.
    pub fn find(&self, id: &MessageId) -> Option<Vec<AgentId>> {
        let found = self.0.iter().find(|(known, _)| known == id);
        found.map(|(_, to)| to.clone())
    }

    /// It was taken back.
    pub fn forget(&mut self, id: &MessageId) {
        self.0.retain(|(known, _)| known != id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{card, inbound, tracked};

    fn old(mut msg: Inbound, hours: i64) -> Inbound {
        msg.envelope.sent_at = Utc::now() - TimeDelta::hours(hours);
        msg
    }

    fn taken_back(id: &str, from: &str, what: &str) -> Inbound {
        let mut msg = inbound(id, from, Some(what));
        msg.envelope.text = withdrawal(&MessageId::parse(what).unwrap(), None);
        msg
    }

    fn ids(messages: &[Inbound]) -> Vec<&str> {
        messages.iter().map(|m| m.envelope.id.as_str()).collect()
    }

    #[tokio::test(start_paused = true)]
    async fn what_was_taken_back_while_it_waited_is_never_read() {
        let (tx, mut rx) = mpsc::channel(8);
        let (first, settled) = tracked("m1", "bob");
        for msg in [
            old(inbound("m2", "ann", None), 2),
            // Not hers to take back, and a plain answer takes nothing back.
            taken_back("w0", "ann", "m1"),
            old(inbound("m3", "bob", Some("m2")), 2),
            taken_back("w1", "bob", "m1"),
        ] {
            tx.send(msg).await.unwrap();
        }
        let got = gather(old(first, 30), &mut rx).await;
        assert_eq!(ids(&got), ["m2", "w0", "m3"]);
        assert_eq!(settled.load(std::sync::atomic::Ordering::SeqCst), 1);
        // An unproven one does not take back a proven one.
        let mut forged = taken_back("w", "bob", "m4");
        forged.verified = Verification::Unverified;
        let mut proven = inbound("m4", "bob", None);
        proven.verified = Verification::Verified;
        assert!(!takes_back(&forged, &proven));
    }

    #[tokio::test(start_paused = true)]
    async fn a_message_just_written_waits_for_nothing() {
        let (tx, mut rx) = mpsc::channel(8);
        tx.send(inbound("m2", "bob", None)).await.unwrap();
        let start = tokio::time::Instant::now();
        let got = gather(inbound("m1", "bob", None), &mut rx).await;
        assert_eq!((ids(&got), start.elapsed()), (vec!["m1"], Duration::ZERO));
    }

    #[test]
    fn only_what_is_read_late_says_so() {
        let now = Utc::now() + TimeDelta::seconds(5);
        assert_eq!(note(&old(inbound("m", "bob", None), 0), now), None);
        let said = note(&old(inbound("m", "bob", None), 75), now).unwrap();
        assert!(said.starts_with("Written 3 days ago, on "), "{said}");
        assert!(said.contains("ask bob"), "{said}");
        let mut user = old(inbound("m", "operator", None), 75);
        user.from_user = true;
        let mut copy = old(inbound("m", "bob", None), 75);
        copy.envelope.fyi = true;
        assert_eq!((note(&user, now), note(&copy, now)), (None, None));
        let both = [old(inbound("a", "bob", None), 1), inbound("b", "bob", None)];
        let said = reminder(&both, now).unwrap();
        assert!(
            said.contains("a from bob (1 hour ago)") && !said.contains("b from"),
            "{said}"
        );
        assert_eq!(reminder(&both[1..], now), None);
    }

    #[test]
    fn the_sender_hears_who_is_not_there() {
        let mut away = card("bob");
        away.online = false;
        let sent = |to: &[&str]| Sent {
            message_id: MessageId::parse("m1").unwrap(),
            attachments: Vec::new(),
            recipients: to.iter().map(|t| AgentId::parse(*t).unwrap()).collect(),
            group: None,
            copies: Vec::new(),
            unsaid: false,
        };
        let cards = [card("ann"), away];
        assert_eq!(not_connected(&sent(&["ann", "operator"]), &cards), None);
        assert_eq!(not_connected(&sent(&[]), &cards), None, "a broadcast");
        let said = not_connected(&sent(&["ann", "bob", "gone"]), &cards).unwrap();
        let named = format!("{}, gone", cards[1].effective_alias());
        assert!(said.contains(&format!("now: {named}. ")), "{said}");
        assert!(said.contains("message_id=m1"), "{said}");
    }
}
