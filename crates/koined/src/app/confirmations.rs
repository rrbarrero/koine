//! Records each confirmation agents ask for and how it ends, and adds it up
//! for the operator. Recording never stands in the way of an approval: a
//! failure here only loses an entry.

pub mod unanswered;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use chrono::{DateTime, Duration, Utc};
use koine_protocol::approval::{
    ApprovalRequest, MAX_IDENTIFIER, MAX_REASON, MAX_SUMMARY, PUSH_TOOL,
};
use koine_protocol::confirmation::{
    ConfirmationReport, Form, Left, MAX_COMMAND, MAX_GROUP, Shape, Unanswered, Why, cover,
    cover_path, cover_whole, shape,
};
use koine_protocol::{AgentIdentity, MessageId};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use super::live::LiveCards;
use crate::domain::confirmation::{Confirmation, ConfirmationClear, Keep, Outcome, suggest};
use crate::ports::{Clock, ConfirmationStore, StoreError};

/// Most confirmations kept, whatever their age.
const MAX_ROWS: u32 = 20_000;
/// Groups listed.
const MAX_GROUPS: usize = 100;
/// Confirmations of a group listed.
const MAX_LISTED: usize = 200;
/// Most confirmations [`Confirmations::list`] returns.
const MAX_ALL: usize = 500;
/// Most distinct commands [`Confirmations::grouped`] returns.
const MAX_DISTINCT: usize = 2000;
/// How long after a bridge asks what is managed its request arrives, if it
/// is going to.
pub const FOLLOWS: std::time::Duration = std::time::Duration::from_secs(10);

/// Why a report is refused.
#[derive(Debug, thiserror::Error)]
pub enum ConfirmationError {
    /// Bad data (`400`).
    #[error("{0}")]
    Invalid(&'static str),
    /// Storage failed (`500`).
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// What the operator asks to see.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    /// Days back, at most those kept.
    pub days: Option<i64>,
    /// `<namespace>:<agent>`.
    pub agent: Option<String>,
    /// Client.
    pub client: Option<String>,
    /// With those the operator cleared, marked.
    pub cleared: bool,
}

/// What the operator clears: the list as the screen read it.
#[derive(Debug, Default, serde::Deserialize)]
pub struct ClearInput {
    /// `mark` of the list read.
    pub mark: i64,
    /// `now` of the list read.
    pub painted: DateTime<Utc>,
    /// Its filter.
    #[serde(default)]
    pub agent: Option<String>,
    /// Start of its period.
    #[serde(default)]
    pub since: Option<DateTime<Utc>>,
    /// Its search.
    #[serde(default)]
    pub search: Option<String>,
    /// One row: its tool and command, or its request when it has none.
    #[serde(default)]
    pub tool: Option<String>,
    /// The row's command, with `tool`.
    #[serde(default)]
    pub command: Option<String>,
    /// The row's request, for one with no command.
    #[serde(default)]
    pub request: Option<String>,
}

/// What [`Confirmations::tell_unanswered`] keeps in the store.
const UNANSWERED: &str = "unanswered";

/// The record.
pub struct Confirmations {
    store: Arc<dyn ConfirmationStore>,
    clock: Arc<dyn Clock>,
    live: Arc<LiveCards>,
    keep: Keep,
    days: i64,
    changes: broadcast::Sender<()>,
    /// When each agent's bridge last sent a request or a report.
    heard: Mutex<HashMap<AgentIdentity, DateTime<Utc>>>,
    /// The unanswered ones last told of.
    shown: Mutex<Vec<String>>,
    /// Held while a request kept is read, changed and saved.
    changing: Mutex<()>,
    /// Where reading the record and who may read it are audited.
    audit: Option<Arc<dyn crate::ports::Store>>,
}

/// How many distinct commands one page of [`Confirmations::log`] has.
pub const LOG_PAGE: usize = 50;

/// What an agent asks [`Confirmations::log`] for.
#[derive(Debug, Default, serde::Deserialize)]
pub struct LogQuery {
    /// Only this agent's (`<namespace>:<agent>` or its id).
    #[serde(default)]
    pub agent: Option<String>,
    /// From this moment (RFC 3339); by default the last 24 hours.
    #[serde(default)]
    pub since: Option<DateTime<Utc>>,
    /// Text the command must hold.
    #[serde(default)]
    pub text: Option<String>,
    /// `newest` (default) or `repeated`.
    #[serde(default)]
    pub order: Option<String>,
    /// With those the operator cleared from the panel (left out by
    /// default).
    #[serde(default)]
    pub cleared: Option<bool>,
    /// Page, from 1.
    #[serde(default)]
    pub page: Option<usize>,
}

/// Why the record was not read.
#[derive(Debug, thiserror::Error)]
pub enum LogError {
    /// Nobody let this agent read it.
    #[error("{0}")]
    NotAllowed(String),
    /// A value it sent.
    #[error("{0}")]
    Invalid(String),
    /// Storage failed.
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// The command of a request, and why it was asked as far as its text says:
/// bridges before the record put Codex's reason in the summary.
fn read_summary<'a>(tool: &str, summary: &'a str) -> (Option<&'a str>, Why) {
    if !matches!(tool, "run_command" | "Bash" | "bash" | "shell") {
        return (None, Why::Unknown);
    }
    if let Some(rest) = summary.strip_prefix("[network access to ") {
        let command = rest.split_once("]\n").map_or("", |(_, c)| c);
        return (Some(command), Why::Network);
    }
    match summary.rsplit_once("\n[outside the sandbox: ") {
        Some((command, reason)) if reason.ends_with(']') => (Some(command), Why::OutsideSandbox),
        _ => (Some(summary), Why::Unknown),
    }
}

fn median(mut all: Vec<i64>) -> Option<i64> {
    all.sort_unstable();
    all.get(all.len() / 2).copied()
}

impl Confirmations {
    /// A record in `store` that keeps `keep` for `days`.
    pub fn new(
        store: Arc<dyn ConfirmationStore>,
        clock: Arc<dyn Clock>,
        live: Arc<LiveCards>,
        keep: Keep,
        days: i64,
    ) -> Self {
        Self {
            store,
            clock,
            live,
            keep,
            days: days.max(1),
            changes: broadcast::channel(16).0,
            audit: None,
            heard: Mutex::default(),
            shown: Mutex::default(),
            changing: Mutex::default(),
        }
    }

    /// The record's clock.
    pub fn now(&self) -> DateTime<Utc> {
        self.clock.now()
    }

    /// A tick when what stays in the clients changes.
    pub fn follow(&self) -> broadcast::Receiver<()> {
        self.changes.subscribe()
    }

    fn changed(&self) {
        // No receivers is fine: nobody is looking.
        let _ = self.changes.send(());
    }

    fn off(&self) -> bool {
        self.keep == Keep::Off
    }

