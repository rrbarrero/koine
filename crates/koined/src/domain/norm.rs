//! Norms: a group's short rules on how things are done. The operator's own
//! words for its members, so there are few, they are brief, and those not
//! confirmed for a while come up to be kept or deleted.

use chrono::{DateTime, Duration, Utc};
use koine_protocol::Namespace;

use super::proposal::{ProposalError, text};

/// Longest norm, for the operator too.
pub const MAX_NORM: usize = 120;
/// Most norms of a group.
pub const MAX_PER_GROUP: usize = 6;
/// How long a norm goes without being confirmed before it comes up, and the
/// least time between one notice of them and the next.
pub const STALE: Duration = Duration::days(30);

/// A norm of a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Norm {
    /// `n-` and eight digits.
    pub id: String,
    /// The group's namespace.
    pub namespace: Namespace,
    /// The group's name.
    pub group: String,
    /// What it says.
    pub text: String,
    /// When it was added.
    pub created_at: DateTime<Utc>,
    /// When the operator last wrote, approved or kept it.
    pub confirmed_at: DateTime<Utc>,
    /// The administrator who did.
    pub confirmed_by: String,
    /// Where its words come from.
    pub origin: Origin,
}

/// Where the words of a norm come from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Origin {
    /// The proposal or message.
    pub source: Option<String>,
    /// The agent that wrote them, when the operator took them as they were.
    pub agent: Option<String>,
}

/// An id for a new norm.
pub fn new_id() -> String {
    format!("n-{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
}

/// Checks the text of a norm: one line, brief.
pub fn norm_text(value: &str) -> Result<String, ProposalError> {
    let value = text("the norm", value, MAX_NORM)?;
    if value.is_empty() {
        return Err(ProposalError::Invalid("the norm is empty".into()));
    }
    if value.contains(['\n', '\t']) {
        return Err(ProposalError::Invalid(
            "a norm is a single line: one rule, written as an order".into(),
        ));
    }
    if let Some(c) = value.chars().find(|c| unseen(*c)) {
        return Err(ProposalError::Invalid(format!(
            "the norm has a character that cannot be seen, U+{:04X}: take it out",
            u32::from(c)
        )));
    }
    Ok(value)
}

/// Whether `c` shows nothing, breaks the line or reorders what is seen: the
/// ones the panel marks (`INVISIBLE` in `app.js`), but for unassigned ones.
fn unseen(c: char) -> bool {
    c.is_control()
        || matches!(u32::from(c),
            0xA0 | 0xAD | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x890..=0x891 | 0x8E2
            | 0x115F..=0x1160 | 0x1680 | 0x180E | 0x2000..=0x200F | 0x2028..=0x202F
            | 0x205F..=0x206F | 0x2800 | 0x3000 | 0x3164 | 0xE000..=0xF8FF | 0xFE00..=0xFE0F
            | 0xFEFF | 0xFFA0 | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF | 0xF0000..=0x0010_FFFF)
}

/// Whether two norms say the same but for case, spaces and punctuation.
pub fn same(a: &str, b: &str) -> bool {
    let key = |t: &str| -> String {
        t.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    a == b || (key(a) == key(b) && !key(a).is_empty())
}

/// Why a group whose other norms are `now` cannot take `added`,
/// if it cannot. `reworded` are texts that take the place of others.
pub fn refusal(group: &str, now: &[&str], reworded: &[&str], added: &[&str]) -> Option<String> {
    let mut all: Vec<&str> = now.to_vec();
    for new in reworded.iter().chain(added) {
        if let Some(old) = all.iter().find(|t| same(t, new)) {
            return Some(format!("{group} already has the norm \"{old}\""));
        }
        all.push(new);
    }
    (!added.is_empty() && all.len() > MAX_PER_GROUP).then(|| {
        format!(
            "{group} would have {} norms and at most {MAX_PER_GROUP} are allowed: reword one, or \
             remove one in the same proposal",
            all.len()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_norm_is_one_brief_line() {
        assert_eq!(norm_text("  Usa ñ. ").unwrap(), "Usa ñ.");
        assert!(norm_text(&"ñ".repeat(MAX_NORM)).is_ok());
        for bad in ["", "  ", "one\ntwo", "one\ttwo", &"x".repeat(MAX_NORM + 1)] {
            assert!(norm_text(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_character_nobody_sees_is_refused_by_its_code() {
        for (c, code) in [
            ('\u{2028}', "U+2028"),
            ('\u{200b}', "U+200B"),
            ('\u{202e}', "U+202E"),
            ('\u{2066}', "U+2066"),
            ('\u{a0}', "U+00A0"),
            ('\u{feff}', "U+FEFF"),
            ('\u{e0041}', "U+E0041"),
        ] {
            let why = norm_text(&format!("Tests{c}first"))
                .unwrap_err()
                .to_string();
            assert!(why.contains(code), "{why}");
        }
        assert!(norm_text("Año, «sí» — €5 → 日本 🚀").is_ok());
    }

    #[test]
    fn the_same_norm_is_told_whatever_its_case_and_punctuation() {
        assert!(same("Deploy on Fridays.", "deploy  on fridays"));
        assert!(!same("Deploy on Fridays", "Never deploy on Fridays"));
        assert!(!same("→", "←"), "nothing left to compare is not the same");
    }

    #[test]
    fn a_full_group_takes_one_only_in_the_place_of_another() {
        let six = ["a", "b", "c", "d", "e", "f"];
        assert!(
            refusal("ops", &six, &[], &["g"])
                .unwrap()
                .contains("7 norms")
        );
        assert_eq!(refusal("ops", &six[1..], &[], &["g"]), None);
        assert_eq!(refusal("ops", &six[1..], &["g"], &[]), None);
        assert!(refusal("ops", &six[1..], &["B."], &[]).is_some());
        // More than allowed since before: the rest can still be reworded.
        let seven = ["a", "b", "c", "d", "e", "f", "g"];
        assert_eq!(refusal("ops", &seven, &["h"], &[]), None);
    }
}
