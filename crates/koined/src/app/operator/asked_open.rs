//! Sessions that an agent asks to open on one of the user's machines. The
//! operator approves each: then koined orders it, as if from the panel, and
//! tells the agent how it went. Only what a launcher offers can be asked.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use koine_protocol::approval::{ApprovalRequest, MAX_SUMMARY, OPEN_TOOL};
use koine_protocol::launch::LaunchCommand;
use koine_protocol::{AgentCard, AgentIdentity, MessageId};
use tokio::sync::broadcast::error::RecvError;

use super::{Operator, OperatorError, new_message_id};
use crate::app::confirmations::unanswered::{odd, plain as visible};
use crate::domain::audit::{AuditAction, AuditEvent};

/// How long the operator has to answer.
const ANSWER_IN: Duration = Duration::minutes(10);
/// A session whose agent has not connected by then may be asking something.
const CONNECTS_IN: Duration = Duration::minutes(3);
/// Longest reason of a launcher told to the agent, in characters.
const WHY: usize = 300;
/// Folders named when the one asked for is not offered.
const NAMED: usize = 8;

/// What an agent asks for, in its words.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct OpenSession {
    /// The machine, by any of its names.
    pub machine: String,
    /// The client to open.
    pub client: String,
    /// The folder, or its last parts.
    pub folder: String,
    /// What to tell its agent once it connects.
    #[serde(default)]
    pub first_message: Option<String>,
}

/// One that waits for the operator.
#[derive(Debug, Clone)]
struct Asked {
    agent: AgentIdentity,
    launcher: AgentIdentity,
    host: String,
    client: String,
    project: String,
    first_message: Option<String>,
}

/// One that was ordered.
#[derive(Debug, Clone)]
struct Opening {
    asked: Asked,
    by: String,
    command: MessageId,
    at: DateTime<Utc>,
    /// Why its launcher did not open it.
    refused: Option<String>,
}

/// What is under way. Kept in memory: after a restart they are asked again.
#[derive(Debug, Default)]
pub(super) struct AskedOpens {
    waiting: std::sync::Mutex<BTreeMap<String, Asked>>,
    opening: std::sync::Mutex<Vec<Opening>>,
    refused: tokio::sync::Notify,
}

fn invalid(text: String) -> OperatorError {
    OperatorError::Invalid(text)
}

/// `text` to compare names: what people type of `ThinkPad-P16s`.
fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The client people mean by `text`.
fn client_name(text: &str) -> String {
    match plain(text).as_str() {
        "claudecode" => "claude".into(),
        "agy" => "antigravity".into(),
        other => other.to_owned(),
    }
}

/// The offered project that `folder` names: whole, or by its last parts if
/// only one ends so.
fn find_project<'a>(projects: &'a [String], folder: &str) -> Result<&'a String, String> {
    let wanted = match folder.trim() {
        "/" => "/",
        other => other.trim_end_matches('/'),
    };
    if let Some(exact) = projects.iter().find(|p| *p == wanted) {
        return Ok(exact);
    }
    let end = format!(
        "/{}",
        wanted.trim_start_matches("~/").trim_start_matches("./")
    );
    let named: Vec<&String> = if wanted.is_empty() || wanted.starts_with('/') {
        Vec::new()
    } else {
        projects.iter().filter(|p| p.ends_with(&end)).collect()
    };
    if let [only] = named[..] {
        return Ok(only);
    }
    let last = wanted.rsplit('/').next().unwrap_or_default().to_lowercase();
    let mut near: Vec<&str> = if named.is_empty() {
        let like = |p: &&String| !last.is_empty() && p.to_lowercase().contains(&last);
        projects.iter().filter(like).map(String::as_str).collect()
    } else {
        named.iter().map(|p| p.as_str()).collect()
    };
    let more = near.len().saturating_sub(NAMED);
    near.truncate(NAMED);
    let near = match (near.is_empty(), more) {
        (true, _) => "none is like it".to_owned(),
        (false, 0) => format!("like it: {}", near.join(", ")),
        (false, n) => format!("like it: {} and {n} more", near.join(", ")),
    };
    Err(if named.is_empty() {
        format!("that machine does not offer the folder {wanted}; {near}")
    } else {
        format!("several folders are called so; say which, whole. {near}")
    })
}

