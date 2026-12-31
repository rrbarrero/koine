//! What agents propose about who does what: roles and working groups. Only
//! the operator decides, and what was approved becomes the operator's own
//! words for other agents, so a proposal keeps exactly what it would change
//! and from what.

use chrono::{DateTime, Duration, Utc};
use koine_protocol::group::{MAX_DESCRIPTION_BYTES, alias as group_alias, alias_key};
use koine_protocol::{AgentId, AgentIdentity, GroupName, Namespace};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::norm::norm_text;

/// Longest role, for the operator too: it always reaches the agent whole.
pub const MAX_ROLE: usize = 1000;
/// Longest group description an agent proposes, unless the current one is
/// longer already.
pub const MAX_PROPOSED_DESCRIPTION: usize = 1500;
/// Longest reason of a proposal.
pub const MAX_REASON: usize = 300;
/// Longest answer of the operator to one it rejects.
pub const MAX_NOTE: usize = 1000;
/// Most changes in a proposal.
pub const MAX_CHANGES: usize = 10;
/// Most members one change names.
pub const MAX_MEMBERS: usize = 100;
/// Most proposals an agent has open.
pub const MAX_OPEN: usize = 3;
/// Most proposals an agent makes in an hour.
pub const MAX_PER_HOUR: usize = 6;
/// How long a proposal waits for a decision.
pub const LIFE: Duration = Duration::days(7);
/// How long a decided one is kept.
pub const KEEP: Duration = Duration::days(30);
/// How long a rejected one is: the same is not proposed again meanwhile.
pub const KEEP_REJECTED: Duration = Duration::days(365);

/// Why a proposal or a decision is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProposalError {
    /// Bad request data (`400`).
    #[error("{0}")]
    Invalid(String),
    /// Too many (`429`).
    #[error("{0}")]
    TooMany(String),
    /// Nothing with that id (`404`).
    #[error("no proposal {0}")]
    NotFound(String),
    /// No norm with that id (`404`).
    #[error("there is no norm {0}")]
    GoneNorm(String),
    /// Decided already, or out of date (`409`).
    #[error("{0}")]
    Conflict(String),
}

fn invalid<T>(why: impl Into<String>) -> Result<T, ProposalError> {
    Err(ProposalError::Invalid(why.into()))
}

/// One change. Groups go by name and agents by id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Change {
    /// A new group.
    CreateGroup {
        /// Its name.
        group: String,
        /// What it works on.
        #[serde(default)]
        description: String,
        /// Its first members.
        #[serde(default)]
        members: Vec<String>,
    },
    /// The name the panel shows for a group; empty for its own.
    RenameGroup {
        /// The group.
        group: String,
        /// The name shown.
        shown_name: String,
    },
    /// The end of a group.
    DeleteGroup {
        /// The group.
        group: String,
    },
    /// What a group works on.
    DescribeGroup {
        /// The group.
        group: String,
        /// The new description, whole.
        description: String,
    },
    /// New members.
    AddMembers {
        /// The group.
        group: String,
        /// Who.
        members: Vec<String>,
    },
    /// Members that leave.
    RemoveMembers {
        /// The group.
        group: String,
        /// Who.
        members: Vec<String>,
    },
    /// What an agent does; empty for no role.
    SetRole {
        /// The agent.
        agent: String,
        /// The new role, whole.
        role: String,
    },
    /// A new norm of a group.
    AddNorm {
        /// The group.
        group: String,
        /// The norm.
        text: String,
    },
    /// Another text for a norm.
    RewordNorm {
        /// The group.
        group: String,
        /// The norm's id.
        norm: String,
        /// The new text, whole.
        text: String,
    },
    /// The end of a norm.
    RemoveNorm {
        /// The group.
        group: String,
        /// The norm's id.
        norm: String,
    },
}

/// Length of a text in characters, as browsers and clients count them
/// (UTF-16 units).
pub fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Refuses a text over `max` characters, saying what to do about it.
pub fn fits(what: &str, value: &str, max: usize) -> Result<(), ProposalError> {
    let sent = length(value);
    if sent > max {
        return invalid(format!(
            "{what} has {sent} characters and at most {max} are allowed: shorten it (short lines, \
             one fact each, without explanations or what is no longer true); do not split it in \
             several proposals"
        ));
    }
    Ok(())
}

