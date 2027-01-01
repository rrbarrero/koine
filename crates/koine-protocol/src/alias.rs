//! Short aliases for agents. At startup a bridge reads the cards retained in
//! its namespace, keeps the alias its own card already had, or else takes the
//! first free word starting from a hash of its id. The card carries the alias,
//! so it sticks across restarts. The agent id stays the address on the wire.

use std::collections::{BTreeMap, HashSet};

use crate::card::AgentCard;
use crate::ids::{AgentId, AgentIdentity, Alias};

/// Short words, lowercase ASCII. Order is part of the contract: reordering or
/// removing entries changes existing aliases. Only append.
const WORDS: &[&str] = &[
    "acorn", "adobe", "agate", "agave", "alder", "aloe", "amber", "anvil", "apple", "apron",
    "arbor", "arch", "aspen", "atlas", "axle", "azure", "badge", "bagel", "balsa", "banjo",
    "barge", "bark", "basil", "basin", "bayou", "beach", "beam", "bean", "bear", "beech", "bell",
    "berry", "birch", "bison", "blaze", "blink", "bloom", "bluff", "boat", "bolt", "bongo",
    "bough", "brass", "brick", "brine", "brook", "broom", "cabin", "cacao", "cairn", "camel",
    "cameo", "canal", "candy", "canoe", "cape", "cargo", "cedar", "chalk", "charm", "chess",
    "chime", "cider", "clam", "clay", "cliff", "cloud", "clove", "coast", "cocoa", "comet",
    "coral", "cork", "cove", "crab", "crane", "creek", "crest", "crisp", "crow", "crown", "crumb",
    "cube", "daisy", "dart", "dawn", "delta", "denim", "depot", "dingo", "disc", "dove", "drift",
    "drum", "dune", "dusk", "eagle", "easel", "ebony", "echo", "elder", "ember", "fable", "fawn",
    "fern", "ferry", "fiber", "field", "finch", "fjord", "flame", "flint", "flock", "flora",
    "flute", "foam", "forge", "frog", "frost", "fudge", "gale", "gecko", "geode", "ghost", "glade",
    "globe", "glow", "gnome", "goose", "gourd", "grain", "grape", "grass", "grove", "gull", "gust",
    "hare", "harp", "hawk", "hazel", "heath", "helm", "heron", "hill", "hive", "holly", "honey",
    "hoop", "hound", "husky", "igloo", "inlet", "iris", "isle", "ivory", "jade", "jelly", "jewel",
    "jolly", "juice", "kale", "kayak", "kelp", "kite", "kiwi", "knoll", "koala", "lake", "lamp",
    "lance", "larch", "lark", "latch", "lava", "leaf", "lemon", "lilac", "lily", "lime", "linen",
    "lodge", "loom", "lotus", "lunar", "lunch", "lute", "lynx", "magma", "mango", "maple", "march",
    "marsh", "mason", "melon", "merle", "mesa", "mint", "mist", "mocha", "moon", "moose", "moss",
    "moth", "mule", "mural", "navy", "nest", "newt", "noble", "north", "nova", "oasis", "ocean",
    "ochre", "olive", "onyx", "opal", "orbit", "orca", "otter", "oven", "oxide", "palm", "panda",
    "pansy", "paper", "pasta", "patio", "peach", "pearl", "pecan", "petal", "piano", "pilot",
    "pine", "pixel", "plaza", "plum", "plume", "polar", "pond", "poppy", "prism", "puma", "quail",
    "quay", "quill", "quilt", "radar", "rain", "ranch", "rapid", "raven", "reed", "reef", "ridge",
    "river", "robin", "rose", "rover", "ruby", "rune", "sage", "sail", "salt", "sand", "satin",
    "scarf", "scout", "seal", "shade", "sheep", "shell", "shore", "silk", "skiff", "slate",
    "sleet", "sloth", "smoke", "snail", "snow", "solar", "sonar", "spark", "spice", "spoon",
    "sprig", "squid", "star", "stem", "stone", "stork", "storm", "sugar", "surf", "swan", "swift",
    "tango", "tapir", "teal", "tent", "thorn", "thyme", "tide", "tiger", "toad", "tonic", "topaz",
    "torch", "tower", "trail", "trout", "tulip", "tuna", "twig", "umber", "umbra", "union", "vale",
    "vapor", "vault", "vine", "viola", "vista", "wagon", "waltz", "wave", "whale", "wharf",
    "wheat", "wind", "wisp", "wolf", "wool", "wren", "yacht", "yarn", "yeti", "yodel", "yolk",
    "yucca", "zebra", "zest", "zinc", "zone",
];

