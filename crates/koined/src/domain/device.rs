//! Devices (the phones of administrators): each holds a secret that opens
//! a panel session without the password and the code, until it is revoked.

use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};

use super::credentials::{MalformedToken, sha256_hex};

/// Longest device name, in characters.
pub const MAX_NAME_CHARS: usize = 64;
/// Longest push token, in bytes. FCM sets no limit; today's have under 200.
pub const MAX_PUSH_TOKEN: usize = 4096;
/// Most devices kept at once.
pub const MAX_DEVICES: usize = 20;

/// Secret of a device: `kdev_<43 base64url>`, 32 random bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct DeviceSecret(String);

impl DeviceSecret {
    /// Secret from 32 random bytes.
    pub fn from_random(bytes: [u8; 32]) -> Self {
        Self(URL_SAFE_NO_PAD.encode(bytes))
    }

    /// Parses `kdev_<43 base64url>`.
    pub fn parse(value: &str) -> Result<Self, MalformedToken> {
        let body = value.strip_prefix("kdev_").ok_or(MalformedToken)?;
        let valid = body.len() == 43
            && body
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !valid {
            return Err(MalformedToken);
        }
        Ok(Self(body.to_owned()))
    }

    /// What the server stores.
    pub fn hash(&self) -> String {
        sha256_hex(self.0.as_bytes())
    }

    /// The full secret, to hand to the device once.
    pub fn reveal(&self) -> String {
        format!("kdev_{}", self.0)
    }
}

impl fmt::Debug for DeviceSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DeviceSecret(***)")
    }
}

/// A device as stored.
#[derive(Clone, PartialEq, Eq)]
pub struct Device {
    /// Public id: 16 hex characters.
    pub id: String,
    /// Administrator it signs in as.
    pub username: String,
    /// Name its owner gave it.
    pub name: String,
    /// SHA-256 of its secret.
    pub secret_hash: String,
    /// Where its notifications go, if it takes them.
    pub push_token: Option<String>,
    /// When it was added.
    pub created_at: DateTime<Utc>,
    /// When it last signed in with its secret.
    pub last_used_at: Option<DateTime<Utc>>,
}

impl fmt::Debug for Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Device")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("push", &self.push_token.is_some())
            .finish_non_exhaustive()
    }
}

/// The name to keep for `text`: trimmed, not empty, one line.
pub fn name(text: &str) -> Result<&str, String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > MAX_NAME_CHARS {
        return Err(format!(
            "a device name has 1 to {MAX_NAME_CHARS} characters"
        ));
    }
    if text.chars().any(char::is_control) {
        return Err("a device name has no control characters".into());
    }
    Ok(text)
}

/// Checks a push token: opaque printable ASCII. The error never quotes it.
pub fn push_token(token: &str) -> Result<&str, String> {
    if token.is_empty()
        || token.len() > MAX_PUSH_TOKEN
        || !token.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err("malformed push token".into());
    }
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_round_trips_and_stays_hidden() {
        let s = DeviceSecret::from_random([7; 32]);
        let text = s.reveal();
        assert_eq!(DeviceSecret::parse(&text).unwrap(), s);
        assert_eq!(s.hash().len(), 64);
        assert!(!format!("{s:?}").contains(&text[5..]));
        for bad in ["", "kdev_", "kdev_short", &text[5..], &format!("{text}x")] {
            assert!(DeviceSecret::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn names_and_push_tokens_are_checked() {
        assert_eq!(name("  Pixel 9 "), Ok("Pixel 9"));
        assert!(name(" ").is_err());
        assert!(name("a\nb").is_err());
        assert!(name(&"é".repeat(MAX_NAME_CHARS)).is_ok());
        assert!(name(&"é".repeat(MAX_NAME_CHARS + 1)).is_err());
        assert!(push_token("abc:DEF-1_2").is_ok());
        for bad in ["", "a b", "a\n", "é", &"x".repeat(MAX_PUSH_TOKEN + 1)] {
            assert!(push_token(bad).is_err());
        }
    }

    #[test]
    fn debug_output_hides_the_push_token() {
        let d = Device {
            id: "00".into(),
            username: "admin".into(),
            name: "Pixel".into(),
            secret_hash: "the-hash".into(),
            push_token: Some("the-token".into()),
            created_at: DateTime::UNIX_EPOCH,
            last_used_at: None,
        };
        let text = format!("{d:?}");
        assert!(!text.contains("the-token") && !text.contains("the-hash"));
    }
}