    fn hear(&self, agent: &AgentIdentity) {
        self.heard
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(agent.clone(), self.clock.now());
    }

    fn save(&self, mut c: Confirmation) -> Result<(), StoreError> {
        if self.keep == Keep::Groups {
            c.command.clear();
        }
        self.store.save_confirmation(&c)
    }

    /// Client and host of `agent`, from its card.
    fn where_is(&self, agent: &AgentIdentity) -> (String, String) {
        self.live
            .get(agent)
            .map(|c| (c.kind.as_str().to_owned(), c.host))
            .unwrap_or_default()
    }

    /// A request koined kept for the operator.
    pub fn requested(&self, request: &ApprovalRequest) {
        self.hear(&request.agent);
        // A plan or a question is read once: no rule would have spared it.
        if self.off() || request.is_reading() {
            return;
        }
        let (client, host) = self.where_is(&request.agent);
        let (command, why) = read_summary(&request.tool, &request.summary);
        // Whole, up to what a request may carry: the long ones and the text
        // given inside them are the ones worth fixing.
        let (kept, was_cut) = match command {
            Some(command) => cover_whole(command, MAX_SUMMARY),
            // A push says a task's title and a remote: enough with its tool.
            None if request.tool == PUSH_TOOL => (String::new(), false),
            None => cover_whole(&request.summary, MAX_SUMMARY),
        };
        let entry = Confirmation {
            id: request.id.to_string(),
            agent: request.agent.to_string(),
            at: self.clock.now(),
            expires_at: Some(request.expires_at),
            client,
            host,
            cwd: cover_path(&request.cwd),
            shape: shape(&request.tool, command),
            command: kept,
            tool: request.tool.clone(),
            why,
            left: None,
            outcome: Outcome::Waiting,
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
            cut: was_cut || request.truncated,
        };
        // A request sent twice is one, however it stands by now.
        if matches!(self.store.confirmation(&entry.id), Ok(Some(_))) {
            return;
        }
        match self.save(entry.clone()) {
            Ok(()) => self.link(&entry, request),
            Err(e) => tracing::warn!("could not record a confirmation: {e}"),
        }
    }

    fn end(
        &self,
        id: &MessageId,
        outcome: Outcome,
        by: Option<&str>,
        reason: Option<&str>,
    ) -> Option<Confirmation> {
        if self.off() {
            return None;
        }
        let _one = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let done = self.store.confirmation(id.as_str()).and_then(|found| {
            let Some(mut c) = found.filter(|c| c.outcome == Outcome::Waiting) else {
                return Ok(None);
            };
            if outcome == Outcome::InClient && self.gave_up(&c) {
                return Ok(None);
            }
            c.outcome = outcome;
            c.decided_by = by.map(str::to_owned);
            // Covered as a command is: it may quote one.
            c.reason = reason
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .map(|r| cover_whole(r, MAX_REASON).0);
            c.ended_at = Some(self.clock.now());
            self.store.save_confirmation(&c)?;
            Ok(Some(c))
        });
        done.unwrap_or_else(|e| {
            tracing::warn!("could not record how a confirmation ended: {e}");
            None
        })
    }

    /// Whether to notify that one more request went unanswered: only the
    /// first since the operator last looked, so a night of them is one
    /// notification. Kept across restarts.
    pub fn tell_unanswered(&self) -> bool {
        match self.store.told(UNANSWERED) {
            Ok(Some(_)) => false,
            Ok(None) => {
                if let Err(e) = self.store.set_told(UNANSWERED, Some(self.clock.now())) {
                    tracing::warn!("could not keep that unanswered requests were told: {e}");
                }
                true
            }
            Err(e) => {
                tracing::warn!("could not read whether unanswered requests were told: {e}");
                true
            }
        }
    }

    /// The operator looked at the requests or acted on one: the next one
    /// nobody answers notifies again.
    pub fn seen_unanswered(&self) {
        if let Err(e) = self.store.set_told(UNANSWERED, None) {
            tracing::warn!("could not keep that the requests were seen: {e}");
        }
    }

    /// Administrator `by` answered the request `id`, saying `reason`. Gives
    /// it back if its reason is to be written to the agent: see
    /// [`Self::report`].
    pub fn decided(
        &self,
        id: &MessageId,
        approved: bool,
        by: &str,
        reason: Option<&str>,
    ) -> Option<Confirmation> {
        self.seen_unanswered();
        let outcome = if approved {
            Outcome::Approved
        } else {
            Outcome::Denied
        };
        self.end(id, outcome, Some(by), reason)
            .filter(Confirmation::owes_reason)
    }

    /// The client settled the request `id` by itself.
    pub fn withdrawn(&self, id: &MessageId) {
        let _ = self.end(id, Outcome::InClient, None, None);
    }

    /// What the bridge of `agent` tells: more about a request, or a
    /// confirmation that stayed in its client.
    ///
    /// That a request is a prompt comes here, apart from the request, and
    /// the operator may have said No by then. Whichever of the two comes
    /// last, this or [`Self::decided`], gives back the request whose reason
    /// is to be written to the agent: once, and never lost.
    pub fn report(
        &self,
        agent: &AgentIdentity,
        report: &ConfirmationReport,
    ) -> Result<Option<Confirmation>, ConfirmationError> {
        let short =
            |s: &str, max: usize| s.chars().count() <= max && !s.chars().any(char::is_control);
        if !short(&report.tool, MAX_IDENTIFIER)
            || report.tool.is_empty()
            || !short(&report.client, 32)
            || !short(&report.cwd, MAX_COMMAND)
            || !short(&report.command, MAX_COMMAND)
            || !report
                .call
                .as_ref()
                .is_none_or(|c| short(c, MAX_IDENTIFIER))
            || !short(&report.shape.group, MAX_GROUP)
            || report.shape.forms.len() > 16
        {
            return Err(ConfirmationError::Invalid(
                "a text is too long or has control characters",
            ));
        }
        self.hear(agent);
        if self.off() {
            return Ok(None);
        }
        if let Some(id) = &report.request {
            let _one = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(mut c) = self.store.confirmation(id.as_str())? else {
                return Ok(None);
            };
            let mut owed = None;
            // Another agent's request says nothing.
            if c.agent == agent.to_string() {
                let known = c.prompt;
                c.why = report.why;
                c.client.clone_from(&report.client);
                c.call.clone_from(&report.call);
                c.prompt = report.prompt;
                match report.unanswered {
                    Some(Unanswered::NotRun) => c.not_run = true,
                    Some(Unanswered::LeftToClient) if c.outcome == Outcome::Waiting => {
                        c.outcome = Outcome::InClient;
                        c.ended_at = Some(self.clock.now());
                    }
                    _ => {}
                }
                self.save(c.clone())?;
                if report.unanswered.is_some() {
                    self.changed();
                }
                owed = Some(c).filter(|c| !known && c.owes_reason());
            }
            return Ok(owed);
        }
        let now = self.clock.now();
        let (_, host) = self.where_is(agent);
        self.save(Confirmation {
            id: format!("cf-{}", uuid::Uuid::new_v4().simple()),
            agent: agent.to_string(),
            // A clock that is off does not move it out of the record.
            at: report.at.clamp(now - Duration::hours(1), now),
            expires_at: None,
            client: report.client.clone(),
            host,
            // Covered again: what a bridge sends is not taken on trust.
            cwd: cover_path(&report.cwd),
            command: cover(&report.command),
            // Bridges keep at most MAX_COMMAND characters, and count the
            // text given inside a command instead of keeping it.
            cut: report.command.chars().count() >= MAX_COMMAND
                || report.command.contains(" lines of text]"),
            tool: report.tool.clone(),
            shape: report.shape.clone(),
            why: report.why,
            left: Some(report.left.unwrap_or(Left::Unknown)),
            outcome: Outcome::InClient,
            decided_by: None,
            ended_at: None,
            not_run: false,
            retried_at: None,
            call: report.call.clone(),
            prompt: false,
            again: None,
            asked: None,
            reason: None,
            seq: 0,
        })?;
        self.changed();
        Ok(None)
    }

