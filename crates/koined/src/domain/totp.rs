//! Second factor of the administrators: time-based one-time codes
//! (RFC 6238: HMAC-SHA1, 30 s steps, 6 digits), which any authenticator
//! app reads from an `otpauth://` URI, and single-use recovery codes.

use chrono::{DateTime, Utc};
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use sha2::{Digest, Sha256};

use super::credentials::digest_eq;

/// Seconds each code is valid for.
pub const STEP_SECS: i64 = 30;
/// Digits of a code.
pub const DIGITS: u32 = 6;
/// Recovery codes issued when the second factor is set up.
pub const RECOVERY_CODES: usize = 10;

/// Shared secret between koined and the administrator's authenticator.
#[derive(Clone, PartialEq, Eq)]
pub struct TotpSecret([u8; 20]);

impl std::fmt::Debug for TotpSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TotpSecret(..)")
    }
}

impl TotpSecret {
    /// A secret from 20 random bytes.
    pub fn from_bytes(bytes: [u8; 20]) -> Self {
        Self(bytes)
    }

    /// The raw secret, for storage.
    pub fn as_bytes(&self) -> &[u8; 20] {
        &self.0
    }

    /// Reads [`Self::to_base32`] back (case, spaces and padding ignored).
    pub fn parse_base32(s: &str) -> Option<Self> {
        let mut bits: u64 = 0;
        let mut n = 0;
        let mut out = Vec::with_capacity(20);
        for c in s.chars().filter(|c| !c.is_whitespace() && *c != '=') {
            let v = BASE32
                .iter()
                .position(|&b| b == c.to_ascii_uppercase() as u8)?;
            bits = (bits << 5) | v as u64;
            n += 5;
            if n >= 8 {
                n -= 8;
                out.push((bits >> n) as u8);
            }
        }
        Some(Self(out.try_into().ok()?))
    }

    /// The secret as authenticator apps take it (RFC 4648 base32, no
    /// padding).
    pub fn to_base32(&self) -> String {
        let mut out = String::with_capacity(32);
        let mut bits: u64 = 0;
        let mut n = 0;
        for b in self.0 {
            bits = (bits << 8) | u64::from(b);
            n += 8;
            while n >= 5 {
                n -= 5;
                out.push(BASE32[((bits >> n) & 31) as usize] as char);
            }
        }
        if n > 0 {
            out.push(BASE32[((bits << (5 - n)) & 31) as usize] as char);
        }
        out
    }

    /// The code for time step `step`.
    pub fn code(&self, step: u64) -> String {
        let mut mac = Hmac::<Sha1>::new_from_slice(&self.0).expect("any key length");
        mac.update(&step.to_be_bytes());
        let h = mac.finalize().into_bytes();
        let i = usize::from(h[19] & 0x0f);
        let n = u32::from_be_bytes([h[i] & 0x7f, h[i + 1], h[i + 2], h[i + 3]]);
        format!("{:0width$}", n % 10u32.pow(DIGITS), width = DIGITS as usize)
    }

    /// The step `code` belongs to, if it is the code of the current step or
    /// of the one before or after (clock drift).
    pub fn verify(&self, code: &str, now: DateTime<Utc>) -> Option<u64> {
        let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        if code.len() != DIGITS as usize || !code.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let current = step(now);
        [current.saturating_sub(1), current, current + 1]
            .into_iter()
            .find(|s| digest_eq(&self.code(*s), &code))
    }

    /// The `otpauth://` URI authenticator apps scan, labelled
    /// `koine (<host>):<username>`.
    pub fn uri(&self, host: &str, username: &str) -> String {
        let issuer = format!("koine ({host})");
        format!(
            "otpauth://totp/{}:{}?secret={}&issuer={}&algorithm=SHA1&digits={DIGITS}&period={STEP_SECS}",
            percent(&issuer),
            percent(username),
            self.to_base32(),
            percent(&issuer),
        )
    }
}

