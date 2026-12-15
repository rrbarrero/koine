//! The terminals of launcher sessions in the panel. koined sends the
//! launcher signed commands to watch a session and to type into it, and
//! relays the screens the launcher publishes. Nothing of it is kept but the
//! audit trail, which records how much was typed, never what.

use koine_protocol::launch::{
    Input, LaunchCommand, LauncherInfo, Screen, TerminalAccess, check_input, typed_chars,
};
use koine_protocol::{AgentCard, AgentIdentity, Topic};
use tokio::sync::broadcast;

use super::{Operator, OperatorError, new_message_id};
use crate::domain::audit::{AuditAction, AuditEvent};

/// Screens kept for a slow panel before it skips to the latest.
pub(super) const SCREENS_CAPACITY: usize = 32;

/// A screen and the launcher that published it.
#[derive(Debug, Clone)]
pub struct LauncherScreen {
    /// The launcher.
    pub launcher: AgentIdentity,
    /// The screen.
    pub screen: Screen,
}

/// A terminal the panel watches.
pub struct Watch {
    /// The launcher.
    pub launcher: AgentIdentity,
    /// Its session.
    pub session: String,
    /// Administrator watching.
    pub by: String,
    /// Screens of every watched session; keep those of this one.
    pub screens: broadcast::Receiver<LauncherScreen>,
}

impl Watch {
    /// Whether `s` is a screen of this terminal.
    pub fn shows(&self, s: &LauncherScreen) -> bool {
        s.launcher == self.launcher && s.screen.session == self.session
    }
}

impl Operator {
    /// The online launcher `id`, allowing `allowed` access, with `session`
    /// open.
    fn terminal_card(
        &self,
        id: &str,
        session: &str,
        allowed: fn(TerminalAccess) -> bool,
    ) -> Result<(AgentIdentity, AgentCard), OperatorError> {
        let to = AgentIdentity::parse(id).map_err(|e| OperatorError::Invalid(e.to_string()))?;
        let card = self
            .live
            .get(&to)
            .filter(|c| c.online && super::launch::is_launcher(c))
            .ok_or_else(|| OperatorError::Offline(to.clone()))?;
        let info: LauncherInfo = card.launcher.clone().unwrap_or_default();
        if !allowed(info.terminal) {
            return Err(OperatorError::Forbidden(format!(
                "{} does not allow it: start its launcher with --terminal {}",
                card.host,
                if allowed(TerminalAccess::View) {
                    "view"
                } else {
                    "control"
                }
            )));
        }
        if !info.sessions.iter().any(|s| s.name == session) {
            return Err(OperatorError::Invalid(format!(
                "{session} is not open on {}",
                card.host
            )));
        }
        Ok((to, card))
    }

    /// Sends `command` to the launcher `to`, signed, without keeping it in
    /// the conversation: it is not a message to read.
    async fn command(
        &self,
        to: &AgentIdentity,
        command: LaunchCommand,
    ) -> Result<(), OperatorError> {
        self.ensure_card(to.namespace()).await?;
        let mut env = self.envelope(new_message_id(), None, String::new(), Vec::new());
        env.launch = Some(command);
        env.to = Some(to.agent_id().clone());
        self.key.sign(&mut env);
        self.bus
            .deliver(to.namespace(), &env)
            .await
            .map_err(|e| OperatorError::Broker(format!("{e:#}")))
    }

    /// Starts watching `session` of the launcher `id` for administrator
    /// `by`: the launcher publishes its screen while it changes.
    pub async fn watch_terminal(
        &self,
        by: &str,
        id: &str,
        session: &str,
    ) -> Result<Watch, OperatorError> {
        let (to, _) = self.terminal_card(id, session, TerminalAccess::can_view)?;
        let screens = self.screens.subscribe();
        self.command(
            &to,
            LaunchCommand::Watch {
                session: session.to_owned(),
            },
        )
        .await?;
        super::record(
            &*self.store,
            &AuditEvent::new(
                self.clock.now(),
                AuditAction::TerminalViewed,
                format!("{to} {session}"),
                by,
            ),
        );
        Ok(Watch {
            launcher: to,
            session: session.to_owned(),
            by: by.to_owned(),
            screens,
        })
    }

