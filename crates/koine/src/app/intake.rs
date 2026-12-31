//! First stop for every envelope that arrives from the bus: drops our own
//! echoes, senders outside `--allow-from`, and (in strict mode) messages
//! whose signature does not verify against the sender's published key.

use std::sync::Arc;
use std::time::Duration;

use koine_protocol::{AgentCard, AgentId, Envelope};
use tokio::sync::mpsc;

use crate::ports::{Ack, BusPort, Inbound, Received, Verification};

/// A persistent session can replay messages before the retained cards arrive.
const SENDER_KEY_WAIT: Duration = Duration::from_secs(5);

/// How inbound signatures are checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyMode {
    /// Drop any message without a valid signature from the sender's key.
    Strict,
    /// Deliver everything, marking each message verified or not.
    Warn,
    /// Do not check signatures.
    Off,
}

/// Filter applied to inbound envelopes before they reach the inbox.
#[derive(Debug, Clone)]
pub struct Intake {
    me: AgentId,
    allow_from: Vec<String>,
    mode: VerifyMode,
}

impl Intake {
    /// Filter for agent `me`. `allow_from` lists agent ids or aliases
    /// (case-insensitive); empty means every sender is allowed.
    pub fn new(me: AgentId, allow_from: Vec<String>, mode: VerifyMode) -> Self {
        let allow_from = allow_from
            .into_iter()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        Self {
            me,
            allow_from,
            mode,
        }
    }

    /// The message to deliver, or `None` if it must be dropped. `cards` are
    /// the agents currently known in the namespace.
    pub fn accept(&self, env: Envelope, cards: &[AgentCard]) -> Option<Inbound> {
        let sender = cards.iter().find(|c| c.id == env.from);
        self.accept_from(env, sender)
    }

    fn accept_from(&self, env: Envelope, sender: Option<&AgentCard>) -> Option<Inbound> {
        if env.from == self.me {
            return None;
        }
        // The user writing from the admin panel always gets through, but
        // only once the signature proves it (checked below).
        if !env.from.is_operator() && !self.allowed(&env.from, sender) {
            tracing::warn!(from = %env.from, id = %env.id, "dropped: sender not in --allow-from");
            return None;
        }
        let verified = match self.mode {
            VerifyMode::Off => Verification::Unchecked,
            mode => {
                let check = sender
                    .and_then(|c| c.public_key.as_ref())
                    .map(|key| key.verify(&env));
                match check {
                    Some(Ok(())) => Verification::Verified,
                    outcome => {
                        let reason = match outcome {
                            Some(Err(e)) => e.to_string(),
                            _ => "sender has no published key".to_owned(),
                        };
                        if mode == VerifyMode::Strict {
                            tracing::warn!(from = %env.from, id = %env.id, "dropped: {reason}");
                            return None;
                        }
                        tracing::warn!(from = %env.from, id = %env.id, "unverified: {reason}");
                        Verification::Unverified
                    }
                }
            }
        };
        let from_user = env.from.is_operator() && verified == Verification::Verified;
        if env.from.is_operator() && !from_user && !self.allowed(&env.from, sender) {
            tracing::warn!(from = %env.from, id = %env.id, "dropped: sender not in --allow-from");
            return None;
        }
        Some(Inbound {
            envelope: env,
            verified,
            from_user,
            note: None,
            ack: Ack::default(),
        })
    }

    fn allowed(&self, from: &AgentId, sender: Option<&AgentCard>) -> bool {
        if self.allow_from.is_empty() {
            return true;
        }
        let alias = sender.map(AgentCard::effective_alias);
        self.allow_from.iter().any(|entry| {
            entry == from.as_str() || alias.as_ref().is_some_and(|a| a.as_str() == entry)
        })
    }