const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// The time step of `at`.
pub fn step(at: DateTime<Utc>) -> u64 {
    u64::try_from(at.timestamp().div_euclid(STEP_SECS)).unwrap_or(0)
}

fn percent(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A recovery code as shown to the administrator (`xxxx-xxxx-xxxx`, 60
/// random bits) from 8 random bytes.
pub fn recovery_code(bytes: [u8; 8]) -> String {
    let n = u64::from_be_bytes(bytes) >> 4;
    let chars: String = (0..12)
        .rev()
        .map(|i| char::from(BASE32[((n >> (i * 5)) & 31) as usize].to_ascii_lowercase()))
        .collect();
    format!("{}-{}-{}", &chars[..4], &chars[4..8], &chars[8..])
}

/// What is stored for a recovery code: the SHA-256 of its normalised form
/// (the codes are random, so no slow hash is needed).
pub fn recovery_hash(code: &str) -> String {
    let normal: String = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    hex::encode(Sha256::digest(normal.as_bytes()))
}

/// Whether `input` looks like a recovery code rather than a one-time code.
pub fn is_recovery_code(input: &str) -> bool {
    input.chars().filter(char::is_ascii_alphanumeric).count() == 12
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn rfc_secret() -> TotpSecret {
        TotpSecret::from_bytes(*b"12345678901234567890")
    }

    #[test]
    fn codes_match_the_rfc_6238_vectors() {
        // RFC 6238 appendix B, SHA-1, last 6 of the 8 digits.
        for (t, code) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
        ] {
            let at = Utc.timestamp_opt(t, 0).unwrap();
            assert_eq!(rfc_secret().code(step(at)), code, "t={t}");
        }
    }

    #[test]
    fn a_code_is_accepted_one_step_around_now_only() {
        let s = rfc_secret();
        let now = Utc.timestamp_opt(1_000_000_020, 0).unwrap();
        let current = step(now);
        assert_eq!(s.verify(&s.code(current), now), Some(current));
        assert_eq!(s.verify(&s.code(current - 1), now), Some(current - 1));
        assert_eq!(s.verify(&s.code(current + 1), now), Some(current + 1));
        assert_eq!(s.verify(&s.code(current - 2), now), None);
        assert_eq!(s.verify(&s.code(current + 2), now), None);
        let spaced = format!("{} {}", &s.code(current)[..3], &s.code(current)[3..]);
        assert_eq!(s.verify(&spaced, now), Some(current));
        assert_eq!(s.verify("12345", now), None);
        assert_eq!(s.verify("abcdef", now), None);
    }

    #[test]
    fn base32_round_trips_and_matches_rfc_4648() {
        assert_eq!(rfc_secret().to_base32(), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        let s = TotpSecret::from_bytes([0xa5; 20]);
        assert_eq!(TotpSecret::parse_base32(&s.to_base32()), Some(s.clone()));
        let lower = s.to_base32().to_lowercase();
        assert_eq!(TotpSecret::parse_base32(&lower), Some(s));
        assert_eq!(TotpSecret::parse_base32("GEZDG"), None);
        assert_eq!(TotpSecret::parse_base32("1111"), None);
    }

    #[test]
    fn the_uri_names_the_host_and_user() {
        let uri = rfc_secret().uri("bus.example.com", "admin");
        assert_eq!(
            uri,
            "otpauth://totp/koine%20%28bus.example.com%29:admin?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=koine%20%28bus.example.com%29&algorithm=SHA1&digits=6&period=30"
        );
    }

    #[test]
    fn recovery_codes_are_normalised_before_hashing() {
        let code = recovery_code([7; 8]);
        assert_eq!(code.len(), 14);
        assert!(is_recovery_code(&code));
        assert!(!is_recovery_code("123456"));
        assert_eq!(
            recovery_hash(&code),
            recovery_hash(&code.to_uppercase().replace('-', " "))
        );
        assert_ne!(recovery_code([7; 8]), recovery_code([8; 8]));
    }
}