    /// Whether `agent` sent nothing since `asked`, when its bridge asked
    /// what is managed: it does so only with a confirmation at hand, so
    /// that one stayed in the client. For bridges that do not report it.
    pub fn nothing_followed(&self, agent: &AgentIdentity, asked: DateTime<Utc>) {
        let heard = self
            .heard
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(agent)
            .is_some_and(|at| *at >= asked);
        if heard || self.off() {
            return;
        }
        let (client, host) = self.where_is(agent);
        // Its bridges ask for prompts, and say nothing of those not managed.
        if client == "claude" {
            return;
        }
        let entry = Confirmation {
            id: format!("cf-{}", uuid::Uuid::new_v4().simple()),
            agent: agent.to_string(),
            at: asked,
            expires_at: None,
            client,
            host,
            cwd: String::new(),
            tool: "unknown".into(),
            command: String::new(),
            shape: Shape {
                group: "(not known: its bridge is from before 0.33.0)".into(),
                ..Shape::default()
            },
            why: Why::Unknown,
            left: Some(Left::NotManaged),
            outcome: Outcome::InClient,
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
        };
        match self.save(entry) {
            Ok(()) => self.changed(),
            Err(e) => tracing::warn!("could not record a confirmation: {e}"),
        }
    }

    /// The operator changed what is managed of `agent`. For all its
    /// conversations, what stayed in its client before no longer counts,
    /// and is told again from now on. For one, nothing changes: the others
    /// still do not arrive.
    pub fn management_changed(&self, agent: &AgentIdentity, conversation: Option<&str>) {
        if conversation.is_none() {
            self.quiet(agent, false);
        }
    }

    /// The operator attends `agent` in its terminal: not told until the
    /// management of all its conversations changes.
    pub fn hide(&self, agent: &AgentIdentity) {
        self.quiet(agent, true);
    }

    fn quiet(&self, agent: &AgentIdentity, hidden: bool) {
        match self
            .store
            .quiet_confirmations(agent, self.clock.now(), hidden)
        {
            Ok(()) => self.changed(),
            Err(e) => tracing::warn!("could not keep a choice about confirmations: {e}"),
        }
    }

    /// Agents whose confirmations stay in their client because the panel
    /// does not manage them, in the last day.
    pub fn unseen(&self) -> Result<Value, StoreError> {
        let since = self.clock.now() - Duration::days(1);
        let mut list = self.store.unseen_confirmations(since)?;
        // Clearing a list silences what it held.
        let clears: Vec<ConfirmationClear> =
            self.clears().into_iter().filter(|c| !c.is_row()).collect();
        if !clears.is_empty() {
            let mut kept = Vec::new();
            for mut u in list {
                if !clears
                    .iter()
                    .any(|c| c.agent.as_ref().is_none_or(|a| *a == u.agent))
                {
                    kept.push(u);
                    continue;
                }
                let quiet = self.store.quiet_of(&u.agent)?;
                let left: Vec<DateTime<Utc>> = self
                    .store
                    .confirmations(since, Some(&u.agent))?
                    .into_iter()
                    .filter(|c| c.left == Some(Left::NotManaged))
                    .filter(|c| quiet.is_none_or(|(at, hidden)| !hidden && c.at > at))
                    .filter(|c| !clears.iter().any(|k| k.hides(c)))
                    .map(|c| c.at)
                    .collect();
                if let (Some(first), Some(last)) = (left.iter().min(), left.iter().max()) {
                    u.count = u32::try_from(left.len()).unwrap_or(u32::MAX);
                    u.first = *first;
                    u.last = *last;
                    kept.push(u);
                }
            }
            list = kept;
        }
        Ok(json!({ "unseen": list }))
    }

    /// The clears kept; none if they cannot be read.
    fn clears(&self) -> Vec<ConfirmationClear> {
        self.store.clears().unwrap_or_else(|e| {
            tracing::warn!("could not read what was cleared: {e}");
            Vec::new()
        })
    }

    /// Hides what was over in the list the operator read, within its
    /// filter, or one row of it. Returns its id, to undo it.
    pub fn clear(&self, by: &str, input: ClearInput) -> Result<String, StoreError> {
        self.seen_unanswered();
        let now = self.clock.now();
        let text = |s: Option<String>| s.filter(|s| !s.trim().is_empty());
        let clear = ConfirmationClear {
            id: format!("cc-{}", uuid::Uuid::new_v4().simple()),
            at: now,
            by: by.to_owned(),
            painted: input.painted.min(now),
            mark: input.mark,
            agent: text(input.agent),
            since: input.since,
            search: text(input.search).map(|s| s.trim().to_owned()),
            tool: input.tool,
            command: input.command,
            request: text(input.request),
        };
        self.store.save_clear(&clear)?;
        self.changed();
        Ok(clear.id)
    }

    /// Undoes a clear; whether there was one.
    pub fn undo_clear(&self, id: &str) -> Result<bool, StoreError> {
        let removed = self.store.remove_clear(id)?;
        if removed {
            self.changed();
        }
        Ok(removed)
    }

    fn read(&self, filter: &Filter) -> Result<Vec<Confirmation>, StoreError> {
        let now = self.clock.now();
        let days = filter.days.unwrap_or(7).clamp(1, self.days);
        let mut all: Vec<Confirmation> = self
            .store
            .confirmations(now - Duration::days(days), filter.agent.as_deref())?
            .into_iter()
            .map(|c| c.at_time(now))
            .collect();
        if let Some(client) = &filter.client {
            all.retain(|c| &c.client == client);
        }
        Ok(all)
    }