    /// Filters every envelope from `rx` into `tx` until either side closes.
    /// A dropped message is settled with the broker at once; an accepted one
    /// carries its settlement to the inbox.
    pub async fn run(
        self,
        bus: Arc<dyn BusPort>,
        mut rx: mpsc::Receiver<Received>,
        tx: mpsc::Sender<Inbound>,
    ) {
        while let Some((env, ack)) = rx.recv().await {
            let key_wait = if self.mode == VerifyMode::Strict
                && env.signature.is_some()
                && env.from != self.me
            {
                SENDER_KEY_WAIT
            } else {
                Duration::ZERO
            };
            let sender = bus.sender_card(&env.from, key_wait).await;
            match self.accept_from(env, sender.as_ref()) {
                Some(msg) => {
                    if tx.send(Inbound { ack, ..msg }).await.is_err() {
                        return;
                    }
                }
                None => ack.settle(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use koine_protocol::{Alias, SigningKey};

    use super::*;
    use crate::testing::{card, envelope};

    fn signed_from(sender: &str, key: &SigningKey) -> Envelope {
        let mut env = envelope("m1", sender, Some("me"));
        key.sign(&mut env);
        env
    }

    fn keyed_card(id: &str, key: &SigningKey) -> AgentCard {
        let mut c = card(id);
        c.public_key = Some(key.public_key());
        c
    }

    fn intake(allow: &[&str], mode: VerifyMode) -> Intake {
        Intake::new(
            AgentId::parse("me").unwrap(),
            allow.iter().map(|s| (*s).to_owned()).collect(),
            mode,
        )
    }

    #[tokio::test]
    async fn a_dropped_message_is_acknowledged_and_an_accepted_one_is_not() {
        let bus = Arc::new(crate::testing::FakeBus::new("me", vec![card("bob")]));
        let (in_tx, in_rx) = mpsc::channel(4);
        let (out_tx, mut out_rx) = mpsc::channel(4);
        let intake = Intake::new(
            AgentId::parse("me").unwrap(),
            vec!["bob".into()],
            VerifyMode::Off,
        );
        tokio::spawn(intake.run(bus, in_rx, out_tx));
        let (dropped, dropped_acks) = crate::testing::tracked("m1", "mallory");
        let (kept, kept_acks) = crate::testing::tracked("m2", "bob");
        in_tx.send((dropped.envelope, dropped.ack)).await.unwrap();
        in_tx.send((kept.envelope, kept.ack)).await.unwrap();
        let got = out_rx.recv().await.unwrap();
        assert_eq!(got.envelope.id.as_str(), "m2");
        let n = |c: &std::sync::atomic::AtomicUsize| c.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            n(&dropped_acks),
            1,
            "never delivered: the broker can forget it"
        );
        assert_eq!(n(&kept_acks), 0, "the inbox acknowledges it once delivered");
        got.ack.settle();
        assert_eq!(n(&kept_acks), 1);
    }

    #[tokio::test]
    async fn a_signed_message_waits_for_its_sender_key_without_acknowledging() {
        let key = SigningKey::from_bytes(&[1; 32]);
        let bus = Arc::new(crate::testing::FakeBus::new("me", vec![card("alice")]));
        let (in_tx, in_rx) = mpsc::channel(1);
        let (out_tx, mut out_rx) = mpsc::channel(1);
        tokio::spawn(intake(&[], VerifyMode::Strict).run(bus.clone(), in_rx, out_tx));
        let ack = Ack::new(|| {});
        in_tx
            .send((signed_from("alice", &key), ack.clone()))
            .await
            .unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(1), out_rx.recv())
                .await
                .is_err()
        );
        assert!(!ack.is_settled());

        bus.cards.send_replace(vec![keyed_card("alice", &key)]);
        let msg = tokio::time::timeout(Duration::from_secs(1), out_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(msg.verified, Verification::Verified);
        assert!(!msg.ack.is_settled());
    }

    #[test]
    fn drops_own_echo() {
        let env = envelope("m1", "me", None);
        assert!(intake(&[], VerifyMode::Off).accept(env, &[]).is_none());
    }

    #[test]
    fn allow_from_matches_ids_and_aliases() {
        let mut bob = card("bob");
        bob.alias = Some(Alias::parse("faro").unwrap());
        let cards = [card("alice"), bob];
        let only_alice = intake(&["ALICE"], VerifyMode::Off);
        assert!(
            only_alice
                .accept(envelope("m1", "alice", Some("me")), &cards)
                .is_some()
        );
        assert!(
            only_alice
                .accept(envelope("m2", "bob", Some("me")), &cards)
                .is_none()
        );
        let by_alias = intake(&["faro"], VerifyMode::Off);
        assert!(
            by_alias
                .accept(envelope("m3", "bob", Some("me")), &cards)
                .is_some()
        );
        assert!(
            by_alias
                .accept(envelope("m4", "alice", Some("me")), &cards)
                .is_none()
        );
    }

    #[test]
    fn only_a_verified_operator_message_is_from_the_user() {
        let operator = SigningKey::from_bytes(&[3; 32]);
        let mallory = SigningKey::from_bytes(&[4; 32]);
        let cards = [keyed_card("operator", &operator), card("alice")];
        for mode in [VerifyMode::Strict, VerifyMode::Warn] {
            // --allow-from does not stop the user.
            let msg = intake(&["alice"], mode)
                .accept(signed_from("operator", &operator), &cards)
                .unwrap();
            assert!(msg.from_user, "{mode:?}");
        }
        let warn = intake(&[], VerifyMode::Warn);
        let forged = warn
            .accept(signed_from("operator", &mallory), &cards)
            .unwrap();
        assert!(!forged.from_user);
        assert_eq!(forged.verified, Verification::Unverified);
        assert!(
            intake(&["alice"], VerifyMode::Warn)
                .accept(signed_from("operator", &mallory), &cards)
                .is_none(),
            "a forged one still obeys --allow-from"
        );
        let unchecked = intake(&[], VerifyMode::Off)
            .accept(signed_from("operator", &operator), &cards)
            .unwrap();
        assert!(!unchecked.from_user, "nothing was verified");
        let peer = warn
            .accept(signed_from("alice", &operator), &cards)
            .unwrap();
        assert!(!peer.from_user);
    }

    #[test]
    fn strict_mode_drops_forged_and_unsigned_messages() {
        let alice = SigningKey::from_bytes(&[1; 32]);
        let mallory = SigningKey::from_bytes(&[2; 32]);
        let cards = [keyed_card("alice", &alice), card("nokey")];
        let strict = intake(&[], VerifyMode::Strict);
        let ok = strict.accept(signed_from("alice", &alice), &cards).unwrap();
        assert_eq!(ok.verified, Verification::Verified);
        // Signed by another key while claiming to be alice.
        assert!(
            strict
                .accept(signed_from("alice", &mallory), &cards)
                .is_none()
        );
        // Unsigned.
        assert!(
            strict
                .accept(envelope("m2", "alice", Some("me")), &cards)
                .is_none()
        );
        // Sender without a published key.
        assert!(
            strict
                .accept(signed_from("nokey", &alice), &cards)
                .is_none()
        );
    }

    #[test]
    fn warn_mode_delivers_and_marks() {
        let alice = SigningKey::from_bytes(&[1; 32]);
        let cards = [keyed_card("alice", &alice)];
        let warn = intake(&[], VerifyMode::Warn);
        let good = warn.accept(signed_from("alice", &alice), &cards).unwrap();
        assert_eq!(good.verified, Verification::Verified);
        let bad = warn
            .accept(envelope("m2", "alice", Some("me")), &cards)
            .unwrap();
        assert_eq!(bad.verified, Verification::Unverified);
        let off = intake(&[], VerifyMode::Off)
            .accept(envelope("m3", "alice", Some("me")), &cards)
            .unwrap();
        assert_eq!(off.verified, Verification::Unchecked);
    }
}