/// Checks a text that becomes instructions: readable and in bounds.
/// Invisible characters pass, and the panel shows them; control characters
/// have no use here and are refused.
pub fn text(what: &str, value: &str, max: usize) -> Result<String, ProposalError> {
    let value = value.replace("\r\n", "\n");
    let value = value.trim();
    fits(what, value, max)?;
    if value
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return invalid(format!("{what} has control characters"));
    }
    Ok(value.to_owned())
}

fn norm_id(id: &str) -> Result<String, ProposalError> {
    text("the norm's id", id, 64)
}

fn group_name(name: &str) -> Result<String, ProposalError> {
    GroupName::parse(name.trim())
        .map(|g| g.to_string())
        .map_err(|e| ProposalError::Invalid(e.to_string()))
}

fn agents(list: &[String], needed: bool) -> Result<Vec<String>, ProposalError> {
    let mut out: Vec<String> = list
        .iter()
        .map(|a| {
            let id = AgentId::parse(a.trim()).map_err(|e| ProposalError::Invalid(e.to_string()))?;
            if id.is_operator() {
                return invalid("the operator is not an agent of a group");
            }
            Ok(id.to_string())
        })
        .collect::<Result<_, _>>()?;
    out.sort();
    out.dedup();
    if needed && out.is_empty() {
        return invalid("name at least one member");
    }
    if out.len() > MAX_MEMBERS {
        return invalid(format!("at most {MAX_MEMBERS} members at a time"));
    }
    Ok(out)
}

impl Change {
    /// The same change with its texts and names checked and in one form.
    pub fn checked(&self) -> Result<Self, ProposalError> {
        let description = |d: &str| {
            let d = text("the description", d, MAX_DESCRIPTION_BYTES)?;
            if d.len() > MAX_DESCRIPTION_BYTES {
                return invalid(format!(
                    "the description has {} bytes and at most {MAX_DESCRIPTION_BYTES} are allowed",
                    d.len()
                ));
            }
            Ok(d)
        };
        Ok(match self {
            Self::CreateGroup {
                group,
                description: d,
                members,
            } => Self::CreateGroup {
                group: group_name(group)?,
                description: description(d)?,
                members: agents(members, false)?,
            },
            Self::RenameGroup { group, shown_name } => {
                let group = group_name(group)?;
                let shown = group_alias(shown_name)
                    .map_err(ProposalError::Invalid)?
                    .filter(|a| alias_key(a) != group)
                    .unwrap_or_default()
                    .to_owned();
                Self::RenameGroup {
                    group,
                    shown_name: shown,
                }
            }
            Self::DeleteGroup { group } => Self::DeleteGroup {
                group: group_name(group)?,
            },
            Self::DescribeGroup {
                group,
                description: d,
            } => Self::DescribeGroup {
                group: group_name(group)?,
                description: description(d)?,
            },
            Self::AddMembers { group, members } => Self::AddMembers {
                group: group_name(group)?,
                members: agents(members, true)?,
            },
            Self::RemoveMembers { group, members } => Self::RemoveMembers {
                group: group_name(group)?,
                members: agents(members, true)?,
            },
            Self::SetRole { agent, role } => Self::SetRole {
                agent: agents(std::slice::from_ref(agent), true)?.remove(0),
                role: text("the role", role, MAX_ROLE)?,
            },
            Self::AddNorm { group, text } => Self::AddNorm {
                group: group_name(group)?,
                text: norm_text(text)?,
            },
            Self::RewordNorm { group, norm, text } => Self::RewordNorm {
                group: group_name(group)?,
                norm: norm_id(norm)?,
                text: norm_text(text)?,
            },
            Self::RemoveNorm { group, norm } => Self::RemoveNorm {
                group: group_name(group)?,
                norm: norm_id(norm)?,
            },
        })
    }

