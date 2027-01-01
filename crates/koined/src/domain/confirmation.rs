//! The record of what agents asked confirmation for, to make them ask less
//! without losing control. Always approved is not the same as safe: a
//! suggestion is only text for the operator, and never for what is risky.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use koine_protocol::confirmation::{ANY, Form, HIDDEN, Left, Shape, Why};
use serde::{Deserialize, Serialize};

/// Times a command must have been approved before a rule is suggested.
pub const ENOUGH: usize = 5;

/// What is kept of each confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keep {
    /// The command, with its secrets covered.
    Full,
    /// Only the group of similar commands.
    Groups,
    /// Nothing.
    Off,
}

impl std::str::FromStr for Keep {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "full" => Ok(Self::Full),
            "groups" => Ok(Self::Groups),
            "off" => Ok(Self::Off),
            _ => Err("expected full, groups or off".into()),
        }
    }
}

/// How a confirmation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// It waits for the operator.
    Waiting,
    /// Approved in the panel or the app.
    Approved,
    /// Denied there.
    Denied,
    /// Nobody answered in time.
    Expired,
    /// It was, or had to be, answered in the client.
    InClient,
}

/// One confirmation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Confirmation {
    /// The request's id, or one of its own.
    pub id: String,
    /// `<namespace>:<agent>`.
    pub agent: String,
    /// When it was asked.
    pub at: DateTime<Utc>,
    /// Until when the client waits for the panel.
    #[serde(default)]
    pub expires_at: Option<DateTime<Utc>>,
    /// Client that asked.
    pub client: String,
    /// Host of the agent.
    #[serde(default)]
    pub host: String,
    /// Its directory, without the owner's name.
    #[serde(default)]
    pub cwd: String,
    /// Client tool or permission name.
    pub tool: String,
    /// The command or paths, covered; empty when not kept.
    #[serde(default)]
    pub command: String,
    /// Group, forms and risk.
    #[serde(flatten)]
    pub shape: Shape,
    /// Why the client asks.
    pub why: Why,
    /// Why it stayed in the client.
    #[serde(default)]
    pub left: Option<Left>,
    /// How it ended.
    pub outcome: Outcome,
    /// The administrator who answered.
    #[serde(default)]
    pub decided_by: Option<String>,
    /// When it ended.
    #[serde(default)]
    pub ended_at: Option<DateTime<Utc>>,
    /// Nobody answered it and its client did not run it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_run: bool,
    /// When the operator last asked the agent to try again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retried_at: Option<DateTime<Utc>>,
    /// The call it is about, in the client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
    /// It is a prompt in the client's terminal: only Yes or No reaches it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prompt: bool,
    /// The later request for the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub again: Option<String>,
    /// The command kept is not whole: longer than what is kept, or cut by
    /// the bridge before it arrived.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
    /// What the operator said when answering it, secrets covered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The operator asked an agent to make it stop asking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<FixAsked>,
    /// Its place in the order the record received them; kept by the store,
    /// not in the document.
    #[serde(skip)]
    pub seq: i64,
}

/// The operator cleared what was over in a list: what the screen showed,
/// within its filter. Hides, never deletes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmationClear {
    /// `cc-…`.
    pub id: String,
    /// When it was cleared.
    pub at: DateTime<Utc>,
    /// Administrator.
    pub by: String,
    /// When the list it cleared was read.
    pub painted: DateTime<Utc>,
    /// The last confirmation that list could hold ([`Confirmation::seq`]).
    pub mark: i64,
    /// Only this agent's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Only those asked from then (the period on screen).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<DateTime<Utc>>,
    /// Only those whose command holds this (any case).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    /// One row: this tool and command exactly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// With `tool`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// One row with no command: this request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

impl ConfirmationClear {
    /// Whether it is one row's ("Done"), not a whole list's.
    pub fn is_row(&self) -> bool {
        self.command.is_some() || self.request.is_some()
    }