    /// Keeps `watch` going: the launcher stops publishing a while after the
    /// last request.
    pub async fn renew_watch(&self, watch: &Watch) -> Result<(), OperatorError> {
        let (to, _) = self.terminal_card(
            &watch.launcher.to_string(),
            &watch.session,
            TerminalAccess::can_view,
        )?;
        self.command(
            &to,
            LaunchCommand::Watch {
                session: watch.session.clone(),
            },
        )
        .await
    }

    /// Records that the panel stopped watching.
    pub fn end_watch(&self, watch: &Watch) {
        super::record(
            &*self.store,
            &AuditEvent::new(
                self.clock.now(),
                AuditAction::TerminalViewEnded,
                format!("{} {}", watch.launcher, watch.session),
                &watch.by,
            ),
        );
    }

    /// Types `input` into `session` of the launcher `id` for administrator
    /// `by`. The audit trail records how many characters and which named
    /// keys, never the text.
    pub async fn type_into(
        &self,
        by: &str,
        id: &str,
        session: &str,
        input: Vec<Input>,
    ) -> Result<(), OperatorError> {
        check_input(&input).map_err(OperatorError::Invalid)?;
        let (to, _) = self.terminal_card(id, session, TerminalAccess::can_type)?;
        let summary = input_summary(&input);
        self.command(
            &to,
            LaunchCommand::Keys {
                session: session.to_owned(),
                input,
            },
        )
        .await?;
        super::record(
            &*self.store,
            &AuditEvent::new(
                self.clock.now(),
                AuditAction::TerminalInput,
                format!("{to} {session} {summary}"),
                by,
            ),
        );
        Ok(())
    }

    /// Handles a publish on a launcher's screen topic: relays it if that
    /// launcher may show its terminals and the session is one of its own.
    pub fn receive_screen(&self, topic: &str, payload: &[u8]) {
        let Some((ns, Topic::Screen(id))) = Topic::parse(topic) else {
            return;
        };
        let launcher = AgentIdentity::new(ns, id);
        let Ok(screen) = serde_json::from_slice::<Screen>(payload) else {
            tracing::debug!(%launcher, "dropped a malformed screen");
            return;
        };
        let allowed = self
            .live
            .get(&launcher)
            .filter(|c| c.online && super::launch::is_launcher(c))
            .and_then(|c| c.launcher)
            .is_some_and(|info| {
                info.terminal.can_view() && info.sessions.iter().any(|s| s.name == screen.session)
            });
        if !allowed {
            tracing::debug!(%launcher, session = %screen.session, "dropped a screen nobody may see");
            return;
        }
        // No receiver means nobody watches.
        let _ = self.screens.send(LauncherScreen { launcher, screen });
    }
}

/// `<n> characters, keys a,b`: what the audit trail keeps of `input`.
fn input_summary(input: &[Input]) -> String {
    let chars = typed_chars(input);
    let keys: Vec<&str> = input
        .iter()
        .filter_map(|p| match p {
            Input::Key(k) => Some(k.as_str()),
            Input::Text(_) => None,
        })
        .collect();
    let mut out = format!(
        "{chars} {}",
        if chars == 1 {
            "character"
        } else {
            "characters"
        }
    );
    if !keys.is_empty() {
        out.push_str(", keys ");
        out.push_str(&keys.join(","));
    }
    out
}

#[cfg(test)]
mod tests {
    use koine_protocol::launch::NamedKey;

    use super::*;

    #[test]
    fn the_audit_keeps_the_length_and_the_keys_never_the_text() {
        let input = [
            Input::Text("secret".into()),
            Input::Key(NamedKey::Enter),
            Input::Text("2".into()),
            Input::Key(NamedKey::CtrlC),
        ];
        let summary = input_summary(&input);
        assert_eq!(summary, "7 characters, keys enter,ctrl_c");
        assert!(!summary.contains("secret"));
        assert_eq!(input_summary(&[Input::Text("2".into())]), "1 character");
    }
}
