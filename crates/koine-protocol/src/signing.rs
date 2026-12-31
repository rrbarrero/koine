//! Ed25519 signatures over envelopes.
//!
//! The signed bytes are the domain tag [`DOMAIN`] followed by a JSON object
//! with a fixed field order: `id`, `from`, `to`, `text`, `in_reply_to`,
//! `hops`, `sent_at` (RFC 3339, nanoseconds, `Z`), `attachments` (`key`,
//! `name`, `size`, `sha256`) and, only when set, `group`, `wake`, `fyi`,
//! `launch` and `for_user`.
//! The `signature` field itself is not signed.

use std::fmt;

use chrono::SecondsFormat;
use ed25519_dalek::{Signature, Signer, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::envelope::{Attachment, Envelope};
use crate::ids::{AgentId, GroupName, InvalidId, MessageId};

/// Domain separation tag prepended to every signed payload.
pub const DOMAIN: &[u8] = b"koine-envelope-v1\n";

#[derive(Serialize)]
struct CanonicalEnvelope<'a> {
    id: &'a MessageId,
    from: &'a AgentId,
    to: Option<&'a AgentId>,
    text: &'a str,
    in_reply_to: Option<&'a MessageId>,
    hops: u32,
    sent_at: String,
    attachments: &'a [Attachment],
    // Absent when unset, so messages without a group sign as before.
    #[serde(skip_serializing_if = "Option::is_none")]
    group: Option<&'a GroupName>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    wake: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    fyi: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    launch: Option<&'a crate::launch::LaunchCommand>,
    #[serde(skip_serializing_if = "Option::is_none")]
    for_user: Option<crate::envelope::ForUser>,
}

/// Bytes an envelope's signature covers.
pub fn canonical_payload(env: &Envelope) -> Vec<u8> {
    let canonical = CanonicalEnvelope {
        id: &env.id,
        from: &env.from,
        to: env.to.as_ref(),
        text: &env.text,
        in_reply_to: env.in_reply_to.as_ref(),
        hops: env.hops,
        sent_at: env.sent_at.to_rfc3339_opts(SecondsFormat::Nanos, true),
        attachments: &env.attachments,
        group: env.group.as_ref(),
        wake: env.wake,
        fyi: env.fyi,
        launch: env.launch.as_ref(),
        for_user: env.for_user,
    };
    let mut payload = DOMAIN.to_vec();
    serde_json::to_writer(&mut payload, &canonical).expect("canonical envelope serializes");
    payload
}

/// An agent's private Ed25519 key. `Debug` never prints the key material.
#[derive(Clone)]
pub struct SigningKey(ed25519_dalek::SigningKey);

impl SigningKey {
    /// Key from its 32 secret bytes.
    pub fn from_bytes(secret: &[u8; 32]) -> Self {
        Self(ed25519_dalek::SigningKey::from_bytes(secret))
    }

    /// The 32 secret bytes, to persist the key.
    pub fn to_bytes(&self) -> [u8; 32] {
        self.0.to_bytes()
    }

    /// Public half of the key.
    pub fn public_key(&self) -> PublicKey {
        PublicKey(self.0.verifying_key())
    }

    /// Signs `env` in place, replacing any previous signature.
    pub fn sign(&self, env: &mut Envelope) {
        env.signature = Some(self.sign_bytes(&canonical_payload(env)));
    }

    pub(crate) fn sign_bytes(&self, payload: &[u8]) -> String {
        hex::encode(self.0.sign(payload).to_bytes())
    }
}

impl fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SigningKey")
            .field("public_key", &self.public_key())
            .finish_non_exhaustive()
    }
}

/// An agent's public Ed25519 key, carried hex-encoded in its card.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PublicKey(VerifyingKey);

