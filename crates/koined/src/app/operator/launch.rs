//! Sessions opened from the panel through a host's launcher. The control
//! plane checks the command against what the launcher announced; the
//! launcher checks it again before running anything.

use chrono::{DateTime, Duration, Utc};
use koine_protocol::launch::{LAUNCHER_KIND, LaunchCommand};
use koine_protocol::{AgentCard, AgentIdentity};

use super::{Operator, OperatorError, new_message_id};
use crate::domain::audit::{AuditAction, AuditEvent};
use crate::domain::operator::OperatorMessage;

/// How long a first message waits for its session's agent to connect.
pub const FIRST_MESSAGE_TTL: Duration = Duration::minutes(10);

/// A first message waiting for the agent of a session opened from the panel.
#[derive(Debug, Clone)]
pub(super) struct FirstMessage {
    by: String,
    namespace: koine_protocol::Namespace,
    host: String,
    project: String,
    client: String,
    text: String,
    asked_at: DateTime<Utc>,
}

impl FirstMessage {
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
    /// text goes to the new session's agent once it connects.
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
        let first = match (&command, first_message.map(|t| t.trim().to_owned())) {
            (LaunchCommand::Start { client, project }, Some(text)) if !text.is_empty() => {
                super::check_message(&text, &[])?;
                Some(FirstMessage {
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
        let mut env = self.envelope(new_message_id(), None, text, Vec::new());
        let started = match &command {
            LaunchCommand::Start { client, project } => Some((client.clone(), project.clone())),
            _ => None,
        };
        env.launch = Some(command);
        let message = self.deliver(by, to.namespace(), env, to.agent_id()).await?;
        if let Some((client, project)) = started {
            self.session_launched(&to.to_string(), &card.host, &client, &project);
        }
        super::record(
            &*self.store,
            &AuditEvent::new(message.at, action, subject, by),
        );
        if let Some(first) = first {
            self.first_messages
                .lock()
                .expect("first messages")
                .push(first);
        }
        Ok(message)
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