    /// The kind's name, as in the API.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::CreateGroup { .. } => "create_group",
            Self::RenameGroup { .. } => "rename_group",
            Self::DeleteGroup { .. } => "delete_group",
            Self::DescribeGroup { .. } => "describe_group",
            Self::AddMembers { .. } => "add_members",
            Self::RemoveMembers { .. } => "remove_members",
            Self::SetRole { .. } => "set_role",
            Self::AddNorm { .. } => "add_norm",
            Self::RewordNorm { .. } => "reword_norm",
            Self::RemoveNorm { .. } => "remove_norm",
        }
    }

    /// What it is about: `group:<name>`, `role:<agent>`, `norms:<group>` for
    /// a new norm or `norm:<group>/<id>`.
    pub fn subject(&self) -> String {
        match self {
            Self::CreateGroup { group, .. }
            | Self::RenameGroup { group, .. }
            | Self::DeleteGroup { group }
            | Self::DescribeGroup { group, .. }
            | Self::AddMembers { group, .. }
            | Self::RemoveMembers { group, .. } => format!("group:{group}"),
            Self::SetRole { agent, .. } => format!("role:{agent}"),
            Self::AddNorm { group, .. } => format!("norms:{group}"),
            Self::RewordNorm { group, norm, .. } | Self::RemoveNorm { group, norm } => {
                format!("norm:{group}/{norm}")
            }
        }
    }

    /// Whether it is about the norms of a group.
    pub fn is_norm(&self) -> bool {
        matches!(
            self,
            Self::AddNorm { .. } | Self::RewordNorm { .. } | Self::RemoveNorm { .. }
        )
    }

    /// The group it changes.
    pub fn group(&self) -> Option<&str> {
        match self {
            Self::CreateGroup { group, .. }
            | Self::RenameGroup { group, .. }
            | Self::DeleteGroup { group }
            | Self::DescribeGroup { group, .. }
            | Self::AddMembers { group, .. }
            | Self::RemoveMembers { group, .. }
            | Self::AddNorm { group, .. }
            | Self::RewordNorm { group, .. }
            | Self::RemoveNorm { group, .. } => Some(group),
            Self::SetRole { .. } => None,
        }
    }

    /// The agents it names.
    pub fn agents(&self) -> Vec<&str> {
        match self {
            Self::CreateGroup { members, .. }
            | Self::AddMembers { members, .. }
            | Self::RemoveMembers { members, .. } => members.iter().map(String::as_str).collect(),
            Self::SetRole { agent, .. } => vec![agent],
            _ => Vec::new(),
        }
    }
}

/// Keeps what agents propose short: a description up to
/// [`MAX_PROPOSED_DESCRIPTION`], or no longer than the one it replaces.
pub fn check_length(change: &Change, before: &Before) -> Result<(), ProposalError> {
    let (group, description) = match change {
        Change::CreateGroup {
            group, description, ..
        }
        | Change::DescribeGroup { group, description } => (group, description),
        _ => return Ok(()),
    };
    let now = before.description.as_deref().map_or(0, length);
    fits(
        &format!("the description of {group}"),
        description,
        MAX_PROPOSED_DESCRIPTION.max(now),
    )
}

/// Checks the changes of one proposal, together.
pub fn check_changes(changes: &[Change]) -> Result<Vec<Change>, ProposalError> {
    if changes.is_empty() {
        return invalid("propose at least one change");
    }
    if changes.len() > MAX_CHANGES {
        return invalid(format!("at most {MAX_CHANGES} changes in a proposal"));
    }
    let checked: Vec<Change> = changes
        .iter()
        .map(Change::checked)
        .collect::<Result<_, _>>()?;
    if checked.len() > 1
        && checked
            .iter()
            .any(|c| matches!(c, Change::DeleteGroup { .. }))
    {
        return invalid("deleting a group goes alone in its proposal");
    }
    for (i, c) in checked.iter().enumerate() {
        for other in &checked[..i] {
            if other.subject() != c.subject() {
                continue;
            }
            // Several norms of a group may be new at once.
            if matches!(c, Change::AddNorm { .. }) {
                continue;
            }
            if c.is_norm() {
                return invalid(format!("two changes for {}", c.subject()));
            }
            if other.kind() == c.kind() {
                return invalid(format!("{} twice for {}", c.kind(), c.subject()));
            }
            if matches!(other, Change::CreateGroup { .. })
                || matches!(c, Change::CreateGroup { .. })
            {
                return invalid(
                    "a new group takes its description and members in create_group itself; \
                     propose the rest once it exists",
                );
            }
            if let (Change::AddMembers { members: a, .. }, Change::RemoveMembers { members: b, .. })
            | (Change::RemoveMembers { members: a, .. }, Change::AddMembers { members: b, .. }) =
                (other, c)
                && a.iter().any(|m| b.contains(m))
            {
                return invalid("an agent cannot be added and removed at once");
            }
        }
    }
    Ok(checked)
}

