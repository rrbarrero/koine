//! The MCP server instructions: what an agent learns when it starts.
//!
//! Claude Code keeps the first 4096 UTF-16 units of them and drops the
//! rest, so what matters most goes first and everything stays within
//! [`BUDGET`]. A group's description goes whole or not at all: half of one
//! could say the opposite.

use std::fmt::Write as _;

/// Most UTF-16 units the instructions take, for every client.
pub const BUDGET: usize = 4000;

/// Length as Claude Code counts it.
pub fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// A working group of the agent, as its instructions tell it.
#[derive(Debug, Clone, Default)]
pub struct MyGroup {
    /// Its name.
    pub name: String,
    /// The name the panel shows, if it has one.
    pub shown: Option<String>,
    /// Its description; empty without one.
    pub purpose: String,
    /// Its members, named.
    pub members: Vec<String>,
}

/// How much of a group fits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Detail {
    Name,
    Purpose,
    Members,
}

impl MyGroup {
    fn line(&self, detail: Detail) -> String {
        let mut line = format!("\n- `{}`", self.name);
        if let Some(shown) = &self.shown {
            let _ = write!(line, " (shown as \"{shown}\" in the panel)");
        }
        let purpose = self.purpose.trim_end();
        match purpose {
            "" => line.push_str(": No description."),
            _ if detail == Detail::Name => {
                line.push_str(": read its purpose with list_groups before working in it.");
            }
            d if d.ends_with(['.', '!', '?']) => {
                let _ = write!(line, ": {d}");
            }
            d => {
                let _ = write!(line, ": {d}.");
            }
        }
        if detail == Detail::Members {
            let _ = write!(line, " Members: {}.", self.members.join(", "));
        }
        line
    }
}

const GROUPS: &str = "\n\nYou are in these working groups. Take your part in each as its \
                      description says; list_groups shows them again, with their members, and a \
                      message from the user tells you when they change:";

/// The part about the agent's groups in at most `room` units. Short
/// descriptions go in first, then the members.
fn groups_part(groups: &[MyGroup], room: usize) -> String {
    if groups.is_empty() {
        return String::new();
    }
    let mut details = vec![Detail::Name; groups.len()];
    let length = |details: &[Detail]| {
        units(GROUPS)
            + groups
                .iter()
                .zip(details)
                .map(|(g, d)| units(&g.line(*d)))
                .sum::<usize>()
    };
    if length(&details) > room {
        return format!(
            "\n\nYou are in {} working groups: read their purpose with list_groups before working \
             in any.",
            groups.len()
        );
    }
    let mut order: Vec<usize> = (0..groups.len()).collect();
    order.sort_by_key(|&i| units(&groups[i].purpose));
    for detail in [Detail::Purpose, Detail::Members] {
        for &i in &order {
            // The members alone say nothing: only next to the purpose.
            if detail == Detail::Members && details[i] != Detail::Purpose {
                continue;
            }
            let before = details[i];
            details[i] = detail;
            if length(&details) > room {
                details[i] = before;
            }
        }
    }
    let mut text = GROUPS.to_owned();
    for (group, detail) in groups.iter().zip(details) {
        text.push_str(&group.line(detail));
    }
    text
}

/// The least the groups take: their names.
fn names(groups: &[MyGroup]) -> usize {
    if groups.is_empty() {
        return 0;
    }
    let lines = groups.iter().map(|g| units(&g.line(Detail::Name)));
    units(GROUPS) + lines.sum::<usize>()
}

/// What the instructions are made of, in the order they go. The norms take
/// their room before the descriptions of the groups: those can be looked up.
#[derive(Default)]
pub struct Parts<'a> {
    /// Who the agent is, whom to obey and how to answer.
    pub identity: String,
    /// How messages arrive in this client.
    pub delivery: String,
    /// The agent's role, with its leading blank line; empty without one.
    pub role: String,
    /// The norms of its groups within the room given, with their leading
    /// blank line.
    pub norms: Option<&'a dyn Fn(usize) -> String>,
    /// The agent's groups.
    pub groups: &'a [MyGroup],
    /// How group tasks work; empty without them.
    pub tasks: &'a str,
}

/// The instructions, within [`BUDGET`].
pub fn build(parts: &Parts<'_>) -> String {
    let mut text = format!("{}\n\n{}{}", parts.identity, parts.delivery, parts.role);
    let tasks = match parts.tasks {
        "" => String::new(),
        t => format!("\n\n{t}"),
    };
    let room = BUDGET.saturating_sub(units(&text) + units(&tasks));
    let norms = parts.norms.map_or_else(String::new, |norms| {
        norms(room.saturating_sub(names(parts.groups)))
    });
    text.push_str(&norms);
    text.push_str(&groups_part(parts.groups, room - units(&norms)));
    text.push_str(&tasks);
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(name: &str, purpose: &str, members: usize) -> MyGroup {
        MyGroup {
            name: name.into(),
            shown: None,
            purpose: purpose.into(),
            members: (0..members).map(|i| format!("agent{i} (id-{i})")).collect(),
        }
    }

    #[test]
    fn counts_as_claude_code_does() {
        assert_eq!(units("añ—"), 3);
        assert_eq!(units("😀"), 2);
    }

    #[test]
    fn groups_that_fit_go_whole() {
        let all = [group("ops", "Deploy on Fridays", 2), group("quiet", "", 1)];
        let text = groups_part(&all, 1000);
        assert!(
            text.ends_with(
                "\n- `ops`: Deploy on Fridays. Members: agent0 (id-0), agent1 (id-1).\
                 \n- `quiet`: No description. Members: agent0 (id-0)."
            ),
            "{text}"
        );
        assert_eq!(groups_part(&[], 1000), "");
    }

    #[test]
    fn a_description_goes_whole_or_not_at_all() {
        let long = "Coordinación — revisión de cada entrega. ".repeat(60);
        let short = "Publica los viernes.";
        for room in (0..4000).step_by(7) {
            let all = [group("largo", &long, 30), group("corto", short, 3)];
            let text = groups_part(&all, room);
            assert!(units(&text) <= room.max(120), "{room}: {}", units(&text));
            assert_eq!(
                text.contains("Coordinación"),
                text.contains(long.trim_end()),
                "cut at {room}"
            );
            if text.contains("- `largo`") && !text.contains("Coordinación") {
                assert!(text.contains("- `largo`: read its purpose with list_groups"));
            }
        }
        let text = groups_part(&[group("largo", &long, 1), group("corto", short, 1)], 1000);
        assert!(text.contains(short), "the short one still fits: {text}");
        assert!(text.contains("- `largo`: read its purpose"), "{text}");
    }

    #[test]
    fn too_many_groups_are_only_counted() {
        let all: Vec<MyGroup> = (0..80).map(|i| group(&format!("g{i}"), "x", 1)).collect();
        let text = groups_part(&all, 1000);
        assert!(text.contains("You are in 80 working groups"), "{text}");
    }
}
