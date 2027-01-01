//! Opens again, at once, the sessions of a group's agents that are not
//! connected, where a launcher can. The same rules for the panel and the
//! app: what can be opened, and why the rest cannot.

use chrono::{DateTime, Duration, Utc};
use koine_protocol::launch::{FEATURE_WAKE, LaunchCommand};
use koine_protocol::{AgentCard, AgentId, AgentIdentity, AgentKind, Group, Namespace};
use serde::Serialize;
use serde_json::{Value, json};

use super::launch::is_launcher;
use super::{Operator, OperatorError};
use crate::ports::StoreError;

/// Whether an agent's session can be opened from here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Way {
    /// By this launcher.
    Ready {
        /// Its identity.
        launcher: String,
    },
    /// Its session was just opened: it has yet to connect.
    Opening,
    /// Its session is still open, where OpenCode unloaded koine for being
    /// idle: it is woken, and keeps its conversation.
    Asleep {
        /// The launcher that has it.
        launcher: String,
        /// The session's name.
        session: String,
    },
    /// Its session is still open, where koine stopped: closing it comes
    /// first.
    StillOpen {
        /// The launcher that has it.
        launcher: String,
        /// The session's name.
        session: String,
    },
    /// No launcher runs on its machine: it is opened there by hand.
    NoLauncher,
    /// The launcher of its machine is not connected.
    NotConnected,
    /// The launcher does not find its client.
    NoClient,
    /// The launcher does not offer its folder.
    NoProject,
    /// It never connected, or its card is gone: nobody knows where it runs.
    Unknown,
    /// An administrator disabled it.
    Disabled,
}

/// How long a session just opened has for its agent to connect, before
/// koine is taken for stopped in it.
const OPENING: Duration = Duration::minutes(1);

/// How the session of the agent that `card` describes can be opened, given
/// every card.
pub fn way(card: &AgentCard, all: &[AgentCard], now: DateTime<Utc>) -> Way {
    let here: Vec<_> = all
        .iter()
        .filter(|l| is_launcher(l) && l.namespace == card.namespace && l.host == card.host)
        .collect();
    let online: Vec<_> = here
        .iter()
        .filter(|l| l.online)
        .filter_map(|l| Some((l.identity().to_string(), l.launcher.as_ref()?)))
        .collect();
    if online.is_empty() {
        return if here.is_empty() {
            Way::NoLauncher
        } else {
            Way::NotConnected
        };
    }
    let client = card.kind.as_str();
    for (launcher, info) in &online {
        let open = info
            .sessions
            .iter()
            .find(|s| s.client == client && s.project == card.cwd);
        if let Some(s) = open {
            if now - s.started_at < OPENING {
                return Way::Opening;
            }
            let (launcher, session) = (launcher.clone(), s.name.clone());
            return if card.kind == AgentKind::Opencode && info.has(FEATURE_WAKE) {
                Way::Asleep { launcher, session }
            } else {
                Way::StillOpen { launcher, session }
            };
        }
    }
    let with_client: Vec<_> = online
        .iter()
        .filter(|(_, info)| info.clients.iter().any(|c| c == client))
        .collect();
    match with_client
        .iter()
        .find(|(_, info)| info.projects.contains(&card.cwd))
    {
        Some((launcher, _)) => Way::Ready {
            launcher: launcher.clone(),
        },
        None if with_client.is_empty() => Way::NoClient,
        None => Way::NoProject,
    }
}

impl Operator {
    /// How to open the session of `id`; `None` if it is connected.
    fn way_to(
        &self,
        id: &AgentIdentity,
        all: &[AgentCard],
    ) -> Result<Option<(Option<AgentCard>, Way)>, StoreError> {
        let card = all.iter().find(|c| &c.identity() == id);
        if card.is_some_and(|c| c.online) {
            return Ok(None);
        }
        let way = match card {
            _ if self.store.agent(id)?.is_some_and(|a| !a.enabled) => Way::Disabled,
            Some(card) => way(card, all, self.clock.now()),
            None => Way::Unknown,
        };
        Ok(Some((card.cloned(), way)))
    }

    /// The members of `group` that are not connected, and how each could be.
    pub fn group_sessions(&self, ns: &Namespace, group: &Group) -> Result<Value, StoreError> {
        let all = self.live.snapshot();
        let mut offline = Vec::new();
        for member in &group.members {
            let id = AgentIdentity::new(ns.clone(), member.clone());
            let Some((card, way)) = self.way_to(&id, &all)? else {
                continue;
            };
            let mut row = json!({
                "agent": id.to_string(),
                "name": card.as_ref().map_or_else(
                    || member.to_string(),
                    |c| c.effective_alias().to_string(),
                ),
                "client": card.as_ref().map(|c| c.kind.as_str().to_owned()),
                "host": card.as_ref().map(|c| c.host.clone()),
                "project": card.as_ref().map(|c| c.cwd.clone()),
            });
            if let (Some(row), Value::Object(way)) = (row.as_object_mut(), json!(way)) {
                row.extend(way);
            }
            offline.push(row);
        }
        Ok(json!({ "members": group.members.len(), "offline": offline }))
    }

    /// Opens, or wakes, the sessions of `agents`, members of `group`, as they can be
    /// now, each with `first_message` once it connects. Says of each what
    /// was asked of its launcher, or why not.
    pub async fn open_group_sessions(
        &self,
        by: &str,
        ns: &Namespace,
        group: &Group,
        agents: &[AgentId],
        first_message: Option<&str>,
    ) -> Result<Value, OperatorError> {
        let all = self.live.snapshot();
        let (mut opened, mut failed) = (Vec::new(), Vec::new());
        for agent in agents {
            let id = AgentIdentity::new(ns.clone(), agent.clone());
            let found = if group.has(agent) {
                self.way_to(&id, &all)?
            } else {
                None
            };
            let (launcher, command) = match found {
                Some((Some(card), Way::Ready { launcher })) => (
                    launcher,
                    LaunchCommand::Start {
                        client: card.kind.as_str().to_owned(),
                        project: card.cwd,
                    },
                ),
                Some((_, Way::Asleep { launcher, session })) => {
                    (launcher, LaunchCommand::Wake { session })
                }
                _ => {
                    failed.push(
                        json!({ "agent": id.to_string(), "error": "it cannot be opened now" }),
                    );
                    continue;
                }
            };
            let first = first_message.map(str::to_owned);
            match self.launch(by, &launcher, command, first).await {
                Ok(m) => opened.push(json!({
                    "agent": id.to_string(), "launcher": launcher, "command": m.envelope.id,
                })),
                Err(e) => {
                    failed.push(json!({ "agent": id.to_string(), "error": e.to_string() }));
                }
            }
        }
        Ok(json!({ "opened": opened, "failed": failed }))
    }
}