    /// Who asks, for what and why, added up.
    pub fn summary(&self, filter: &Filter) -> Result<Value, StoreError> {
        let all = self.read(filter)?;
        let mut agents: BTreeMap<&str, Vec<&Confirmation>> = BTreeMap::new();
        let mut groups: BTreeMap<(&str, &str, &str), Vec<&Confirmation>> = BTreeMap::new();
        let mut reasons: BTreeMap<String, usize> = BTreeMap::new();
        let mut forms: BTreeMap<String, usize> = BTreeMap::new();
        for c in &all {
            agents.entry(&c.agent).or_default().push(c);
            groups
                .entry((&c.client, &c.tool, &c.shape.group))
                .or_default()
                .push(c);
            *reasons.entry(name(&c.why)).or_default() += 1;
            for f in &c.shape.forms {
                *forms.entry(name(f)).or_default() += 1;
            }
        }
        let mut agents: Vec<Value> = agents
            .into_iter()
            .map(|(agent, list)| {
                let mut v = counted(&list);
                v["agent"] = json!(agent);
                v
            })
            .collect();
        agents.sort_by_key(|v| std::cmp::Reverse(v["total"].as_u64()));
        let mut groups: Vec<Value> = groups
            .into_iter()
            .map(|((client, tool, group), list)| {
                let mut forms: BTreeMap<Form, usize> = BTreeMap::new();
                let mut why: BTreeMap<String, usize> = BTreeMap::new();
                for c in &list {
                    for f in &c.shape.forms {
                        *forms.entry(*f).or_default() += 1;
                    }
                    *why.entry(name(&c.why)).or_default() += 1;
                }
                let mut who: Vec<&str> = list.iter().map(|c| c.agent.as_str()).collect();
                who.sort_unstable();
                who.dedup();
                let mut v = counted(&list);
                v["client"] = json!(client);
                v["tool"] = json!(tool);
                v["group"] = json!(group);
                v["agents"] = json!(who);
                v["forms"] = json!(
                    forms
                        .iter()
                        .map(|(f, n)| (name(f), *n))
                        .collect::<BTreeMap<_, _>>()
                );
                v["why"] = json!(why);
                v["risky"] = json!(list.iter().any(|c| c.shape.risky));
                v["suggestion"] = json!(suggest(&list));
                v
            })
            .collect();
        groups.sort_by_key(|v| std::cmp::Reverse(v["total"].as_u64()));
        let more = groups.len().saturating_sub(MAX_GROUPS);
        groups.truncate(MAX_GROUPS);
        Ok(json!({
            "keep": self.keep, "days_kept": self.days, "total": all.len(),
            "agents": agents, "groups": groups, "more_groups": more, "why": reasons,
            "forms": forms,
        }))
    }

    /// The confirmations of one group, latest first.
    pub fn of_group(&self, filter: &Filter, tool: &str, group: &str) -> Result<Value, StoreError> {
        let mut all = self.read(filter)?;
        all.retain(|c| c.tool == tool && c.shape.group == group);
        let total = all.len();
        all.truncate(MAX_LISTED);
        Ok(json!({ "total": total, "confirmations": all }))
    }

    /// Every confirmation in `filter`, newest first, whose command holds
    /// `search` (any case), at most [`MAX_ALL`]; `total` counts them all.
    pub fn list(&self, filter: &Filter, search: &str) -> Result<Value, StoreError> {
        let mut all = self.read(filter)?;
        if !filter.cleared {
            let clears = self.clears();
            all.retain(|c| !clears.iter().any(|k| k.hides(c)));
        }
        let search = search.trim().to_lowercase();
        if !search.is_empty() {
            all.retain(|c| c.command.to_lowercase().contains(&search));
        }
        all.sort_by_key(|c| std::cmp::Reverse(c.at));
        let total = all.len();
        all.truncate(MAX_ALL);
        Ok(
            json!({ "keep": self.keep, "days_kept": self.days, "total": total, "confirmations": all }),
        )
    }

    /// Every confirmation in `filter` whose command holds `search`, one
    /// row per distinct command of each agent, counted over the whole
    /// period: the newest whole, and each time it was asked, newest first.
    /// At most [`MAX_DISTINCT`] rows, the most recently asked; `more_rows` and
    /// `more_requests` count what is left out.
    pub fn grouped(&self, filter: &Filter, search: &str) -> Result<Value, StoreError> {
        let now = self.clock.now();
        let mut all = self.read(filter)?;
        // What the list could hold when read: clearing it hides no more.
        let mark = all.iter().map(|c| c.seq).max().unwrap_or(0);
        let clears = self.clears();
        let last_clear = clears
            .iter()
            .filter(|k| {
                !k.is_row()
                    && k.agent
                        .as_ref()
                        .is_none_or(|a| filter.agent.as_ref() == Some(a))
            })
            .max_by_key(|k| k.at)
            .map(|k| json!({ "id": k.id, "at": k.at }));
        let search = search.trim().to_lowercase();
        if !search.is_empty() {
            all.retain(|c| c.command.to_lowercase().contains(&search));
        }
        all.sort_by_key(|c| std::cmp::Reverse(c.at));
        let key_of = |c: &Confirmation| {
            if c.command.is_empty() {
                c.id.clone()
            } else {
                format!("{}\u{0}{}\u{0}{}", c.agent, c.tool, c.command)
            }
        };
        // Hidden ones, by row: when last cleared, so that one asked again
        // since says so.
        let mut cleared_at: BTreeMap<String, DateTime<Utc>> = BTreeMap::new();
        let mut hidden: std::collections::HashSet<String> = std::collections::HashSet::new();
        for c in &all {
            if let Some(k) = clears.iter().filter(|k| k.hides(c)).max_by_key(|k| k.at) {
                hidden.insert(c.id.clone());
                let e = cleared_at.entry(key_of(c)).or_insert(k.at);
                *e = (*e).max(k.at);
            }
        }
        let cleared_total = hidden.len();
        if !filter.cleared {
            all.retain(|c| !hidden.contains(&c.id));
        }
        let total = all.len();
        let mut rows: Vec<(String, Vec<Confirmation>)> = Vec::new();
        let mut at: BTreeMap<String, usize> = BTreeMap::new();
        for c in all {
            let key = key_of(&c);
            match at.get(&key) {
                Some(&i) => rows[i].1.push(c),
                None => {
                    at.insert(key.clone(), rows.len());
                    rows.push((key, vec![c]));
                }
            }
        }
        let more_rows = rows.len().saturating_sub(MAX_DISTINCT);
        let more_requests: usize = rows.iter().skip(MAX_DISTINCT).map(|(_, t)| t.len()).sum();
        rows.truncate(MAX_DISTINCT);
        let rows: Vec<Value> = rows
            .into_iter()
            .map(|(key, times)| {
                let again = cleared_at.get(&key).filter(|_| !filter.cleared);
                let first = json!(times[0]);
                let times: Vec<Value> = times
                    .iter()
                    .map(|t| {
                        json!({
                            "id": t.id, "at": t.at, "outcome": t.outcome, "ended_at": t.ended_at,
                            "not_run": t.not_run, "decided_by": t.decided_by, "left": t.left,
                            "cwd": t.cwd, "host": t.host, "asked": t.asked, "cut": t.cut,
                            "reason": t.reason,
                            "expires_at": t.expires_at,
                            "cleared": hidden.contains(&t.id),
                        })
                    })
                    .collect();
                let mut row = json!({ "first": first, "times": times });
                if let Some(at) = again {
                    row["again_since_cleared"] = json!(at);
                }
                row
            })
            .collect();
        Ok(json!({
            "keep": self.keep, "days_kept": self.days, "total": total, "rows": rows,
            "more_rows": more_rows, "more_requests": more_requests,
            "mark": mark, "now": now, "cleared": cleared_total, "last_clear": last_clear,
        }))
    }