/// A task that would be left without its group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenTask {
    /// Its id.
    pub id: String,
    /// Its title.
    pub title: String,
}

/// What a change replaces, as it is at some moment: only what the change is
/// about, so other edits do not make it out of date.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Before {
    /// Why it cannot be applied as it is: a group or an agent is gone, or
    /// the new group exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// The group's description (describe, delete).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The name shown; empty for its own (rename).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown_name: Option<String>,
    /// Every member (delete), or those named that are members now (add,
    /// remove).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub members: Option<Vec<String>>,
    /// The group's coordinator (delete).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordinator: Option<String>,
    /// The group's substitute (delete).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub substitute: Option<String>,
    /// Its tasks that are not over (delete).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_tasks: Option<Vec<OpenTask>>,
    /// The agent's role; empty for none (role).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// The norm's text (reword, remove).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub norm: Option<String>,
}

impl Before {
    /// Whether `change` would leave everything as it is.
    pub fn is_already(&self, change: &Change) -> bool {
        match change {
            Change::CreateGroup { .. }
            | Change::DeleteGroup { .. }
            | Change::AddNorm { .. }
            | Change::RemoveNorm { .. } => false,
            Change::RewordNorm { text, .. } => self.norm.as_ref() == Some(text),
            Change::RenameGroup { shown_name, .. } => self.shown_name.as_ref() == Some(shown_name),
            Change::DescribeGroup { description, .. } => {
                self.description.as_ref() == Some(description)
            }
            Change::AddMembers { members, .. } => self.members.as_ref() == Some(members),
            Change::RemoveMembers { .. } => self.members.as_ref().is_some_and(Vec::is_empty),
            Change::SetRole { role, .. } => self.role.as_ref() == Some(role),
        }
    }
}

/// A fingerprint of what the operator saw, to decide on exactly that.
pub fn version(now: &[Before]) -> String {
    let json = serde_json::to_vec(now).expect("plain data");
    hex::encode(Sha256::digest(json))[..16].to_owned()
}

/// Where a proposal stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Waiting for the operator.
    Open,
    /// Applied, as it was or edited.
    Approved,
    /// Refused by the operator.
    Rejected,
    /// The same agent made another about the same.
    Replaced,
    /// Taken back by its agent, or closed because the agent was disabled.
    Withdrawn,
    /// Nobody decided in time.
    Expired,
}

impl State {
    /// Its name in storage and in the API.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Replaced => "replaced",
            Self::Withdrawn => "withdrawn",
            Self::Expired => "expired",
        }
    }
}

/// A change and what it replaced when it was proposed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// The change.
    #[serde(flatten)]
    pub change: Change,
    /// What was there.
    pub before: Before,
}

/// What an agent proposes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    /// `pr-` and eight digits.
    pub id: String,
    /// Who proposes, as its token says.
    pub agent: AgentIdentity,
    /// Why, in the agent's words.
    pub reason: String,
    /// What.
    pub items: Vec<Item>,
    /// Where it stands.
    pub state: State,
    /// When it was made.
    pub created_at: DateTime<Utc>,
    /// Until when it waits.
    pub expires_at: DateTime<Utc>,
    /// When it stopped waiting.
    #[serde(default)]
    pub decided_at: Option<DateTime<Utc>>,
    /// The administrator who decided.
    #[serde(default)]
    pub decided_by: Option<String>,
    /// The operator's reason to refuse it.
    #[serde(default)]
    pub note: Option<String>,
    /// What the operator approved instead, when edited.
    #[serde(default)]
    pub edited: Option<Vec<Change>>,
}

