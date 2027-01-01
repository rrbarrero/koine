//! The alias the user gave an agent while it ran (`set_alias`), kept in
//! `<state>/aliases/<namespace>/<agent>.json` for its next start. The card
//! on the broker is not enough: when a bridge dies, its last will can still
//! carry the alias it connected with.

use std::path::{Path, PathBuf};

use koine_protocol::{AgentCard, AgentIdentity, Alias, alias};
use serde::{Deserialize, Serialize};

use super::profiles::write_private;
use crate::ports::AliasStore;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Saved {
    alias: Alias,
    /// `KOINE_ALIAS` / `--alias` when it was saved: a different one later is
    /// a newer choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    configured: Option<Alias>,
}

/// The saved alias of one agent.
#[derive(Debug, Clone)]
pub struct AliasFile {
    path: PathBuf,
    configured: Option<Alias>,
}

impl AliasFile {
    /// The file of `identity` under `state_dir`. `configured` is the alias
    /// this run was started with, if any.
    pub fn new(state_dir: &Path, identity: &AgentIdentity, configured: Option<Alias>) -> Self {
        Self {
            path: state_dir
                .join("aliases")
                .join(identity.namespace().as_str())
                .join(format!("{}.json", identity.agent_id())),
            configured,
        }
    }

    /// The saved alias, unless the configured one changed since: the latest
    /// choice wins, and an outdated file is removed.
    fn load(&self) -> Option<Alias> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(e) => {
                tracing::warn!("could not read the saved alias: {e}");
                return None;
            }
        };
        let saved: Saved = match serde_json::from_slice(&bytes) {
            Ok(saved) => saved,
            Err(e) => {
                tracing::warn!("ignoring the saved alias, malformed: {e}");
                return None;
            }
        };
        if saved.configured == self.configured {
            return Some(saved.alias);
        }
        tracing::warn!(
            saved = %saved.alias,
            "KOINE_ALIAS or --alias changed since the alias was set: using the configuration"
        );
        if let Err(e) = std::fs::remove_file(&self.path) {
            tracing::warn!("could not remove the saved alias: {e}");
        }
        None
    }
}

impl AliasStore for AliasFile {
    fn save(&self, alias: &Alias) -> anyhow::Result<()> {
        let saved = Saved {
            alias: alias.clone(),
            configured: self.configured.clone(),
        };
        write_private(&self.path, &serde_json::to_vec(&saved)?)
    }
}

/// The alias `me` starts with: the one saved by `set_alias`, else the
/// configured one, else its previous or first free word
/// ([`alias::choose`]). One another agent has is given up for this run, with
/// a warning: shared, it would reach neither. That happens to a configured
/// one in settings that several agents read.
pub fn starting_alias(
    me: &AgentIdentity,
    configured: Option<&Alias>,
    file: Option<&AliasFile>,
    known: &[AgentCard],
) -> Alias {
    let saved = file.and_then(AliasFile::load);
    let (wanted, whose) = match (saved, configured) {
        (Some(saved), _) => (saved, "saved"),
        (None, Some(configured)) => (configured.clone(), "configured"),
        (None, None) => return alias::choose(me, known),
    };
    match alias::check_free(me, &wanted, known) {
        Ok(()) => wanted,
        Err(e) => {
            let chosen = alias::choose(me, known);
            tracing::warn!(alias = %chosen, "not using the {whose} alias: {e}");
            chosen
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::card;

    fn a(text: &str) -> Alias {
        Alias::parse(text).unwrap()
    }

    fn me() -> AgentIdentity {
        AgentIdentity::parse("default:me").unwrap()
    }

    fn holding(id: &str, alias: &str) -> AgentCard {
        AgentCard {
            alias: Some(a(alias)),
            ..card(id)
        }
    }

    /// The alias at a start configured with `configured`.
    fn start(dir: &Path, configured: Option<&str>, known: &[AgentCard]) -> String {
        let configured = configured.map(a);
        let file = AliasFile::new(dir, &me(), configured.clone());
        starting_alias(&me(), configured.as_ref(), Some(&file), known).to_string()
    }

    #[test]
    fn the_saved_alias_wins_over_the_card_a_dead_bridge_left() {
        let dir = tempfile::tempdir().unwrap();
        let left = [holding("me", "faro")];
        assert_eq!(start(dir.path(), None, &left), "faro");
        AliasFile::new(dir.path(), &me(), None)
            .save(&a("payments"))
            .unwrap();
        assert_eq!(start(dir.path(), None, &left), "payments");
        // Another agent's file is another file.
        let other = AgentIdentity::parse("default:other").unwrap();
        let file = AliasFile::new(dir.path(), &other, None);
        assert_ne!(
            starting_alias(&other, None, Some(&file), &[]),
            a("payments")
        );
    }

    #[test]
    fn a_saved_alias_taken_meanwhile_is_not_used_but_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        AliasFile::new(dir.path(), &me(), None)
            .save(&a("payments"))
            .unwrap();
        let taken = [holding("me", "faro"), holding("bob", "payments")];
        assert_eq!(start(dir.path(), None, &taken), "faro");
        assert_eq!(start(dir.path(), None, &[]), "payments");
    }

    #[test]
    fn a_configured_alias_another_agent_has_is_not_shared() {
        let dir = tempfile::tempdir().unwrap();
        let taken = [holding("bob", "payments")];
        let mine = start(dir.path(), Some("payments"), &taken);
        assert_ne!(mine, "payments");
        // Its own card with it, from before, does not make it its own.
        let both = [holding("bob", "payments"), holding("me", "payments")];
        assert_ne!(start(dir.path(), Some("payments"), &both), "payments");
        assert_eq!(start(dir.path(), Some("payments"), &[]), "payments");
    }

    #[test]
    fn the_latest_of_configured_and_saved_wins() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(start(dir.path(), Some("faro"), &[]), "faro");
        // Changed while running with KOINE_ALIAS=faro: it survives.
        AliasFile::new(dir.path(), &me(), Some(a("faro")))
            .save(&a("payments"))
            .unwrap();
        assert_eq!(start(dir.path(), Some("faro"), &[]), "payments");
        // A new configured alias is a newer choice, for good.
        assert_eq!(start(dir.path(), Some("luna"), &[]), "luna");
        assert_eq!(start(dir.path(), Some("faro"), &[]), "faro");
    }

    #[test]
    fn a_malformed_file_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let file = AliasFile::new(dir.path(), &me(), None);
        file.save(&a("payments")).unwrap();
        std::fs::write(&file.path, "{").unwrap();
        assert_eq!(start(dir.path(), None, &[holding("me", "faro")]), "faro");
    }
}