    /// Audits in `store`: who reads the record and who may.
    #[must_use]
    pub fn with_audit(mut self, store: Arc<dyn crate::ports::Store>) -> Self {
        self.audit = Some(store);
        self
    }

    fn audit(&self, action: crate::domain::audit::AuditAction, subject: String, by: &str) {
        if let Some(store) = &self.audit {
            crate::app::audit::record(
                &**store,
                &crate::domain::audit::AuditEvent::new(self.clock.now(), action, subject, by),
            );
        }
    }

    /// Lets `agent` read the whole record, as `by` asked it to fix requests.
    /// Already reading, it keeps the first time.
    pub fn grant_reader(&self, agent: &AgentIdentity, by: &str) -> Result<(), StoreError> {
        let agent_text = agent.to_string();
        if self.store.readers()?.iter().any(|r| r.agent == agent_text) {
            return Ok(());
        }
        self.store
            .grant_reader(&crate::domain::confirmation::ConfirmationReader {
                agent: agent_text.clone(),
                since: self.clock.now(),
                by: by.to_owned(),
            })?;
        self.audit(
            crate::domain::audit::AuditAction::ConfirmationReaderGranted,
            agent_text,
            by,
        );
        self.changed();
        Ok(())
    }

    /// Takes back what `agent` may read; whether it could.
    pub fn remove_reader(&self, agent: &AgentIdentity, by: &str) -> Result<bool, StoreError> {
        let removed = self.store.remove_reader(&agent.to_string())?;
        if removed {
            self.audit(
                crate::domain::audit::AuditAction::ConfirmationReaderRemoved,
                agent.to_string(),
                by,
            );
            self.changed();
        }
        Ok(removed)
    }

    /// The agents that may read the record.
    pub fn readers(
        &self,
    ) -> Result<Vec<crate::domain::confirmation::ConfirmationReader>, StoreError> {
        self.store.readers()
    }

    /// The record as `reader` may read it: distinct commands counted over
    /// the period it asks for, [`LOG_PAGE`] to a page. Only for an agent the
    /// operator let read it; each call is audited, never what it got.
    pub fn log(&self, reader: &AgentIdentity, query: &LogQuery) -> Result<Value, LogError> {
        let me = reader.to_string();
        if !self.store.readers()?.iter().any(|r| r.agent == me) {
            self.audit(
                crate::domain::audit::AuditAction::ConfirmationLogRead,
                format!("{me} refused: not allowed"),
                &me,
            );
            return Err(LogError::NotAllowed(
                "You may not read the record of requests to confirm. Only the operator can let you: \
                 they do it from Requests in the koine panel, by asking you to fix a request."
                    .into(),
            ));
        }
        let now = self.clock.now();
        let since = query.since.unwrap_or(now - Duration::days(1));
        if since > now {
            return Err(LogError::Invalid("since is in the future".into()));
        }
        let agent = query.agent.as_deref().map(|a| {
            if a.contains(':') {
                a.to_owned()
            } else {
                format!("{}:{a}", reader.namespace())
            }
        });
        // Whole days back to `since`, then cut to the moment.
        let days = ((now - since).num_seconds() + 86_399) / 86_400;
        let filter = Filter {
            days: Some(days.max(1)),
            agent: agent.clone(),
            client: None,
            cleared: query.cleared.unwrap_or(false),
        };
        let mut all = self.grouped(&filter, query.text.as_deref().unwrap_or(""))?;
        let rows = all["rows"]
            .as_array_mut()
            .map(std::mem::take)
            .unwrap_or_default();
        let mut rows: Vec<Value> = rows
            .into_iter()
            .filter_map(|mut r| {
                let times: Vec<Value> = r["times"]
                    .as_array()?
                    .iter()
                    .filter(|t| {
                        t["at"]
                            .as_str()
                            .and_then(|at| at.parse::<DateTime<Utc>>().ok())
                            .is_some_and(|at| at >= since)
                    })
                    .cloned()
                    .collect();
                if times.is_empty() {
                    return None;
                }
                r["count"] = json!(times.len());
                r["times"] = json!(times);
                Some(r)
            })
            .collect();
        let repeated = query.order.as_deref() == Some("repeated");
        if repeated {
            rows.sort_by_key(|r| std::cmp::Reverse(r["count"].as_u64().unwrap_or(0)));
        }
        let total_rows = rows.len();
        let total: u64 = rows.iter().map(|r| r["count"].as_u64().unwrap_or(0)).sum();
        let pages = total_rows.div_ceil(LOG_PAGE).max(1);
        let page = query.page.unwrap_or(1).clamp(1, pages);
        let rows: Vec<Value> = rows
            .into_iter()
            .skip((page - 1) * LOG_PAGE)
            .take(LOG_PAGE)
            .collect();
        self.audit(
            crate::domain::audit::AuditAction::ConfirmationLogRead,
            format!(
                "{me} since {} {}{}page {page}",
                since.format("%Y-%m-%dT%H:%MZ"),
                agent.map(|a| format!("of {a} ")).unwrap_or_default(),
                if repeated { "most repeated " } else { "" }
            ),
            &me,
        );
        Ok(json!({
            "since": since, "requests": total, "commands": total_rows, "page": page, "pages": pages,
            "order": if repeated { "repeated" } else { "newest" },
            "more_rows": all["more_rows"], "more_requests": all["more_requests"],
            "note": "Each command is as koine kept it; [hidden] marks what looked like a secret, and cut: true a command that is not whole. Read only: nothing here approves anything.",
            "rows": rows,
        }))
    }

    /// Records that `by` asked `to` to fix the confirmations `ids`; ids
    /// it does not know are left out. Returns how many it marked.
    pub fn asked_to_fix(
        &self,
        ids: &[String],
        to: &AgentIdentity,
        by: &str,
    ) -> Result<usize, StoreError> {
        let mut marked = 0;
        for id in ids {
            let Some(mut c) = self.store.confirmation(id)? else {
                continue;
            };
            c.asked = Some(crate::domain::confirmation::FixAsked {
                to: to.to_string(),
                at: self.clock.now(),
                by: by.to_owned(),
            });
            self.store.save_confirmation(&c)?;
            marked += 1;
        }
        if marked > 0 {
            self.changed();
        }
        Ok(marked)
    }