    /// Whether it hides `c`: one the list could show, over by the time it
    /// was read, within its filter. What waits never goes.
    pub fn hides(&self, c: &Confirmation) -> bool {
        if c.seq > self.mark || c.outcome == Outcome::Waiting {
            return false;
        }
        let over = c
            .ended_at
            .or(c.expires_at)
            .is_none_or(|end| end <= self.painted);
        over && self.agent.as_ref().is_none_or(|a| *a == c.agent)
            && self.since.is_none_or(|s| c.at >= s)
            && self
                .search
                .as_ref()
                .is_none_or(|q| c.command.to_lowercase().contains(&q.to_lowercase()))
            && self.tool.as_ref().is_none_or(|t| *t == c.tool)
            && self.command.as_ref().is_none_or(|k| *k == c.command)
            && self.request.as_ref().is_none_or(|r| *r == c.id)
    }
}

/// An agent the operator let read the whole record, since when and by
/// whom: given by asking it to fix requests, taken back from the panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmationReader {
    /// `<namespace>:<agent>`.
    pub agent: String,
    /// Since when it may read.
    pub since: DateTime<Utc>,
    /// Administrator who gave it.
    pub by: String,
}

/// Who was asked to fix a confirmation, by whom and when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixAsked {
    /// `<namespace>:<agent>` asked.
    pub to: String,
    /// When.
    pub at: DateTime<Utc>,
    /// Administrator who asked.
    pub by: String,
}

impl Confirmation {
    /// Whether the operator said No with a reason to a prompt in a terminal,
    /// where only the No arrives.
    #[must_use]
    pub fn owes_reason(&self) -> bool {
        self.prompt && self.outcome == Outcome::Denied && self.reason.is_some()
    }

    /// How it stands at `now`: what nobody answered in time expired then.
    #[must_use]
    pub fn at_time(mut self, now: DateTime<Utc>) -> Self {
        if self.outcome == Outcome::Waiting
            && let Some(end) = self.expires_at.filter(|e| *e <= now)
        {
            self.outcome = Outcome::Expired;
            self.ended_at = Some(end);
        }
        self
    }

    /// Seconds it waited, once it ended in the panel.
    pub fn waited_secs(&self) -> Option<i64> {
        self.ended_at.map(|e| (e - self.at).num_seconds().max(0))
    }
}

/// What the operator may do about a group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Suggestion {
    /// They do not reach the panel: manage the agents' conversations.
    Manage {
        /// Whose.
        agents: Vec<String>,
    },
    /// A line for the agents' roles.
    Habit {
        /// Whose.
        agents: Vec<String>,
        /// The line.
        line: String,
    },
    /// Rules to copy, each for one exact command.
    Rules {
        /// Client they are for.
        client: String,
        /// File they go in.
        file: String,
        /// Where in it.
        place: String,
        /// The rules.
        rules: Vec<String>,
    },
    /// Nothing, and why.
    Nothing {
        /// `risky`, `few`, `denied`, `varies`, `covered`, `not_known` or
        /// `client`.
        because: &'static str,
    },
}

/// The habit that lets an existing rule match, for the form that breaks it
/// most.
fn habit(forms: &BTreeMap<Form, usize>) -> Option<&'static str> {
    let (form, _) = forms
        .iter()
        .max_by_key(|(form, n)| (**n, std::cmp::Reverse(**form)))?;
    Some(match form {
        Form::Chained | Form::SeveralLines => {
            "Run commands one at a time, without `&&`, `;` or several lines."
        }
        Form::Piped => {
            "Run commands without pipes; use the command's own options to shorten output."
        }
        Form::Redirected => "Run commands without `>`, `<` or `2>&1`.",
        Form::Substitution => "Run commands without `$(...)`: get the value first, then write it.",
        Form::Variable => "Write values in commands instead of `$VARIABLES`.",
        Form::Braces => "Run commands without `{...}` or `( ... )`.",
        Form::EnvPrefix => "Do not set variables before a command or use `env`.",
        Form::ProgramPath => "Call programs by their name, not by their path.",
        Form::OpenQuote => "Close the quotes in commands.",
        Form::EmbeddedText => "Do not put text for a command inside it with `<<`: write a file.",
    })
}