impl Operator {
    /// The launcher of the machine people call `name`.
    fn launcher_of(&self, name: &str, mine: &[AgentCard]) -> Result<AgentCard, OperatorError> {
        let labels: BTreeMap<String, String> = self
            .store
            .host_labels()?
            .into_iter()
            .map(|l| (l.host, l.label))
            .collect();
        let wanted = plain(name);
        let found: Vec<&AgentCard> = mine
            .iter()
            .filter(|c| {
                let names = [
                    Some(c.host.as_str()),
                    labels.get(&c.host).map(String::as_str),
                    Some(c.id.as_str()),
                    c.alias.as_ref().map(AsRef::as_ref),
                ];
                names.into_iter().flatten().any(|n| plain(n) == wanted)
            })
            .collect();
        let shown = |c: &AgentCard| labels.get(&c.host).unwrap_or(&c.host).clone();
        match found[..] {
            [only] => Ok(only.clone()),
            _ if mine.is_empty() => Err(invalid(
                "no machine can open sessions now: none has its launcher connected".into(),
            )),
            _ => Err(invalid(format!(
                "{} machine called {name} can open sessions now; these can: {}",
                if found.is_empty() {
                    "no"
                } else {
                    "more than one"
                },
                mine.iter().map(shown).collect::<Vec<_>>().join(", ")
            ))),
        }
    }

