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
    if value.chars().any(|c| c.is_control()) {
        return Err(ProposalError::Invalid(
            "a norm is a single line: one rule, written as an order".into(),
        ));
    }
    Ok(value)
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