impl PublicKey {
    /// Parses 64 hex characters (32 bytes) into a valid curve point.
    pub fn parse(value: &str) -> Result<Self, InvalidId> {
        let invalid = |reason| InvalidId {
            kind: "public key",
            value: value.to_owned(),
            reason,
        };
        let mut bytes = [0u8; 32];
        hex::decode_to_slice(value, &mut bytes)
            .map_err(|_| invalid("must be 64 hex characters"))?;
        VerifyingKey::from_bytes(&bytes)
            .map(Self)
            .map_err(|_| invalid("not a valid Ed25519 public key"))
    }

    /// Checks `env`'s signature against this key.
    pub fn verify(&self, env: &Envelope) -> Result<(), VerifyError> {
        let hex_sig = env.signature.as_deref().ok_or(VerifyError::Missing)?;
        self.verify_bytes(&canonical_payload(env), hex_sig)
    }

    pub(crate) fn verify_bytes(&self, payload: &[u8], hex_sig: &str) -> Result<(), VerifyError> {
        let mut bytes = [0u8; 64];
        hex::decode_to_slice(hex_sig, &mut bytes).map_err(|_| VerifyError::Malformed)?;
        let signature = Signature::from_bytes(&bytes);
        self.0
            .verify_strict(payload, &signature)
            .map_err(|_| VerifyError::Invalid)
    }
}

impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(self.0.to_bytes()))
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PublicKey({self})")
    }
}

impl TryFrom<String> for PublicKey {
    type Error = InvalidId;
    fn try_from(value: String) -> Result<Self, InvalidId> {
        Self::parse(&value)
    }
}

impl From<PublicKey> for String {
    fn from(value: PublicKey) -> String {
        value.to_string()
    }
}