/// What to do about `all`, the confirmations of one group and client.
pub fn suggest(all: &[&Confirmation]) -> Suggestion {
    let agents = |f: &dyn Fn(&Confirmation) -> bool| -> Vec<String> {
        let set: BTreeSet<&str> = all
            .iter()
            .filter(|c| f(c))
            .map(|c| c.agent.as_str())
            .collect();
        set.into_iter().map(str::to_owned).collect()
    };
    let nothing = |because| Suggestion::Nothing { because };
    let count = |f: &dyn Fn(&Confirmation) -> bool| all.iter().filter(|c| f(c)).count();
    let unmanaged = |c: &Confirmation| c.left == Some(Left::NotManaged);
    // Before anything else: nobody can judge what does not arrive.
    if count(&unmanaged) * 2 > all.len() {
        return Suggestion::Manage {
            agents: agents(&unmanaged),
        };
    }
    let broken = |c: &Confirmation| c.why == Why::BrokenByForm;
    if count(&broken) * 2 > all.len() {
        let mut forms: BTreeMap<Form, usize> = BTreeMap::new();
        for c in all.iter().filter(|c| broken(c)) {
            for f in &c.shape.forms {
                *forms.entry(*f).or_default() += 1;
            }
        }
        if let Some(line) = habit(&forms) {
            return Suggestion::Habit {
                agents: agents(&broken),
                line: line.to_owned(),
            };
        }
    }
    if all
        .iter()
        .any(|c| c.shape.risky || matches!(c.why, Why::OutsideSandbox | Why::Network))
    {
        return nothing("risky");
    }
    if count(&|c| c.outcome == Outcome::Denied) > 0 {
        return nothing("denied");
    }
    // Only rules whose form is known for certain.
    if all.iter().any(|c| c.client != "antigravity") {
        return nothing("client");
    }
    if count(&|c| c.outcome == Outcome::Approved) < ENOUGH {
        return nothing("few");
    }
    if all.iter().any(|c| c.why != Why::NoRule) {
        return nothing("not_known");
    }
    // A rule allows whatever starts like it, so only for commands approved
    // often exactly as they are: never for what they have in common.
    let mut exact: BTreeMap<&str, usize> = BTreeMap::new();
    for c in all {
        if c.outcome == Outcome::Approved && c.shape.forms.is_empty() {
            *exact.entry(c.command.as_str()).or_default() += 1;
        }
    }
    exact.retain(|command, n| *n >= ENOUGH && !command.is_empty());
    if exact.is_empty() {
        return nothing("varies");
    }
    exact.retain(|command, _| {
        !command.contains(HIDDEN)
            && !command.contains(ANY)
            && !command.contains(['~', '…', '"', '\'', '\\', '(', ')', '*'])
    });
    if exact.is_empty() {
        return nothing("covered");
    }
    Suggestion::Rules {
        client: "antigravity".into(),
        file: "~/.gemini/antigravity-cli/settings.json".into(),
        place: "permissions.allow".into(),
        rules: exact
            .keys()
            .map(|command| format!("command({command})"))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use koine_protocol::confirmation::shape;

    fn one(command: &str, why: Why, outcome: Outcome) -> Confirmation {
        Confirmation {
            id: "x".into(),
            agent: "team:ann".into(),
            at: DateTime::UNIX_EPOCH,
            expires_at: Some(DateTime::UNIX_EPOCH + chrono::Duration::seconds(60)),
            client: "antigravity".into(),
            host: String::new(),
            cwd: String::new(),
            tool: "run_command".into(),
            command: command.into(),
            shape: shape("run_command", Some(command)),
            why,
            left: None,
            outcome,
            decided_by: None,
            ended_at: None,
            not_run: false,
            retried_at: None,
            call: None,
            prompt: false,
            again: None,
            asked: None,
            reason: None,
            seq: 0,
            cut: false,
        }
    }

    fn times(n: usize, c: &Confirmation) -> Vec<Confirmation> {
        vec![c.clone(); n]
    }

    fn said(all: &[Confirmation]) -> Suggestion {
        suggest(&all.iter().collect::<Vec<_>>())
    }

    fn because(all: &[Confirmation]) -> &'static str {
        match said(all) {
            Suggestion::Nothing { because } => because,
            other => panic!("{other:?}"),
        }
    }

    use Outcome::{Approved, Denied, InClient, Waiting};

    #[test]
    fn a_rule_is_for_the_exact_command_approved_often() {
        let test = one("cargo test -p koined", Why::NoRule, Approved);
        let Suggestion::Rules { rules, .. } = said(&times(5, &test)) else {
            panic!("no rule");
        };
        assert_eq!(rules, ["command(cargo test -p koined)"]);
        assert_eq!(because(&times(4, &test)), "few");
        // The same group, each one different: a prefix would allow others.
        let each: Vec<_> = (0..9)
            .map(|i| one(&format!("cargo test -p c{i}"), Why::NoRule, Approved))
            .collect();
        assert_eq!(because(&each), "varies");
    }

    #[test]
    fn nothing_risky_denied_or_unclear_gets_a_rule() {
        for command in [
            "git push",
            "rm a",
            "env ls",
            "sudo ls",
            "python3 a.py",
            "sh x",
            "xargs ls",
            "node a.js",
            "npm run x",
        ] {
            let c = one(command, Why::NoRule, Approved);
            assert_eq!(because(&times(9, &c)), "risky", "{command}");
        }
        let c = one("ls", Why::OutsideSandbox, Approved);
        assert_eq!(because(&times(9, &c)), "risky");
        let mut all = times(9, &one("ls", Why::NoRule, Approved));
        all.push(one("ls", Why::NoRule, Denied));
        assert_eq!(because(&all), "denied");
        assert_eq!(
            because(&times(9, &one("ls", Why::Unknown, Approved))),
            "not_known"
        );
        let hidden = one("cat [hidden]", Why::NoRule, Approved);
        assert_eq!(because(&times(9, &hidden)), "covered");
        let mut codex = one("ls", Why::NoRule, Approved);
        for client in ["codex", "opencode", ""] {
            codex.client = client.into();
            assert_eq!(because(&times(9, &codex)), "client");
            assert_eq!(because(&times(1, &codex)), "client");
        }
    }

    #[test]
    fn a_rule_that_exists_asks_for_a_habit() {
        let c = one("cd a && cargo test", Why::BrokenByForm, Approved);
        let Suggestion::Habit { agents, line } = said(&times(2, &c)) else {
            panic!("no habit");
        };
        assert_eq!(agents, ["team:ann"]);
        assert!(line.contains("one at a time"), "{line}");
    }

    #[test]
    fn what_does_not_arrive_comes_first() {
        let mut c = one("rm x", Why::BrokenByForm, InClient);
        c.left = Some(Left::NotManaged);
        assert_eq!(
            said(&times(2, &c)),
            Suggestion::Manage {
                agents: vec!["team:ann".into()]
            }
        );
    }

    #[test]
    fn nobody_answering_is_expired_from_then_on() {
        let at = |s: i64| DateTime::UNIX_EPOCH + chrono::Duration::seconds(s);
        let c = one("ls", Why::NoRule, Waiting);
        assert_eq!(c.clone().at_time(at(59)).outcome, Waiting);
        let c = c.at_time(at(900));
        assert_eq!((c.outcome, c.waited_secs()), (Outcome::Expired, Some(60)));
    }
}