impl Proposal {
    /// A new one, with changes already checked.
    pub fn new(
        id: String,
        agent: AgentIdentity,
        reason: String,
        items: Vec<Item>,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            id,
            agent,
            reason,
            items,
            state: State::Open,
            created_at: now,
            expires_at: now + LIFE,
            decided_at: None,
            decided_by: None,
            note: None,
            edited: None,
        }
    }

    /// Where the changes apply.
    pub fn namespace(&self) -> &Namespace {
        self.agent.namespace()
    }

    /// The changes as proposed.
    pub fn changes(&self) -> Vec<Change> {
        self.items.iter().map(|i| i.change.clone()).collect()
    }

    /// Whether it is about something `other` is about. New norms are not:
    /// one does not take the place of another that waits.
    pub fn overlaps(&self, other: &[Change]) -> bool {
        self.items
            .iter()
            .filter(|i| !matches!(i.change, Change::AddNorm { .. }))
            .any(|i| other.iter().any(|c| c.subject() == i.change.subject()))
    }

    /// Whether what it replaces changed since: `now` is what is there.
    pub fn out_of_date(&self, now: &[Before]) -> bool {
        self.items.len() != now.len()
            || self
                .items
                .iter()
                .zip(now)
                .any(|(i, n)| i.before != *n || n.problem.is_some())
    }

    /// The operator's version of its changes: some may be left out and
    /// their texts and members changed, but not what they are about.
    pub fn edit(&self, changes: &[Change]) -> Result<Vec<Change>, ProposalError> {
        let checked = check_changes(changes)?;
        for c in &checked {
            let like = |o: &Change| o.kind() == c.kind() && o.subject() == c.subject();
            let proposed = self.items.iter().filter(|i| like(&i.change)).count();
            if checked.iter().filter(|o| like(o)).count() > proposed {
                return invalid(format!(
                    "{} for {} is not in the proposal",
                    c.kind(),
                    c.subject()
                ));
            }
        }
        Ok(checked)
    }

    /// `<id> <kind> <subject>, ...`, for the audit trail: never the texts.
    pub fn summary(&self) -> String {
        let what: Vec<String> = self
            .items
            .iter()
            .map(|i| format!("{} {}", i.change.kind(), i.change.subject()))
            .collect();
        format!("{} {}", self.id, what.join(", "))
    }
}

/// An agent's role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Role {
    /// Whose.
    pub agent: AgentIdentity,
    /// What it does, in the operator's words.
    pub text: String,
    /// Since when.
    pub updated_at: DateTime<Utc>,
    /// The administrator who set or approved it.
    pub updated_by: String,
}