/// Every word an agent can be called by default.
pub fn vocabulary() -> &'static [&'static str] {
    WORDS
}

/// Position in `WORDS` where the search for `id`'s alias starts. FNV-1a
/// instead of std's hasher, whose output may change across Rust releases.
fn start(id: &AgentId) -> usize {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in id.as_str().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    usize::try_from(h % WORDS.len() as u64).expect("index fits in usize")
}

fn word_alias(word: &str, round: usize) -> Alias {
    let text = if round == 0 {
        word.to_owned()
    } else {
        format!("{word}{}", round + 1)
    };
    Alias::parse(text).expect("vocabulary words are valid aliases")
}

/// Alias derived from the id alone, used for cards that carry none.
pub fn derive(id: &AgentId) -> Alias {
    word_alias(WORDS[start(id)], 0)
}

/// Alias for `me`, given the cards already on the broker: the one its own
/// card had, unless another agent of the namespace holds it now; else the
/// first word nobody else holds, from `start(id)` on. With every word taken,
/// a number is appended. Cards of other namespaces are ignored.
pub fn choose(me: &AgentIdentity, known: &[AgentCard]) -> Alias {
    let same_ns = known.iter().filter(|c| &c.namespace == me.namespace());
    let (mine, others): (Vec<&AgentCard>, Vec<&AgentCard>) =
        same_ns.partition(|c| &c.id == me.agent_id());
    let taken: HashSet<Alias> = others.iter().map(|c| c.effective_alias()).collect();
    if let Some(previous) = mine.iter().find_map(|c| c.alias.clone())
        && !taken.contains(&previous)
    {
        return previous;
    }
    let first = start(me.agent_id());
    (0..)
        .find_map(|round| {
            (0..WORDS.len())
                .map(|i| word_alias(WORDS[(first + i) % WORDS.len()], round))
                .find(|a| !taken.contains(a))
        })
        .expect("a finite set of cards leaves some alias free")
}

/// Why an agent cannot take an alias.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TakenError {
    /// The operator's name.
    #[error("alias `{0}` is reserved for the operator")]
    Reserved(Alias),
    /// Another agent has it.
    #[error("alias `{alias}` is already taken by {}", describe(std::slice::from_ref(.holder)))]
    Held {
        /// The alias asked for.
        alias: Alias,
        /// Who has it, and whether it is online.
        holder: (AgentId, bool),
    },
    /// It is another agent's id, which wins over an alias.
    #[error("`{alias}` is the id of another agent")]
    IsAnId {
        /// The alias asked for.
        alias: Alias,
    },
}

/// Whether `me` can take `alias`, given the cards on the broker: not the
/// operator's, nor the alias or the id of another agent of the namespace,
/// online or not.
pub fn check_free(
    me: &AgentIdentity,
    alias: &Alias,
    known: &[AgentCard],
) -> Result<(), TakenError> {
    if alias.as_str() == crate::ids::OPERATOR_ID {
        return Err(TakenError::Reserved(alias.clone()));
    }
    for c in known
        .iter()
        .filter(|c| &c.namespace == me.namespace() && &c.id != me.agent_id())
    {
        if c.id.as_str() == alias.as_str() {
            return Err(TakenError::IsAnId {
                alias: alias.clone(),
            });
        }
        if &c.effective_alias() == alias {
            return Err(TakenError::Held {
                alias: alias.clone(),
                holder: (c.id.clone(), c.online),
            });
        }
    }
    Ok(())
}