    /// Asks the operator to let `agent` open a session. Gives the request
    /// they see.
    pub fn ask_to_open(
        &self,
        agent: &AgentIdentity,
        wanted: OpenSession,
    ) -> Result<ApprovalRequest, OperatorError> {
        let mine: Vec<AgentCard> = self
            .launchers()
            .into_iter()
            .filter(|c| &c.namespace == agent.namespace())
            .collect();
        let card = self.launcher_of(&wanted.machine, &mine)?;
        let info = card.launcher.clone().unwrap_or_default();
        let client = client_name(&wanted.client);
        if !info.clients.contains(&client) {
            return Err(invalid(format!(
                "{} cannot open {}; it has: {}",
                card.host,
                wanted.client.trim(),
                info.clients.join(", ")
            )));
        }
        let project = find_project(&info.projects, &wanted.folder)
            .map_err(invalid)?
            .clone();
        if let Some(open) = info
            .sessions
            .iter()
            .find(|s| s.client == client && s.project == project)
        {
            let all = self.live.snapshot();
            let who = all
                .iter()
                .find(|c| c.host == card.host && c.cwd == project && c.kind.as_str() == client);
            return Err(invalid(format!(
                "{client} is already open there ({}){}",
                open.name,
                who.map_or_else(String::new, |c| format!(
                    ": write to its agent, {}",
                    c.effective_alias()
                ))
            )));
        }
        let first_message = wanted
            .first_message
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty());
        // The new agent takes it as the user's own: they have to see it all.
        if let Some(text) = &first_message
            && text.chars().any(|c| odd(c) && !matches!(c, '\n' | '\t'))
        {
            return Err(invalid(
                "the first message has characters that are not seen, or that change the order of \
                 the text: write it without them"
                    .into(),
            ));
        }
        let mut summary = format!("Open {client} on {}\nin {project}", card.host);
        if let Some(text) = &first_message {
            summary.push_str(&format!("\nand tell it:\n{text}"));
        }
        if summary.len() > MAX_SUMMARY {
            return Err(invalid(
                "the first message is too long for the user to approve: shorten it, or send it \
                 once its agent is connected"
                    .into(),
            ));
        }
        let asked = Asked {
            agent: agent.clone(),
            launcher: card.identity(),
            host: card.host.clone(),
            client,
            project: project.clone(),
            first_message,
        };
        let now = self.clock.now();
        let pending = self.store.pending_approvals(now)?;
        {
            let mut waiting = self.asked_opens.waiting.lock().expect("asked opens");
            waiting.retain(|id, _| pending.iter().any(|r| r.id.as_str() == id));
            if waiting.values().any(|a| {
                (&a.launcher, &a.client, &a.project)
                    == (&asked.launcher, &asked.client, &asked.project)
            }) {
                return Err(invalid(
                    "the user is already being asked for that one".into(),
                ));
            }
        }
        let request = ApprovalRequest {
            id: new_message_id(),
            agent: agent.clone(),
            conversation: asked.launcher.to_string(),
            tool: OPEN_TOOL.into(),
            summary,
            truncated: false,
            cwd: project,
            expires_at: now + ANSWER_IN,
            detail: None,
            questions: Vec::new(),
            asked_at: None,
            ring_at: None,
        };
        let audit = AuditEvent::new(
            now,
            AuditAction::ToolApprovalRequested,
            format!("{agent} {}", request.id),
            agent.to_string(),
        );
        if !self.store.begin_approval(&request, &audit)? {
            return Err(invalid(
                "too many requests wait for the user already".into(),
            ));
        }
        self.asked_opens
            .waiting
            .lock()
            .expect("asked opens")
            .insert(request.id.to_string(), asked);
        self.approvals_changed();
        Ok(request)
    }

    /// Whether `id` can still be carried out: after a restart of koined
    /// nobody knows what it was.
    pub(super) fn open_is_known(&self, id: &MessageId) -> bool {
        let waiting = self.asked_opens.waiting.lock().expect("asked opens");
        waiting.contains_key(id.as_str())
    }

    /// The operator answered `id`. If an agent asked to open a session with
    /// it, opens it, or tells the agent why not.
    pub async fn open_decided(
        &self,
        by: &str,
        id: &MessageId,
        approved: bool,
        reason: Option<&str>,
    ) {
        let asked = {
            let mut waiting = self.asked_opens.waiting.lock().expect("asked opens");
            waiting.remove(id.as_str())
        };
        let Some(asked) = asked else {
            return;
        };
        if !approved {
            let why = reason.map(str::trim).filter(|r| !r.is_empty());
            let why = why.map_or_else(String::new, |r| format!(": {r}"));
            return self
                .tell(by, &asked, &format!("The user said no{why}."))
                .await;
        }
        let command = LaunchCommand::Start {
            client: asked.client.clone(),
            project: asked.project.clone(),
        };
        let launcher = asked.launcher.to_string();
        match self
            .launch(by, &launcher, command, asked.first_message.clone())
            .await
        {
            Ok(sent) => self
                .asked_opens
                .opening
                .lock()
                .expect("asked opens")
                .push(Opening {
                    asked,
                    by: by.to_owned(),
                    command: sent.envelope.id,
                    at: self.clock.now(),
                    refused: None,
                }),
            Err(e) => {
                self.tell(
                    by,
                    &asked,
                    &format!("The user approved it, but it did not open: {e}."),
                )
                .await;
            }
        }
    }

    /// Its launcher did not carry out `command`, for the reason in `why`.
    pub(super) fn open_refused(&self, launcher: &AgentIdentity, command: &MessageId, why: &str) {
        let mut opening = self.asked_opens.opening.lock().expect("asked opens");
        if let Some(one) = opening
            .iter_mut()
            .find(|o| &o.asked.launcher == launcher && &o.command == command)
        {
            one.refused = Some(visible(why.trim()).chars().take(WHY).collect());
            self.asked_opens.refused.notify_one();
        }
    }

    async fn tell(&self, by: &str, asked: &Asked, how: &str) {
        let text = format!(
            "[koine] About the session you asked to open ({} on {}, in {}): {how}",
            asked.client, asked.host, asked.project
        );
        let to = asked.agent.to_string();
        if let Err(e) = self.send(by, &to, text, Vec::new()).await {
            tracing::warn!(agent = %to, "could not tell how the session it asked for went: {e}");
        }
    }

    /// Those that ended, and how: `card` connected, a launcher refused one,
    /// or too long went by.
    fn ended_opens(&self, card: Option<&AgentCard>) -> Vec<(Opening, String)> {
        let now = self.clock.now();
        let mut ended = Vec::new();
        let mut opening = self.asked_opens.opening.lock().expect("asked opens");
        opening.retain(|o| {
            let a = &o.asked;
            let connected = card.filter(|c| {
                c.online
                    && &c.namespace == a.launcher.namespace()
                    && c.host == a.host
                    && c.cwd == a.project
                    && c.kind.as_str() == a.client
                    && c.since >= o.at
            });
            let how = if let Some(why) = &o.refused {
                format!("The user approved it, but it did not open: {why}")
            } else if let Some(card) = connected {
                let told = if a.first_message.is_some() {
                    " It gets your first message now."
                } else {
                    ""
                };
                format!(
                    "It is open, and its agent is connected: {} (id {}).{told}",
                    card.effective_alias(),
                    card.id
                )
            } else if now - o.at >= CONNECTS_IN {
                "It was ordered, but its agent has not connected in three minutes. It may be \
                 asking something in its terminal: tell the user to look at it."
                    .to_owned()
            } else {
                return true;
            };
            ended.push((o.clone(), how));
            false
        });
        ended
    }

    /// Tells each agent how the session it asked for went. Runs until the
    /// card feed closes.
    pub async fn tell_opens(self: Arc<Self>) {
        let (_, mut changes) = self.live.follow();
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(15));
        loop {
            let card = tokio::select! {
                change = changes.recv() => match change {
                    Ok(crate::app::live::CardChange::Updated(card)) => Some(card),
                    Ok(_) | Err(RecvError::Lagged(_)) => None,
                    Err(RecvError::Closed) => return,
                },
                () = self.asked_opens.refused.notified() => None,
                _ = tick.tick() => None,
            };
            for (one, how) in self.ended_opens(card.as_deref()) {
                self.tell(&one.by, &one.asked, &how).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_one_of_those_offered() {
        let offered = [
            "/srv/u/prueba",
            "/srv/u/a/web",
            "/srv/u/b/web",
            "/srv/tienda",
        ]
        .map(str::to_owned);
        let find = |f: &str| find_project(&offered, f).map(String::as_str);
        assert_eq!(find("/srv/u/prueba/"), Ok("/srv/u/prueba"));
        assert_eq!(find("prueba"), Ok("/srv/u/prueba"));
        assert_eq!(find("~/prueba"), Ok("/srv/u/prueba"));
        assert_eq!(find("a/web"), Ok("/srv/u/a/web"));
        let two = find("web").unwrap_err();
        assert!(two.contains("/srv/u/a/web, /srv/u/b/web"), "{two}");
        // A whole path is that one or none.
        let other = find("/srv/x/prueba").unwrap_err();
        assert!(
            other.contains("does not offer") && other.contains("/srv/u/prueba"),
            "{other}"
        );
        for none in ["", "/", "..", "/srv/u", "ueba", "nada"] {
            assert!(find(none).is_err(), "{none:?}");
        }
    }

    #[test]
    fn clients_and_machines_are_named_as_people_do() {
        assert_eq!(client_name("Claude Code"), "claude");
        assert_eq!(client_name(" Codex"), "codex");
        assert_eq!(client_name("agy"), "antigravity");
        assert_eq!(plain("ThinkPad-P16s"), plain("thinkpad p16s"));
    }
}