/// A new proposal id.
pub fn new_id() -> String {
    format!("pr-{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn role(agent: &str, role: &str) -> Change {
        Change::SetRole {
            agent: agent.into(),
            role: role.into(),
        }
    }

    fn describe(group: &str, d: &str) -> Change {
        Change::DescribeGroup {
            group: group.into(),
            description: d.into(),
        }
    }

    fn members(add: bool, group: &str, who: &[&str]) -> Change {
        let (group, members) = (group.into(), who.iter().map(|s| (*s).into()).collect());
        if add {
            Change::AddMembers { group, members }
        } else {
            Change::RemoveMembers { group, members }
        }
    }

    fn create(group: &str) -> Change {
        Change::CreateGroup {
            group: group.into(),
            description: String::new(),
            members: vec![],
        }
    }

    #[test]
    fn changes_are_checked_and_put_in_one_form() {
        let ok = check_changes(&[
            role("ann", "  Deploys.\r\nNever codes. "),
            members(true, "ops", &["bob", "ann", "bob"]),
        ])
        .unwrap();
        assert_eq!(ok[0], role("ann", "Deploys.\nNever codes."));
        assert_eq!(ok[1], members(true, "ops", &["ann", "bob"]));
        let long = "x".repeat(MAX_ROLE + 1);
        for bad in [
            vec![],
            vec![role("ann", "x"); 11],
            vec![role("ann", "a"), role("ann", "b")],
            vec![role("ann", &long)],
            vec![role("ann", "bell \u{7}")],
            vec![role("ann", "\u{1b}[31mred")],
            vec![role("operator", "x")],
            vec![role("no spaces", "x")],
            vec![members(true, "ops", &[])],
            vec![
                members(true, "ops", &["ann"]),
                members(false, "ops", &["ann"]),
            ],
            vec![create("ops"), describe("ops", "x")],
            vec![describe("ops", "x"), create("ops")],
        ] {
            assert!(check_changes(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn deleting_a_group_goes_alone() {
        let delete = Change::DeleteGroup {
            group: "ops".into(),
        };
        assert!(check_changes(std::slice::from_ref(&delete)).is_ok());
        for other in [role("ann", "x"), describe("web", "x"), create("new")] {
            assert!(check_changes(&[other, delete.clone()]).is_err());
        }
    }

    #[test]
    fn agents_keep_descriptions_short_or_make_them_shorter() {
        let now = |n: usize| Before {
            description: Some("x".repeat(n)),
            ..Before::default()
        };
        let new = |n: usize| describe("ops", &"y".repeat(n));
        assert!(check_length(&new(1500), &now(10)).is_ok());
        assert!(check_length(&new(1501), &now(1500)).is_err());
        assert!(check_length(&new(2999), &now(3000)).is_ok(), "shorter");
        assert!(check_length(&new(3001), &now(3000)).is_err());
        let e = check_length(&new(1600), &now(0)).unwrap_err().to_string();
        assert!(e.contains("1600") && e.contains("1500") && e.contains("shorten"));
    }

    #[test]
    fn a_role_is_counted_in_characters_not_bytes() {
        assert!(role("ann", &"ñ".repeat(MAX_ROLE)).checked().is_ok());
        let e = role("ann", &"ñ".repeat(MAX_ROLE + 1))
            .checked()
            .unwrap_err();
        assert!(e.to_string().contains("1001"), "{e}");
    }

    #[test]
    fn invisible_characters_pass_to_be_shown() {
        let c = role("ann", "a\u{202e}b\u{200b}").checked().unwrap();
        assert_eq!(c, role("ann", "a\u{202e}b\u{200b}"));
    }

    fn proposal(changes: &[Change]) -> Proposal {
        let items = changes
            .iter()
            .map(|c| Item {
                change: c.clone(),
                before: Before::default(),
            })
            .collect();
        Proposal::new(
            "pr-1".into(),
            AgentIdentity::parse("team:ann").unwrap(),
            "why".into(),
            items,
            DateTime::UNIX_EPOCH,
        )
    }

    #[test]
    fn an_edit_changes_texts_but_not_what_it_is_about() {
        let p = proposal(&[role("ann", "a"), describe("ops", "b")]);
        assert!(p.edit(&[role("ann", "better")]).is_ok(), "one left out");
        for bad in [vec![], vec![role("bob", "a")], vec![create("ops")]] {
            assert!(p.edit(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn only_what_it_is_about_makes_it_out_of_date() {
        let p = proposal(&[role("ann", "a")]);
        assert!(!p.out_of_date(&[Before::default()]));
        let changed = Before {
            role: Some("other".into()),
            ..Before::default()
        };
        assert!(p.out_of_date(std::slice::from_ref(&changed)));
        assert_ne!(version(&[Before::default()]), version(&[changed]));
        assert!(p.overlaps(&[role("ann", "z")]) && !p.overlaps(&[role("bob", "z")]));
    }

    #[test]
    fn a_change_that_changes_nothing_is_noticed() {
        let now = Before {
            role: Some("a".into()),
            members: Some(vec!["ann".into()]),
            ..Before::default()
        };
        assert!(now.is_already(&role("ann", "a")) && !now.is_already(&role("ann", "b")));
        assert!(now.is_already(&members(true, "ops", &["ann"])));
        assert!(!now.is_already(&members(true, "ops", &["ann", "bob"])));
        assert!(!now.is_already(&members(false, "ops", &["ann"])));
    }

    #[test]
    fn the_summary_never_has_the_texts() {
        let s = proposal(&[role("ann", "secret plan")]).summary();
        assert_eq!(s, "pr-1 set_role role:ann");
    }
}