/// Why an envelope's signature was not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum VerifyError {
    /// The envelope carries no signature.
    #[error("message is not signed")]
    Missing,
    /// The signature is not 128 hex characters.
    #[error("signature is malformed")]
    Malformed,
    /// The signature does not match the key and contents.
    #[error("signature does not match the sender's key")]
    Invalid,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::envelope::tests::{attachment, envelope};

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn signed() -> Envelope {
        let mut env = envelope();
        key(1).sign(&mut env);
        env
    }

    #[test]
    fn signed_envelope_verifies_after_a_json_round_trip() {
        let env = signed();
        let wire = serde_json::to_string(&env).unwrap();
        let received: Envelope = serde_json::from_str(&wire).unwrap();
        assert_eq!(key(1).public_key().verify(&received), Ok(()));
    }

    #[test]
    fn tampering_with_any_signed_field_is_detected() {
        let pk = key(1).public_key();
        type Tamper = Box<dyn Fn(&mut Envelope)>;
        let tampered: Vec<(&str, Tamper)> = vec![
            (
                "from",
                Box::new(|e| e.from = AgentId::parse("mallory").unwrap()),
            ),
            ("to", Box::new(|e| e.to = None)),
            ("text", Box::new(|e| e.text.push('!'))),
            ("wake", Box::new(|e| e.wake = true)),
            (
                "for_user",
                Box::new(|e| e.for_user = Some(crate::ForUser::Note)),
            ),
            (
                "launch",
                Box::new(|e| {
                    e.launch = Some(crate::launch::LaunchCommand::Stop {
                        session: "koine-x".into(),
                    })
                }),
            ),
            ("hops", Box::new(|e| e.hops += 1)),
            (
                "in_reply_to",
                Box::new(|e| {
                    e.in_reply_to = Some(MessageId::parse("m0").unwrap());
                }),
            ),
            (
                "sent_at",
                Box::new(|e| {
                    e.sent_at += chrono::Duration::nanoseconds(1);
                }),
            ),
            ("attachments.size", Box::new(|e| e.attachments[0].size += 1)),
            (
                "attachments.added",
                Box::new(|e| e.attachments.push(attachment("x.bin"))),
            ),
            ("attachments.removed", Box::new(|e| e.attachments.clear())),
            (
                "group",
                Box::new(|e| e.group = Some(crate::GroupName::parse("ops").unwrap())),
            ),
        ];
        for (field, tamper) in tampered {
            let mut env = signed();
            tamper(&mut env);
            assert_eq!(pk.verify(&env), Err(VerifyError::Invalid), "{field}");
        }
    }

    #[test]
    fn wrong_key_missing_or_malformed_signature_fail() {
        let env = signed();
        assert_eq!(key(2).public_key().verify(&env), Err(VerifyError::Invalid));
        let pk = key(1).public_key();
        let mut unsigned = env.clone();
        unsigned.signature = None;
        assert_eq!(pk.verify(&unsigned), Err(VerifyError::Missing));
        let mut garbled = env;
        garbled.signature = Some("zz".into());
        assert_eq!(pk.verify(&garbled), Err(VerifyError::Malformed));
    }

    #[test]
    fn payload_has_domain_tag_and_fixed_field_order() {
        let payload = String::from_utf8(canonical_payload(&envelope())).unwrap();
        let json = payload.strip_prefix("koine-envelope-v1\n").unwrap();
        assert!(json.starts_with(
            r#"{"id":"m1","from":"alice","to":"bob","text":"hi","in_reply_to":null,"hops":0,"sent_at":"2026-01-01T00:00:00.123456789Z","attachments":[{"key":"koine/default/alice/m1/notes.txt","name":"notes.txt","size":3,"sha256":""#
        ), "{json}");
        assert!(!json.contains("signature"));
        // Without a group the payload is the same as before groups existed.
        assert!(!json.contains("group"));
        let mut grouped = envelope();
        grouped.group = Some(crate::GroupName::parse("payments").unwrap());
        let payload = String::from_utf8(canonical_payload(&grouped)).unwrap();
        assert!(payload.ends_with(r#","group":"payments"}"#), "{payload}");
    }

    #[test]
    fn a_group_message_verifies_and_its_group_cannot_be_changed() {
        let pk = key(1).public_key();
        let mut env = envelope();
        env.group = Some(crate::GroupName::parse("payments").unwrap());
        key(1).sign(&mut env);
        assert_eq!(pk.verify(&env), Ok(()));
        let wire: Envelope = serde_json::from_str(&serde_json::to_string(&env).unwrap()).unwrap();
        assert_eq!(pk.verify(&wire), Ok(()));
        let mut dropped = env;
        dropped.group = None;
        assert_eq!(pk.verify(&dropped), Err(VerifyError::Invalid));
    }

    #[test]
    fn an_informative_copy_is_signed_as_one() {
        let pk = key(1).public_key();
        let plain = String::from_utf8(canonical_payload(&envelope())).unwrap();
        assert!(!plain.contains("fyi"), "messages without it sign as before");
        let mut env = envelope();
        env.fyi = true;
        key(1).sign(&mut env);
        assert_eq!(pk.verify(&env), Ok(()));
        let wire: Envelope = serde_json::from_str(&serde_json::to_string(&env).unwrap()).unwrap();
        assert!(wire.fyi);
        assert_eq!(pk.verify(&wire), Ok(()));
        let mut stripped = env;
        stripped.fyi = false;
        assert_eq!(pk.verify(&stripped), Err(VerifyError::Invalid));
    }

    #[test]
    fn public_key_round_trips_as_hex() {
        let pk = key(1).public_key();
        let json = serde_json::to_string(&pk).unwrap();
        assert_eq!(serde_json::from_str::<PublicKey>(&json).unwrap(), pk);
        assert!(PublicKey::parse("abc").is_err());
        assert!(PublicKey::parse(&"zz".repeat(32)).is_err());
    }

    #[test]
    fn debug_does_not_leak_the_secret() {
        let k = key(7);
        let debug = format!("{k:?}");
        assert!(!debug.contains(&hex::encode(k.to_bytes())), "{debug}");
    }
}