/// For each agent whose alias another agent shares, the ids of the others.
pub fn conflicts(cards: &[AgentCard]) -> BTreeMap<AgentId, Vec<AgentId>> {
    let mut by_alias: BTreeMap<Alias, Vec<&AgentId>> = BTreeMap::new();
    for c in cards {
        by_alias.entry(c.effective_alias()).or_default().push(&c.id);
    }
    cards
        .iter()
        .filter_map(|c| {
            let others: Vec<AgentId> = by_alias[&c.effective_alias()]
                .iter()
                .filter(|id| ***id != c.id)
                .map(|id| (*id).clone())
                .collect();
            (!others.is_empty()).then(|| (c.id.clone(), others))
        })
        .collect()
}

/// Why a name does not designate exactly one agent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResolveError {
    /// No agent has that id or alias.
    #[error("unknown agent `{0}`; call list_agents for the known aliases and ids")]
    Unknown(String),
    /// Several agents share the alias.
    #[error("alias `{alias}` is shared by {}; use the full id", describe(.holders))]
    Ambiguous {
        /// The shared alias.
        alias: String,
        /// Each holder's id and whether it is online.
        holders: Vec<(AgentId, bool)>,
    },
}

fn describe(holders: &[(AgentId, bool)]) -> String {
    holders
        .iter()
        .map(|(id, online)| format!("{id} ({})", if *online { "online" } else { "offline" }))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Agent id that `name` refers to among `cards` (one namespace): an exact id
/// first, then an alias, case-insensitive. Unknown or shared names are an
/// error, so a typo does not publish into an inbox nobody reads.
pub fn resolve(cards: &[AgentCard], name: &str) -> Result<AgentId, ResolveError> {
    let name = name.trim();
    if let Some(c) = cards.iter().find(|c| c.id.as_str() == name) {
        return Ok(c.id.clone());
    }
    let wanted = name.to_lowercase();
    let matches: Vec<&AgentCard> = cards
        .iter()
        .filter(|c| c.effective_alias().as_str() == wanted)
        .collect();
    match matches.as_slice() {
        [one] => Ok(one.id.clone()),
        [] => Err(ResolveError::Unknown(name.to_owned())),
        many => Err(ResolveError::Ambiguous {
            alias: wanted,
            holders: many.iter().map(|c| (c.id.clone(), c.online)).collect(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, Utc};

    use super::*;
    use crate::card::AgentKind;
    use crate::ids::Namespace;

    fn card_in(ns: &str, id: &str, alias: &str) -> AgentCard {
        AgentCard {
            id: AgentId::parse(id).unwrap(),
            alias: Alias::normalize(alias).unwrap(),
            namespace: Namespace::parse(ns).unwrap(),
            kind: AgentKind::Codex,
            host: "h".into(),
            cwd: "/".into(),
            description: String::new(),
            online: true,
            since: DateTime::<Utc>::UNIX_EPOCH,
            version: String::new(),
            public_key: None,
            wake: false,
            group_modes: false,
            norms: false,
            for_user: false,
            prompts: false,
            approvals: Vec::new(),
            launcher: None,
            quota: None,
            os: None,
            arch: None,
            last_failure: None,
            quota_pause: None,
            watches: Vec::new(),
        }
    }

    fn card(id: &str, alias: &str) -> AgentCard {
        card_in("default", id, alias)
    }

    fn me(id: &str) -> AgentIdentity {
        AgentIdentity::new(Namespace::default(), AgentId::parse(id).unwrap())
    }

    fn id(s: &str) -> AgentId {
        AgentId::parse(s).unwrap()
    }

    #[test]
    fn words_are_short_ascii_and_unique() {
        let mut seen = HashSet::new();
        assert!(WORDS.len() >= 256, "{}", WORDS.len());
        for w in WORDS {
            assert!((4..=5).contains(&w.len()), "{w}");
            assert!(w.bytes().all(|b| b.is_ascii_lowercase()), "{w}");
            assert!(seen.insert(w), "duplicate {w}");
        }
    }

    #[test]
    fn derive_is_stable() {
        // Pinned: a change here moves every search start and every derived alias.
        assert_eq!(derive(&id("laptop-codex-koine")).as_str(), "elder");
        assert_ne!(
            derive(&id("workstation-a-codex-demo")),
            derive(&id("workstation-b-codex-demo"))
        );
    }

    #[test]
    fn choose_starts_at_the_derived_word() {
        assert_eq!(choose(&me("x"), &[]), derive(&id("x")));
    }

    #[test]
    fn choose_keeps_the_previous_alias() {
        let known = [card("me", "faro"), card("other", "luna")];
        assert_eq!(choose(&me("me"), &known).as_str(), "faro");
    }

    #[test]
    fn choose_skips_words_held_by_others() {
        let mine = id("laptop-codex-koine");
        let next = WORDS[(start(&mine) + 1) % WORDS.len()];
        let known = [card("other", derive(&mine).as_str())];
        assert_eq!(choose(&me(mine.as_str()), &known).as_str(), next);
    }

    #[test]
    fn choose_gives_up_a_previous_alias_now_held_by_another() {
        let known = [card("me", "faro"), card("other", "faro")];
        assert_ne!(choose(&me("me"), &known).as_str(), "faro");
    }

    #[test]
    fn choose_ignores_other_namespaces() {
        let derived = derive(&id("me"));
        let known = [card_in("team-b", "other", derived.as_str())];
        assert_eq!(choose(&me("me"), &known), derived);
    }

    #[test]
    fn choose_appends_a_number_when_every_word_is_taken() {
        let known: Vec<AgentCard> = WORDS
            .iter()
            .enumerate()
            .map(|(i, w)| card(&format!("a{i}"), w))
            .collect();
        let got = choose(&me("me"), &known);
        assert_eq!(got.as_str(), format!("{}2", derive(&id("me"))));
    }

    #[test]
    fn resolve_prefers_id_then_alias() {
        let cards = [card("host-a", "faro"), card("faro", "luna")];
        assert_eq!(resolve(&cards, "faro").unwrap(), id("faro"));
        assert_eq!(resolve(&cards, "LUNA").unwrap(), id("faro"));
        assert_eq!(resolve(&cards, " host-a ").unwrap(), id("host-a"));
    }

    #[test]
    fn resolve_uses_the_derived_alias_of_cards_without_one() {
        let cards = [card("host-a", "")];
        let derived = derive(&id("host-a"));
        assert_eq!(resolve(&cards, derived.as_str()).unwrap(), id("host-a"));
    }

    #[test]
    fn resolve_rejects_unknown_and_ambiguous() {
        let cards = [card("a", "faro"), card("b", "faro"), card("c", "luna")];
        assert_eq!(
            resolve(&cards, "nope"),
            Err(ResolveError::Unknown("nope".into()))
        );
        let err = resolve(&cards, "faro").unwrap_err().to_string();
        assert!(
            err.contains("a (online)") && err.contains("b (online)"),
            "{err}"
        );
    }

    #[test]
    fn an_alias_is_free_unless_another_agent_or_the_operator_has_it() {
        let mut offline = card("host-a", "faro");
        offline.online = false;
        let known = [
            offline,
            card("host-b", ""),
            card("me", "luna"),
            card_in("team-b", "far", "mirlo"),
        ];
        let check = |text: &str| {
            check_free(&me("me"), &Alias::parse(text).unwrap(), &known).map_err(|e| e.to_string())
        };
        assert_eq!(
            check("faro").unwrap_err(),
            "alias `faro` is already taken by host-a (offline)"
        );
        assert!(check("host-a").unwrap_err().contains("id of another"));
        assert!(check("operator").unwrap_err().contains("reserved"));
        // A card without an alias holds the derived one.
        assert!(check(derive(&id("host-b")).as_str()).is_err());
        for free in ["luna", "me", "mirlo", "new"] {
            assert_eq!(check(free), Ok(()), "{free}");
        }
    }

    #[test]
    fn conflicts_lists_the_other_holders() {
        let cards = [card("a", "faro"), card("b", "faro"), card("c", "luna")];
        let c = conflicts(&cards);
        assert_eq!(c[&id("a")], vec![id("b")]);
        assert_eq!(c[&id("b")], vec![id("a")]);
        assert!(!c.contains_key(&id("c")));
    }
}
