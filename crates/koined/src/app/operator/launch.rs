//! Sessions opened from the panel through a host's launcher. The control
//! plane checks the command against what the launcher announced; the
//! launcher checks it again before running anything.

use chrono::{DateTime, Duration, Utc};
use koine_protocol::launch::{FEATURE_WAKE, LAUNCHER_KIND, LaunchCommand};
use koine_protocol::{AgentCard, AgentIdentity, MessageId};

use super::{Operator, OperatorError, new_message_id};
use crate::domain::audit::{AuditAction, AuditEvent};
use crate::domain::operator::OperatorMessage;

/// How long a first message waits for its session's agent to connect.
pub const FIRST_MESSAGE_TTL: Duration = Duration::minutes(10);

/// A first message waiting for the agent of a session opened from the panel.
#[derive(Debug, Clone)]
pub(super) struct FirstMessage {
    /// The launcher asked, and the command's message.
    launcher: AgentIdentity,
    command: MessageId,
    by: String,
    namespace: koine_protocol::Namespace,
    host: String,
    project: String,
    client: String,
    text: String,
    asked_at: DateTime<Utc>,
}

/// How a launcher's answer to a command it did not carry out starts.
const REFUSED: &str = "Not done:";

impl FirstMessage {
    /// Whether both wait for the same agent.
    fn same_place(&self, other: &Self) -> bool {
        (&self.namespace, &self.host, &self.project, &self.client)
            == (&other.namespace, &other.host, &other.project, &other.client)
    }

    fn matches(&self, card: &AgentCard) -> bool {
        card.online
            && card.namespace == self.namespace
            && card.host == self.host
            && card.cwd == self.project
            && card.kind.as_str() == self.client
            && card.since >= self.asked_at
    }
}

pub(super) fn is_launcher(card: &AgentCard) -> bool {
    card.kind.as_str() == LAUNCHER_KIND && card.launcher.is_some()
}

impl Operator {
    /// Whether `agent` is a launcher, as its card says: its messages are
    /// replies to what the panel asked, not a chat.
    pub fn is_launcher(&self, agent: &koine_protocol::AgentIdentity) -> bool {
        self.live.get(agent).is_some_and(|c| is_launcher(&c))
    }

    /// Online launchers, for the panel.
    pub fn launchers(&self) -> Vec<AgentCard> {
        self.live
            .snapshot()
            .into_iter()
            .filter(|c| c.online && is_launcher(c))
            .collect()
    }