    /// Drops what is older than the days kept.
    pub fn prune(&self) -> Result<(), StoreError> {
        let before = self.clock.now() - Duration::days(self.days);
        self.store.prune_confirmations(before, MAX_ROWS)
    }
}

/// A plain enum's name in the API.
fn name(value: &impl serde::Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn counted(list: &[&Confirmation]) -> Value {
    let count = |o: Outcome| list.iter().filter(|c| c.outcome == o).count();
    json!({
        "total": list.len(),
        "approved": count(Outcome::Approved), "denied": count(Outcome::Denied),
        "expired": count(Outcome::Expired), "in_client": count(Outcome::InClient),
        "waiting": count(Outcome::Waiting),
        "waited_secs": median(list.iter().filter_map(|c| c.waited_secs()).collect()),
        "last": list.iter().map(|c| c.at).max(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_bridges_say_the_reason_in_the_text() {
        assert_eq!(
            read_summary("Bash", "[network access to a.test]\ncurl x"),
            (Some("curl x"), Why::Network)
        );
        assert_eq!(
            read_summary("Bash", "ls\n[outside the sandbox: to see]"),
            (Some("ls"), Why::OutsideSandbox)
        );
        assert_eq!(
            read_summary("run_command", "ls"),
            (Some("ls"), Why::Unknown)
        );
        assert_eq!(read_summary("write_file", "{}"), (None, Why::Unknown));
    }

    #[test]
    fn the_middle_of_the_waits() {
        assert_eq!(median(vec![]), None);
        assert_eq!(median(vec![900, 1, 5]), Some(5));
    }

    fn agent() -> AgentIdentity {
        AgentIdentity::parse("team:ann").unwrap()
    }

    fn request(id: &str, summary: &str) -> ApprovalRequest {
        ApprovalRequest {
            id: MessageId::parse(id).unwrap(),
            agent: agent(),
            conversation: "c".into(),
            tool: "run_command".into(),
            summary: summary.into(),
            truncated: false,
            cwd: concat!("/home", "/ana/w").into(),
            expires_at: DateTime::UNIX_EPOCH + Duration::days(20_000),
            detail: None,
            questions: Vec::new(),
            asked_at: None,
            ring_at: None,
        }
    }

    fn left(command: &str) -> ConfirmationReport {
        ConfirmationReport {
            request: None,
            at: DateTime::UNIX_EPOCH,
            tool: "run_command".into(),
            client: "antigravity".into(),
            cwd: concat!("/home", "/ana/w").into(),
            command: command.into(),
            shape: shape("run_command", Some(command)),
            why: Why::NoRule,
            left: Some(Left::NotManaged),
            call: None,
            prompt: false,
            unanswered: None,
        }
    }

    /// What is on disk, not what the panel is given: every byte SQLite
    /// wrote, its journal too.
    #[test]
    fn no_secret_of_a_known_shape_reaches_the_disk() {
        use crate::adapters::outbound::sqlite::SqliteStore;
        use crate::ports::Store;
        let dir = tempfile::tempdir().unwrap();
        for (n, keep) in [Keep::Full, Keep::Groups].into_iter().enumerate() {
            let path = dir.path().join(format!("{n}.db"));
            let store = Arc::new(SqliteStore::open(&path).unwrap());
            let clock = Arc::new(crate::testing::FakeClock::new());
            let now = clock.now();
            store
                .create_namespace(agent().namespace(), "", now)
                .unwrap();
            store
                .insert_agent(&crate::domain::agent::Agent {
                    identity: agent(),
                    token_id: "t".into(),
                    token_hash: "h".into(),
                    generation: 1,
                    public_key: None,
                    enabled: true,
                    created_at: now,
                    machine: None,
                })
                .unwrap();
            let record = Confirmations::new(store.clone(), clock, Arc::default(), keep, 30);
            let commands = [
                "TOKEN=hunter2 make check",
                "curl -H 'Authorization: Bearer hunter2' https://u:hunter2@example.com",
                "tool --password hunter2 --api-key=hunter2",
                // Text given inside the command is kept now, with the same
                // shapes covered as in a command line.
                "cat > a <<EOF\npassword: hunter2\nAPI_TOKEN=hunter2\nAuthorization: Bearer hunter2\nEOF",
            ];
            for (i, command) in commands.iter().enumerate() {
                record.requested(&request(&format!("r{i}"), command));
                // Not managed, from a bridge that forgot to cover it.
                record
                    .report(&agent(), &left(&command.replace('\n', " ")))
                    .unwrap();
            }
            let kept = store
                .confirmations(DateTime::UNIX_EPOCH - Duration::days(1), None)
                .unwrap();
            assert_eq!(kept.len(), 8);
            assert_eq!(
                kept.iter().any(|c| c.command.is_empty()),
                keep == Keep::Groups
            );
            drop((record, store));
            for file in std::fs::read_dir(dir.path()).unwrap() {
                let file = file.unwrap().path();
                let bytes = std::fs::read(&file).unwrap();
                let has = |what: &[u8]| bytes.windows(what.len()).any(|w| w == what);
                assert!(!has(b"hunter2"), "{} {keep:?}", file.display());
                assert!(
                    !has(concat!("/home", "/ana").as_bytes()),
                    "{}",
                    file.display()
                );
            }
        }
    }

    /// A store where nothing works.
    struct Broken;

    impl ConfirmationStore for Broken {
        fn save_confirmation(&self, _: &Confirmation) -> Result<(), StoreError> {
            Err(StoreError::Backend("disk full".into()))
        }
        fn confirmation(&self, _: &str) -> Result<Option<Confirmation>, StoreError> {
            Err(StoreError::Backend("disk full".into()))
        }
        fn confirmations(
            &self,
            _: DateTime<Utc>,
            _: Option<&str>,
        ) -> Result<Vec<Confirmation>, StoreError> {
            Err(StoreError::Backend("disk full".into()))
        }
        fn prune_confirmations(&self, _: DateTime<Utc>, _: u32) -> Result<(), StoreError> {
            Err(StoreError::Backend("disk full".into()))
        }
        fn quiet_confirmations(
            &self,
            _: &AgentIdentity,
            _: DateTime<Utc>,
            _: bool,
        ) -> Result<(), StoreError> {
            Err(StoreError::Backend("disk full".into()))
        }
        fn waiting_confirmations(
            &self,
            _: DateTime<Utc>,
            _: Option<&str>,
        ) -> Result<Vec<Confirmation>, StoreError> {
            Err(StoreError::Backend("disk full".into()))
        }
        fn unseen_confirmations(
            &self,
            _: DateTime<Utc>,
        ) -> Result<Vec<crate::ports::UnseenConfirmations>, StoreError> {
            Err(StoreError::Backend("disk full".into()))
        }
    }

    #[test]
    fn the_list_has_every_request_newest_first_and_searches_the_command() {
        use crate::adapters::outbound::sqlite::SqliteStore;
        use crate::ports::Store;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(SqliteStore::open(&dir.path().join("k.db")).unwrap());
        let clock = Arc::new(crate::testing::FakeClock::new());
        let now = clock.now();
        store
            .create_namespace(agent().namespace(), "", now)
            .unwrap();
        store
            .insert_agent(&crate::domain::agent::Agent {
                identity: agent(),
                token_id: "t".into(),
                token_hash: "h".into(),
                generation: 1,
                public_key: None,
                enabled: true,
                created_at: now,
                machine: None,
            })
            .unwrap();
        let record = Confirmations::new(store, clock.clone(), Arc::default(), Keep::Full, 30);
        for (i, command) in [
            "cargo test -p koined",
            "docker compose up -d",
            "cd x && Cargo Build",
        ]
        .iter()
        .enumerate()
        {
            record.requested(&request(&format!("r{i}"), command));
            clock.advance(Duration::seconds(10));
        }
        let all = record.list(&Filter::default(), "").unwrap();
        assert_eq!(all["total"], 3);
        let commands: Vec<&str> = all["confirmations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["command"].as_str().unwrap())
            .collect();
        assert_eq!(
            commands,
            [
                "cd x && Cargo Build",
                "docker compose up -d",
                "cargo test -p koined"
            ]
        );
        let found = record.list(&Filter::default(), "  CARGO ").unwrap();
        assert_eq!(found["total"], 2, "any case, around spaces");
        assert_eq!(
            record.list(&Filter::default(), "kubectl").unwrap()["total"],
            0
        );
        let lamp = AgentIdentity::parse("team:lamp").unwrap();
        let ids = ["r0".to_owned(), "r1".to_owned(), "nope".to_owned()];
        assert_eq!(
            record.asked_to_fix(&ids, &lamp, "admin").unwrap(),
            2,
            "an unknown id is left out"
        );
        let listed = record.list(&Filter::default(), "").unwrap();
        let asked: Vec<_> = listed["confirmations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["asked"]["to"].as_str())
            .collect();
        assert_eq!(asked, [None, Some("team:lamp"), Some("team:lamp")]);
        let id = MessageId::parse("r2").unwrap();
        record.decided(
            &id,
            false,
            "admin",
            Some("  not on prod: it prints TOKEN=hunter2  "),
        );
        let listed = record.list(&Filter::default(), "").unwrap();
        assert_eq!(
            listed["confirmations"][0]["reason"], "not on prod: it prints TOKEN=[hidden]",
            "covered and trimmed"
        );
        let id = MessageId::parse("r1").unwrap();
        record.decided(&id, true, "admin", Some("   "));
        let listed = record.list(&Filter::default(), "").unwrap();
        assert!(
            listed["confirmations"][1].get("reason").is_none(),
            "an empty reason is none"
        );
    }

    #[test]
    fn only_an_agent_the_operator_let_in_reads_the_log_and_each_read_is_audited() {
        use crate::adapters::outbound::sqlite::SqliteStore;
        use crate::ports::Store;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(SqliteStore::open(&dir.path().join("k.db")).unwrap());
        let clock = Arc::new(crate::testing::FakeClock::new());
        let now = clock.now();
        store
            .create_namespace(agent().namespace(), "", now)
            .unwrap();
        let reef = AgentIdentity::parse("team:reef").unwrap();
        for who in [agent(), reef.clone()] {
            store
                .insert_agent(&crate::domain::agent::Agent {
                    identity: who.clone(),
                    token_id: format!("t-{who}"),
                    token_hash: "h".into(),
                    generation: 1,
                    public_key: None,
                    enabled: true,
                    created_at: now,
                    machine: None,
                })
                .unwrap();
        }
        let record =
            Confirmations::new(store.clone(), clock.clone(), Arc::default(), Keep::Full, 30)
                .with_audit(store.clone());
        for i in 0..120 {
            let command = if i % 4 == 0 {
                "docker logs koined".to_owned()
            } else {
                format!("ls d{i}")
            };
            record.requested(&request(&format!("r{i}"), &command));
            clock.advance(Duration::seconds(30));
        }
        let refused = record
            .log(&reef, &LogQuery::default())
            .unwrap_err()
            .to_string();
        assert!(
            refused.contains("Only the operator can let you"),
            "{refused}"
        );
        record.grant_reader(&reef, "admin").unwrap();
        record.grant_reader(&reef, "admin").unwrap();
        assert_eq!(record.readers().unwrap().len(), 1, "once");
        let page = record
            .log(
                &reef,
                &LogQuery {
                    order: Some("repeated".into()),
                    ..LogQuery::default()
                },
            )
            .unwrap();
        assert_eq!(page["requests"], 120);
        assert_eq!(page["commands"], 91);
        assert_eq!(page["pages"], 2);
        assert_eq!(page["rows"][0]["count"], 30);
        assert_eq!(page["rows"][0]["first"]["command"], "docker logs koined");
        assert_eq!(page["rows"].as_array().unwrap().len(), LOG_PAGE);
        let second = record
            .log(
                &reef,
                &LogQuery {
                    page: Some(2),
                    ..LogQuery::default()
                },
            )
            .unwrap();
        assert_eq!(second["rows"].as_array().unwrap().len(), 41);
        let recent = record
            .log(
                &reef,
                &LogQuery {
                    since: Some(clock.now() - Duration::minutes(10)),
                    ..LogQuery::default()
                },
            )
            .unwrap();
        assert_eq!(recent["requests"], 20, "only from since");
        let found = record
            .log(
                &reef,
                &LogQuery {
                    text: Some("DOCKER".into()),
                    agent: Some("ann".into()),
                    ..LogQuery::default()
                },
            )
            .unwrap();
        assert_eq!(found["commands"], 1);
        assert!(
            record
                .log(
                    &reef,
                    &LogQuery {
                        since: Some(clock.now() + Duration::hours(1)),
                        ..LogQuery::default()
                    }
                )
                .is_err()
        );
        let audit = store.recent_events(100).unwrap();
        let reads = audit
            .iter()
            .filter(|e| e.action == crate::domain::audit::AuditAction::ConfirmationLogRead)
            .count();
        assert_eq!(reads, 5, "each read, and the refused one");
        assert!(
            audit
                .iter()
                .any(|e| e.subject == "team:reef refused: not allowed")
        );
        assert!(record.remove_reader(&reef, "admin").unwrap());
        assert!(
            record.log(&reef, &LogQuery::default()).is_err(),
            "taken back"
        );
        assert!(
            audit
                .iter()
                .any(|e| e.action == crate::domain::audit::AuditAction::ConfirmationReaderGranted)
        );
    }

    #[test]
    fn clearing_hides_only_what_the_screen_had_and_over_and_can_be_undone() {
        use crate::adapters::outbound::sqlite::SqliteStore;
        use crate::ports::Store;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(SqliteStore::open(&dir.path().join("k.db")).unwrap());
        let clock = Arc::new(crate::testing::FakeClock::new());
        let now = clock.now();
        store
            .create_namespace(agent().namespace(), "", now)
            .unwrap();
        store
            .insert_agent(&crate::domain::agent::Agent {
                identity: agent(),
                token_id: "t".into(),
                token_hash: "h".into(),
                generation: 1,
                public_key: None,
                enabled: true,
                created_at: now,
                machine: None,
            })
            .unwrap();
        let record = Confirmations::new(store, clock.clone(), Arc::default(), Keep::Full, 30);
        let id = |s: &str| MessageId::parse(s).unwrap();
        let commands = |v: &Value| -> Vec<String> {
            v["rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["first"]["command"].as_str().unwrap().to_owned())
                .collect()
        };
        for (i, command) in ["make check", "ls a", "make check"].iter().enumerate() {
            record.requested(&request(&format!("r{i}"), command));
            record.decided(&id(&format!("r{i}")), true, "admin", None);
            clock.advance(Duration::seconds(10));
        }
        // Waiting for an answer, for an hour.
        let waiting = |id: &str, command: &str| ApprovalRequest {
            expires_at: clock.now() + Duration::hours(1),
            ..request(id, command)
        };
        record.requested(&waiting("w1", "rm -rf build"));
        clock.advance(Duration::seconds(1));
        record.requested(&waiting("w2", "cargo publish"));
        let painted = record.grouped(&Filter::default(), "").unwrap();
        assert_eq!(
            commands(&painted),
            ["cargo publish", "rm -rf build", "make check", "ls a"]
        );
        // Between painting and the tap: one ends, a new one comes.
        clock.advance(Duration::seconds(5));
        record.decided(&id("w2"), false, "admin", None);
        record.requested(&request("r9", "git status"));
        record.decided(&id("r9"), true, "admin", None);
        let cleared = record
            .clear(
                "admin",
                ClearInput {
                    mark: painted["mark"].as_i64().unwrap(),
                    painted: painted["now"].as_str().unwrap().parse().unwrap(),
                    ..ClearInput::default()
                },
            )
            .unwrap();
        let after = record.grouped(&Filter::default(), "").unwrap();
        assert_eq!(
            commands(&after),
            ["git status", "cargo publish", "rm -rf build"],
            "the new one, the one that ended after painting and the waiting one stay"
        );
        assert_eq!(after["cleared"], 3);
        assert_eq!(after["last_clear"]["id"], cleared.as_str());
        // Shown again on request, marked.
        let all = record
            .grouped(
                &Filter {
                    cleared: true,
                    ..Filter::default()
                },
                "",
            )
            .unwrap();
        assert_eq!(all["total"], 6);
        let make = all["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["first"]["command"] == "make check")
            .unwrap();
        assert!(
            make["times"]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t["cleared"] == true)
        );
        // Done on one row; the same asked later is a new row that says so.
        let list = record.grouped(&Filter::default(), "").unwrap();
        record
            .clear(
                "admin",
                ClearInput {
                    mark: list["mark"].as_i64().unwrap(),
                    painted: list["now"].as_str().unwrap().parse().unwrap(),
                    tool: Some("run_command".into()),
                    command: Some("git status".into()),
                    ..ClearInput::default()
                },
            )
            .unwrap();
        assert_eq!(
            commands(&record.grouped(&Filter::default(), "").unwrap()),
            ["cargo publish", "rm -rf build"]
        );
        clock.advance(Duration::seconds(5));
        record.requested(&request("r10", "make check"));
        record.decided(&id("r10"), true, "admin", None);
        let again = record.grouped(&Filter::default(), "").unwrap();
        let row = &again["rows"][0];
        assert_eq!(row["first"]["command"], "make check");
        assert_eq!(
            row["times"].as_array().unwrap().len(),
            1,
            "counted from then"
        );
        assert!(row["again_since_cleared"].is_string(), "{row}");
        // Undo: back as it was.
        assert!(record.undo_clear(&cleared).unwrap());
        let undone = record.grouped(&Filter::default(), "").unwrap();
        assert!(commands(&undone).contains(&"ls a".to_owned()));
        assert!(!record.undo_clear(&cleared).unwrap());
    }

    #[test]
    fn repeats_are_counted_over_the_whole_period_not_a_page() {
        use crate::adapters::outbound::sqlite::SqliteStore;
        use crate::ports::Store;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(SqliteStore::open(&dir.path().join("k.db")).unwrap());
        let clock = Arc::new(crate::testing::FakeClock::new());
        let now = clock.now();
        store
            .create_namespace(agent().namespace(), "", now)
            .unwrap();
        store
            .insert_agent(&crate::domain::agent::Agent {
                identity: agent(),
                token_id: "t".into(),
                token_hash: "h".into(),
                generation: 1,
                public_key: None,
                enabled: true,
                created_at: now,
                machine: None,
            })
            .unwrap();
        let record = Confirmations::new(store, clock.clone(), Arc::default(), Keep::Full, 30);
        // More than a page of the plain list, the same command in between.
        for i in 0..700 {
            let command = if i % 7 == 0 {
                "docker logs --tail 200 koined".to_owned()
            } else {
                format!("ls dir{i}")
            };
            record.requested(&request(&format!("r{i}"), &command));
            clock.advance(Duration::seconds(5));
        }
        let rows = record.grouped(&Filter::default(), "").unwrap();
        assert_eq!(rows["total"], 700);
        let docker = rows["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["first"]["command"] == "docker logs --tail 200 koined")
            .unwrap();
        assert_eq!(
            docker["times"].as_array().unwrap().len(),
            100,
            "every time, not only the newest 500 requests"
        );
        assert_eq!(rows["more_rows"], 0);
        let found = record.grouped(&Filter::default(), "DOCKER").unwrap();
        assert_eq!(found["rows"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn a_record_that_cannot_be_written_only_loses_the_entry() {
        let clock = Arc::new(crate::testing::FakeClock::new());
        let record = Confirmations::new(Arc::new(Broken), clock, Arc::default(), Keep::Full, 30);
        let id = MessageId::parse("r").unwrap();
        // None of these can fail or panic: their callers go on.
        record.requested(&request("r", "ls"));
        record.decided(&id, true, "admin", None);
        record.withdrawn(&id);
        record.nothing_followed(&agent(), DateTime::UNIX_EPOCH);
        record.management_changed(&agent(), None);
    }
}
