//! Host labels: a name an administrator gives a host for the panel only.
//! The host keeps the name its bridges and launchers detect (`hostname
//! -s`); the label is shown instead of it and changes nothing else.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};

/// Longest label, in characters.
pub const MAX_LABEL_CHARS: usize = 48;

/// Longest detected host name a label can be given to, in bytes.
pub const MAX_HOST_BYTES: usize = 253;

/// Punctuation a label may hold besides letters, digits and spaces.
const LABEL_PUNCTUATION: &str = "-_.,:'()&+/#@";

/// Why a host or a label was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LabelError {
    /// Malformed host name or label.
    #[error("{0}")]
    Invalid(String),
    /// The label is already the name another host shows.
    #[error("{0}")]
    Taken(String),
}

/// Checks a detected host name (the key a label hangs from).
pub fn host(name: &str) -> Result<&str, LabelError> {
    if name.is_empty() || name.len() > MAX_HOST_BYTES {
        return Err(LabelError::Invalid(format!(
            "a host name has 1 to {MAX_HOST_BYTES} bytes"
        )));
    }
    if name.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(LabelError::Invalid(
            "a host name has no spaces or control characters".to_owned(),
        ));
    }
    Ok(name)
}

/// The label to keep for `text`: trimmed, or `None` when it is empty
/// (which means "show the detected name again").
pub fn label(text: &str) -> Result<Option<&str>, LabelError> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if text.chars().count() > MAX_LABEL_CHARS {
        return Err(LabelError::Invalid(format!(
            "a host label has at most {MAX_LABEL_CHARS} characters"
        )));
    }
    if let Some(c) = text
        .chars()
        .find(|c| !(c.is_alphanumeric() || *c == ' ' || LABEL_PUNCTUATION.contains(*c)))
    {
        return Err(LabelError::Invalid(format!(
            "a host label holds letters, digits, spaces and {LABEL_PUNCTUATION}; not {c:?}"
        )));
    }
    Ok(Some(text))
}

/// A label as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostLabel {
    /// Detected host name.
    pub host: String,
    /// What the panel shows instead.
    pub label: String,
    /// Last change.
    pub updated_at: DateTime<Utc>,
}

/// What two names are compared by: trimmed, case ignored.
fn key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// The hosts the panel knows and the labels they have.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostNames {
    /// Detected names of the hosts seen (cards, launchers, machines).
    pub known: BTreeSet<String>,
    /// Label by detected name.
    pub labels: BTreeMap<String, String>,
}

impl HostNames {
    /// The name the panel shows for `host`.
    pub fn shown<'a>(&'a self, host: &'a str) -> &'a str {
        self.labels.get(host).map_or(host, String::as_str)
    }

    /// The other host already showing `name`, if any. A labelled host
    /// shows its label; any other host its detected name.
    fn showing(&self, host: &str, name: &str) -> Option<String> {
        let wanted = key(name);
        let labelled = self
            .labels
            .iter()
            .find(|(h, l)| h.as_str() != host && key(l) == wanted)
            .map(|(h, _)| h.clone());
        labelled.or_else(|| {
            self.known
                .iter()
                .find(|h| {
                    h.as_str() != host && !self.labels.contains_key(h.as_str()) && key(h) == wanted
                })
                .cloned()
        })
    }

    /// Checks that `host` may show `label` (`None`: its detected name)
    /// without two hosts showing the same name.
    pub fn check(&self, host: &str, label: Option<&str>) -> Result<(), LabelError> {
        let name = label.unwrap_or(host);
        match self.showing(host, name) {
            None => Ok(()),
            Some(other) if label.is_some() => Err(LabelError::Taken(format!(
                "host {other} is already shown as \"{}\"",
                self.shown(&other)
            ))),
            Some(other) => Err(LabelError::Taken(format!(
                "host {other} is labelled \"{}\"; rename it before {host} shows its own name again",
                self.shown(&other)
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(known: &[&str], labels: &[(&str, &str)]) -> HostNames {
        HostNames {
            known: known.iter().map(|h| (*h).to_owned()).collect(),
            labels: labels
                .iter()
                .map(|(h, l)| ((*h).to_owned(), (*l).to_owned()))
                .collect(),
        }
    }

    #[test]
    fn a_label_is_trimmed_and_an_empty_one_clears_it() {
        assert_eq!(label("  Build box "), Ok(Some("Build box")));
        assert_eq!(label("Mac (João's) #2"), Ok(Some("Mac (João's) #2")));
        assert_eq!(label("   "), Ok(None));
        assert_eq!(label(""), Ok(None));
    }

    #[test]
    fn a_label_is_short_and_holds_reasonable_characters() {
        assert!(label(&"x".repeat(MAX_LABEL_CHARS)).is_ok());
        assert!(
            label(&"ñ".repeat(MAX_LABEL_CHARS)).is_ok(),
            "counts characters"
        );
        assert!(matches!(
            label(&"x".repeat(MAX_LABEL_CHARS + 1)),
            Err(LabelError::Invalid(_))
        ));
        for bad in ["a\tb", "a\nb", "<b>", "a\"b", "a;b", "a\u{0}b", "😀"] {
            assert!(matches!(label(bad), Err(LabelError::Invalid(_))), "{bad:?}");
        }
    }

    #[test]
    fn a_host_name_has_no_spaces_and_a_bounded_length() {
        assert_eq!(host("vps-aa77eed6"), Ok("vps-aa77eed6"));
        for bad in ["", "a b", "a\nb", &"h".repeat(MAX_HOST_BYTES + 1)] {
            assert!(matches!(host(bad), Err(LabelError::Invalid(_))), "{bad:?}");
        }
    }

    #[test]
    fn a_label_cannot_repeat_another_label() {
        let n = names(&["a", "b"], &[("a", "Build Box")]);
        assert!(matches!(
            n.check("b", Some("  build box ")),
            Err(LabelError::Taken(m)) if m.contains("host a")
        ));
        assert_eq!(n.check("a", Some("BUILD BOX")), Ok(()), "its own label");
    }

    #[test]
    fn a_label_cannot_repeat_the_name_an_unlabelled_host_shows() {
        let n = names(&["cachyos-x8664", "vps"], &[]);
        assert!(matches!(
            n.check("vps", Some("CachyOS-X8664")),
            Err(LabelError::Taken(m)) if m.contains("cachyos-x8664")
        ));
        // Once that host has a label of its own, its detected name is free.
        let n = names(&["cachyos-x8664", "vps"], &[("cachyos-x8664", "desk")]);
        assert_eq!(n.check("vps", Some("cachyos-x8664")), Ok(()));
        assert_eq!(n.check("vps", Some("vps")), Ok(()), "its own name");
    }

    #[test]
    fn clearing_a_label_cannot_show_a_name_another_host_took() {
        let n = names(&["a", "b"], &[("a", "desk"), ("b", "A")]);
        assert!(matches!(
            n.check("a", None),
            Err(LabelError::Taken(m)) if m.contains("host b")
        ));
        let n = names(&["a", "b"], &[("a", "desk")]);
        assert_eq!(n.check("a", None), Ok(()));
    }

    #[test]
    fn a_host_shows_its_label_or_its_detected_name() {
        let n = names(&["a", "b"], &[("a", "desk")]);
        assert_eq!((n.shown("a"), n.shown("b")), ("desk", "b"));
    }
}
