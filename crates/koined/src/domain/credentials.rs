//! Opaque credentials. Both are high-entropy random strings, so the server
//! stores only their SHA-256 and compares in constant time: a slow password
//! hash adds nothing for 256-bit secrets.

use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// Why a string is not a valid token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("malformed token")]
pub struct MalformedToken;

/// Hex SHA-256 of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// Constant-time comparison of two hex digests.
pub fn digest_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

fn is_b64url(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Agent token `koi_<token_id>.<secret>`: `token_id` is 16 hex characters
/// (public lookup key), `secret` 32 random bytes in base64url without padding.
/// The alphabet fits RFC 6750 `b64token` and MQTT passwords.
#[derive(Clone, PartialEq, Eq)]
pub struct AgentToken {
    token_id: String,
    secret: String,
}

impl AgentToken {
    /// Token from 8 random bytes (id) and 32 random bytes (secret).
    pub fn from_random(id: [u8; 8], secret: [u8; 32]) -> Self {
        Self {
            token_id: hex::encode(id),
            secret: URL_SAFE_NO_PAD.encode(secret),
        }
    }

    /// Parses `koi_<16 hex>.<43 base64url>`.
    pub fn parse(value: &str) -> Result<Self, MalformedToken> {
        let rest = value.strip_prefix("koi_").ok_or(MalformedToken)?;
        let (id, secret) = rest.split_once('.').ok_or(MalformedToken)?;
        let id_ok = id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if !id_ok || secret.len() != 43 || !is_b64url(secret) {
            return Err(MalformedToken);
        }
        Ok(Self {
            token_id: id.to_owned(),
            secret: secret.to_owned(),
        })
    }

    /// Public lookup key.
    pub fn token_id(&self) -> &str {
        &self.token_id
    }

    /// What the server stores: SHA-256 of the secret part.
    pub fn secret_hash(&self) -> String {
        sha256_hex(self.secret.as_bytes())
    }

    /// The full token, to hand to its owner once.
    pub fn reveal(&self) -> String {
        format!("koi_{}.{}", self.token_id, self.secret)
    }
}

impl fmt::Debug for AgentToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AgentToken(koi_{}.***)", self.token_id)
    }
}

/// One-time invitation token `kinv_<43 base64url>`.
#[derive(Clone, PartialEq, Eq)]
pub struct InviteToken(String);

impl InviteToken {
    /// Token from 32 random bytes.
    pub fn from_random(bytes: [u8; 32]) -> Self {
        Self(URL_SAFE_NO_PAD.encode(bytes))
    }

    /// Parses `kinv_<43 base64url>`.
    pub fn parse(value: &str) -> Result<Self, MalformedToken> {
        let body = value.strip_prefix("kinv_").ok_or(MalformedToken)?;
        if body.len() != 43 || !is_b64url(body) {
            return Err(MalformedToken);
        }
        Ok(Self(body.to_owned()))
    }

    /// What the server stores.
    pub fn hash(&self) -> String {
        sha256_hex(self.0.as_bytes())
    }

    /// The full token, shown once to the administrator.
    pub fn reveal(&self) -> String {
        format!("kinv_{}", self.0)
    }
}

impl fmt::Debug for InviteToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("InviteToken(***)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_token_round_trips_and_hides_the_secret() {
        let t = AgentToken::from_random([0xab; 8], [7; 32]);
        let text = t.reveal();
        assert!(text.starts_with("koi_abababababababab."));
        assert!(
            text.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        );
        assert_eq!(AgentToken::parse(&text).unwrap(), t);
        assert_eq!(t.secret_hash().len(), 64);
        assert!(!format!("{t:?}").contains(&text[21..]));
    }

    #[test]
    fn agent_token_rejects_malformed_values() {
        let good = AgentToken::from_random([1; 8], [2; 32]).reveal();
        for bad in [
            "",
            "koi_",
            &good.replace("koi_", "kio_"),
            &good.replace('.', ":"),
            &good[..good.len() - 1],
            &format!("{good}x"),
            &good.replacen("0101", "XYZW", 1),
        ] {
            assert_eq!(AgentToken::parse(bad), Err(MalformedToken), "{bad}");
        }
    }

    #[test]
    fn invite_token_round_trips() {
        let t = InviteToken::from_random([9; 32]);
        assert_eq!(InviteToken::parse(&t.reveal()).unwrap(), t);
        assert!(InviteToken::parse("kinv_short").is_err());
        assert_ne!(t.hash(), InviteToken::from_random([8; 32]).hash());
    }

    #[test]
    fn digest_comparison() {
        assert!(digest_eq("abcd", "abcd"));
        assert!(!digest_eq("abcd", "abce"));
        assert!(!digest_eq("abcd", "abc"));
    }
}