    /// Sends `command` from administrator `by` to the launcher `to`, after
    /// checking it against the launcher's card. With `first_message`, that
    /// text goes to the agent of the session opened or woken once it connects.
    pub async fn launch(
        &self,
        by: &str,
        to: &str,
        command: LaunchCommand,
        first_message: Option<String>,
    ) -> Result<OperatorMessage, OperatorError> {
        let to = AgentIdentity::parse(to).map_err(|e| OperatorError::Invalid(e.to_string()))?;
        let card = self
            .live
            .get(&to)
            .filter(|c| c.online && is_launcher(c))
            .ok_or_else(|| OperatorError::Offline(to.clone()))?;
        let info = card.launcher.clone().unwrap_or_default();
        let (text, action, subject) = match &command {
            LaunchCommand::Start { client, project } => {
                if !info.clients.contains(client) {
                    return Err(OperatorError::Invalid(format!(
                        "{client} is not installed on {}",
                        card.host
                    )));
                }
                if !info.projects.contains(project) {
                    return Err(OperatorError::Invalid(format!(
                        "{project} is not offered by {}",
                        card.host
                    )));
                }
                (
                    format!("Open {client} in {project}"),
                    AuditAction::SessionLaunched,
                    format!("{to} {client} {project}"),
                )
            }
            LaunchCommand::Stop { session } => {
                if !info.sessions.iter().any(|s| &s.name == session) {
                    return Err(OperatorError::Invalid(format!(
                        "{session} is not open on {}",
                        card.host
                    )));
                }
                (
                    format!("Close {session}"),
                    AuditAction::SessionClosed,
                    format!("{to} {session}"),
                )
            }
            LaunchCommand::Wake { session } => {
                if !info.has(FEATURE_WAKE) {
                    return Err(OperatorError::Invalid(format!(
                        "the launcher of {} does not wake sessions: update koine there",
                        card.host
                    )));
                }
                if !info.sessions.iter().any(|s| &s.name == session) {
                    return Err(OperatorError::Invalid(format!(
                        "{session} is not open on {}",
                        card.host
                    )));
                }
                (
                    format!("Wake {session}"),
                    AuditAction::SessionWoken,
                    format!("{to} {session}"),
                )
            }
            LaunchCommand::Watch { .. }
            | LaunchCommand::Keys { .. }
            | LaunchCommand::Fit { .. }
            | LaunchCommand::Unfit { .. }
            | LaunchCommand::History { .. } => {
                return Err(OperatorError::Invalid(
                    "terminal commands are not sent as messages".into(),
                ));
            }
        };
        // Whose agent is about to connect.
        let awaited = match &command {
            LaunchCommand::Start { client, project } => Some((client, project)),
            LaunchCommand::Wake { session } => info
                .sessions
                .iter()
                .find(|s| &s.name == session)
                .map(|s| (&s.client, &s.project)),
            _ => None,
        };
        let command_id = new_message_id();
        let first = match (awaited, first_message.map(|t| t.trim().to_owned())) {
            (Some((client, project)), Some(text)) if !text.is_empty() => {
                super::check_message(&text, &[])?;
                Some(FirstMessage {
                    launcher: to.clone(),
                    command: command_id.clone(),
                    by: by.to_owned(),
                    namespace: to.namespace().clone(),
                    host: card.host.clone(),
                    project: project.clone(),
                    client: client.clone(),
                    text,
                    asked_at: self.clock.now(),
                })
            }
            _ => None,
        };
        self.ensure_card(to.namespace()).await?;
        let mut env = self.envelope(command_id.clone(), None, text, Vec::new());
        let started = match &command {
            LaunchCommand::Start { client, project } => Some((client.clone(), project.clone())),
            _ => None,
        };
        env.launch = Some(command);
        // Before asking: the answer may come at once.
        if let Some(first) = first {
            self.first_messages
                .lock()
                .expect("first messages")
                .push(first);
        }
        let message = match self.deliver(by, to.namespace(), env, to.agent_id()).await {
            Ok(message) => message,
            Err(e) => {
                self.drop_first_message(&to, &command_id);
                return Err(e);
            }
        };
        if let Some((client, project)) = started {
            self.session_launched(&to.to_string(), &card.host, &client, &project);
        }
        super::record(
            &*self.store,
            &AuditEvent::new(message.at, action, subject, by),
        );
        Ok(message)
    }

    fn drop_first_message(&self, launcher: &AgentIdentity, command: &MessageId) {
        self.first_messages
            .lock()
            .expect("first messages")
            .retain(|m| &m.launcher != launcher || &m.command != command);
    }

    /// A launcher answered `command`. Refused, its first message goes: the
    /// next session there is another one. Carried out, those asked before
    /// for the same place go, whose sessions ended without connecting.
    pub(super) fn launcher_answered(
        &self,
        launcher: &AgentIdentity,
        command: &MessageId,
        text: &str,
    ) {
        if let Some(why) = text.strip_prefix(REFUSED) {
            self.open_refused(launcher, command, why);
            return self.drop_first_message(launcher, command);
        }
        let mut waiting = self.first_messages.lock().expect("first messages");
        let Some(at) = waiting
            .iter()
            .position(|m| &m.launcher == launcher && &m.command == command)
        else {
            return;
        };
        let current = waiting[at].clone();
        let mut i = 0;
        waiting.retain(|m| {
            i += 1;
            i > at || !m.same_place(&current)
        });
    }

    /// Delivers waiting first messages as their sessions' agents connect.
    /// Runs until the card feed closes.
    pub async fn deliver_first_messages(self: std::sync::Arc<Self>) {
        let (_, mut changes) = self.live.follow();
        loop {
            let change = match changes.recv().await {
                Ok(change) => change,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            };
            let crate::app::live::CardChange::Updated(card) = change else {
                continue;
            };
            let due = {
                let now = self.clock.now();
                let mut waiting = self.first_messages.lock().expect("first messages");
                waiting.retain(|m| now - m.asked_at < FIRST_MESSAGE_TTL);
                let at = waiting.iter().position(|m| m.matches(&card));
                at.map(|i| waiting.remove(i))
            };
            if let Some(first) = due {
                let to = card.identity().to_string();
                if let Err(e) = self.send(&first.by, &to, first.text, Vec::new()).await {
                    tracing::warn!(agent = %to, "could not send the first message: {e}");
                }
            }
        }
    }
}
