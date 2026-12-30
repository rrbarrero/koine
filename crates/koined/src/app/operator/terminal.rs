//! The terminals of launcher sessions in the panel. koined sends the
//! launcher signed commands to watch a session, fit it to the screens
//! watching it, read its history and type into it, and relays what the
//! launcher publishes. Nothing of it is kept but the audit trail, which
//! records how much was typed, never what.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hmac::{Hmac, KeyInit, Mac};
use koine_protocol::launch::{
    FEATURE_FIT, FEATURE_HISTORY, FIT_MAX_COLS, FIT_MAX_ROWS, FIT_MIN_COLS, FIT_MIN_ROWS, Input,
    LaunchCommand, LauncherInfo, MAX_HISTORY_LINES, Screen, ScreenHistory, TerminalAccess,
    check_input, check_request, needed_features, typed_chars,
};
use koine_protocol::{AgentCard, AgentIdentity, Topic};
use sha2::Sha256;
use tokio::sync::{broadcast, watch};

use super::{Operator, OperatorError, new_message_id};
use crate::domain::audit::{AuditAction, AuditEvent};

/// Screens kept for a slow panel before it skips to the latest.
pub(super) const SCREENS_CAPACITY: usize = 32;

/// Histories kept for the requests waiting on them.
pub(super) const HISTORIES_CAPACITY: usize = 8;

/// How long a history request waits for the launcher.
const HISTORY_WAIT: Duration = Duration::from_secs(5);

/// How long a typing request's id is remembered.
const TYPED_FOR: Duration = Duration::from_secs(600);

/// Most typing request ids remembered.
const TYPED_KEPT: usize = 1024;

/// A screen and the launcher that published it.
#[derive(Debug, Clone)]
pub struct LauncherScreen {
    /// The launcher.
    pub launcher: AgentIdentity,
    /// The screen.
    pub screen: Screen,
}

/// A history and the launcher that sent it.
#[derive(Debug, Clone)]
pub struct LauncherHistory {
    /// The launcher.
    pub launcher: AgentIdentity,
    /// The history.
    pub history: ScreenHistory,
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
    /// This viewer, among the session's.
    viewer: u64,
    /// The size this viewer asked the session to fit, if it may.
    size: Option<(u16, u16)>,
}

impl Watch {
    /// Whether `s` is a screen of this terminal.
    pub fn shows(&self, s: &LauncherScreen) -> bool {
        s.launcher == self.launcher && s.screen.session == self.session
    }

    /// The size this viewer asked for and may have.
    pub fn size(&self) -> Option<(u16, u16)> {
        self.size
    }
}

type SessionKey = (AgentIdentity, String);

/// A viewer and the size it asks for, if any.
type Viewer = (u64, Option<(u16, u16)>);

/// The outcome of a typing request, kept for its repeats.
type Typed = Result<(), OperatorError>;

/// A typing request seen recently.
struct Request {
    /// Keyed digest of what it types, never the text.
    digest: [u8; 32],
    at: std::time::Instant,
    done: watch::Receiver<Option<Typed>>,
}

/// What koined keeps about the panel's terminals while it runs.
pub(super) struct TerminalState {
    /// Viewers by session, with the size each asks for.
    viewers: Mutex<HashMap<SessionKey, Vec<Viewer>>>,
    next_viewer: std::sync::atomic::AtomicU64,
    /// The size last asked of each fitted session.
    fitted: Mutex<HashMap<SessionKey, (u16, u16)>>,
    /// Typing requests by administrator and id.
    typed: Mutex<HashMap<(String, String), Request>>,
    /// Key of the digests in `typed`.
    key: [u8; 32],
}

impl TerminalState {
    pub(super) fn new(key: [u8; 32]) -> Self {
        Self {
            viewers: Mutex::default(),
            next_viewer: std::sync::atomic::AtomicU64::new(1),
            fitted: Mutex::default(),
            typed: Mutex::default(),
            key,
        }
    }

    /// The smallest size the viewers of `key` ask for.
    fn wanted(&self, key: &SessionKey) -> Option<(u16, u16)> {
        smallest(
            self.viewers
                .lock()
                .expect("viewers")
                .get(key)
                .map(Vec::as_slice)
                .unwrap_or_default(),
        )
    }

    fn digest(&self, launcher: &str, session: &str, input: &[Input]) -> [u8; 32] {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.key).expect("any key length");
        for part in [launcher.as_bytes(), b"\0", session.as_bytes(), b"\0"] {
            mac.update(part);
        }
        mac.update(&serde_json::to_vec(input).expect("input serializes"));
        mac.finalize().into_bytes().into()
    }
}

/// The smallest columns and the smallest rows among `viewers`' sizes: what
/// fits every screen that asks.
fn smallest(viewers: &[Viewer]) -> Option<(u16, u16)> {
    let sizes = viewers.iter().filter_map(|(_, s)| *s);
    sizes.reduce(|(c, r), (c2, r2)| (c.min(c2), r.min(r2)))
}

/// `size` within what a launcher fits.
fn clamp_size((cols, rows): (u16, u16)) -> (u16, u16) {
    (
        cols.clamp(FIT_MIN_COLS, FIT_MAX_COLS),
        rows.clamp(FIT_MIN_ROWS, FIT_MAX_ROWS),
    )
}

/// A copy of a typing request's outcome for its repeats.
fn repeat(outcome: &Typed) -> Typed {
    match outcome {
        Ok(()) => Ok(()),
        Err(OperatorError::Invalid(m)) => Err(OperatorError::Invalid(m.clone())),
        Err(OperatorError::Forbidden(m)) => Err(OperatorError::Forbidden(m.clone())),
        Err(OperatorError::Offline(a)) => Err(OperatorError::Offline(a.clone())),
        Err(e) => Err(OperatorError::Broker(e.to_string())),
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
    /// `by`: the launcher publishes its screen while it changes. With
    /// `size`, and if the launcher allows typing and fits sessions, the
    /// session also fits the smallest of the screens that ask.
    pub async fn watch_terminal(
        &self,
        by: &str,
        id: &str,
        session: &str,
        size: Option<(u16, u16)>,
    ) -> Result<Watch, OperatorError> {
        let (to, card) = self.terminal_card(id, session, TerminalAccess::can_view)?;
        let info = card.launcher.unwrap_or_default();
        let size = size
            .filter(|_| info.terminal.can_type() && info.has(FEATURE_FIT))
            .map(clamp_size);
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
        let viewer = self
            .terminals
            .next_viewer
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let key = (to.clone(), session.to_owned());
        self.terminals
            .viewers
            .lock()
            .expect("viewers")
            .entry(key.clone())
            .or_default()
            .push((viewer, size));
        let watch = Watch {
            launcher: to,
            session: session.to_owned(),
            by: by.to_owned(),
            screens,
            viewer,
            size,
        };
        if size.is_some()
            && let Err(e) = self.fit(&key, by).await
        {
            tracing::warn!(launcher = %key.0, session = %key.1, "could not ask for a fit: {e}");
        }
        Ok(watch)
    }

    /// Sends the launcher the size the viewers of `key` ask for, if any;
    /// the audit trail records each new size.
    async fn fit(&self, key: &SessionKey, by: &str) -> Result<(), OperatorError> {
        let Some((cols, rows)) = self.terminals.wanted(key) else {
            return Ok(());
        };
        let (to, session) = key;
        self.command(
            to,
            LaunchCommand::Fit {
                session: session.clone(),
                cols,
                rows,
            },
        )
        .await?;
        let before = self
            .terminals
            .fitted
            .lock()
            .expect("fitted")
            .insert(key.clone(), (cols, rows));
        if before != Some((cols, rows)) {
            super::record(
                &*self.store,
                &AuditEvent::new(
                    self.clock.now(),
                    AuditAction::TerminalFitted,
                    format!("{to} {session} {cols}x{rows}"),
                    by,
                ),
            );
        }
        Ok(())
    }

    /// Keeps `watch` going: the launcher stops publishing, and gives a
    /// fitted session back its size, a while after the last request.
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
        .await?;
        if watch.size.is_some()
            && let Err(e) = self.fit(&(to, watch.session.clone()), &watch.by).await
        {
            tracing::warn!(session = %watch.session, "could not ask for a fit: {e}");
        }
        Ok(())
    }

    /// Records that the panel stopped watching. When it was the last screen
    /// asking for a fit, nothing more is asked: the launcher's lease ends
    /// within 30 s and the session gets its size back, while a viewer that
    /// comes back sooner (a rotated phone) refits it without a resize in
    /// between.
    pub fn end_watch(&self, watch: &Watch) {
        let key = (watch.launcher.clone(), watch.session.clone());
        let left = {
            let mut viewers = self.terminals.viewers.lock().expect("viewers");
            let list = viewers.entry(key.clone()).or_default();
            list.retain(|(v, _)| *v != watch.viewer);
            let left = smallest(list);
            if list.is_empty() {
                viewers.remove(&key);
            }
            left
        };
        super::record(
            &*self.store,
            &AuditEvent::new(
                self.clock.now(),
                AuditAction::TerminalViewEnded,
                format!("{} {}", watch.launcher, watch.session),
                &watch.by,
            ),
        );
        if watch.size.is_some()
            && left.is_none()
            && self
                .terminals
                .fitted
                .lock()
                .expect("fitted")
                .remove(&key)
                .is_some()
        {
            super::record(
                &*self.store,
                &AuditEvent::new(
                    self.clock.now(),
                    AuditAction::TerminalFitEnded,
                    format!("{} {}", watch.launcher, watch.session),
                    &watch.by,
                ),
            );
        }
    }

    /// The last `lines` lines of `session`'s history with its screen, read
    /// by administrator `by`. The audit trail records how many lines, never
    /// what they say.
    pub async fn history(
        &self,
        by: &str,
        id: &str,
        session: &str,
        lines: u32,
    ) -> Result<ScreenHistory, OperatorError> {
        let (to, card) = self.terminal_card(id, session, TerminalAccess::can_view)?;
        if !card.launcher.unwrap_or_default().has(FEATURE_HISTORY) {
            return Err(OperatorError::Forbidden(format!(
                "the launcher on {} does not send history: update koine there",
                card.host
            )));
        }
        let request = uuid::Uuid::new_v4().to_string();
        let mut histories = self.histories.subscribe();
        self.command(
            &to,
            LaunchCommand::History {
                session: session.to_owned(),
                request: request.clone(),
                lines: lines.clamp(1, MAX_HISTORY_LINES),
            },
        )
        .await?;
        let wait = async {
            loop {
                match histories.recv().await {
                    Ok(h) if h.launcher == to && h.history.request == request => {
                        return Some(h.history);
                    }
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            }
        };
        let history = tokio::time::timeout(HISTORY_WAIT, wait)
            .await
            .ok()
            .flatten()
            .filter(|h| h.session == session)
            .ok_or_else(|| {
                OperatorError::Broker(format!("{} did not send the history in time", card.host))
            })?;
        super::record(
            &*self.store,
            &AuditEvent::new(
                self.clock.now(),
                AuditAction::TerminalHistoryViewed,
                format!("{to} {session} {} lines", history.lines),
                by,
            ),
        );
        Ok(history)
    }

    /// Types `input` into `session` of the launcher `id` for administrator
    /// `by`. The audit trail records how many characters and which named
    /// keys, never the text. A `request` id types once: a repeat of it (a
    /// browser resending a request whose connection dropped) gets the first
    /// one's outcome, and a repeat with other keys is refused.
    pub async fn type_into(
        self: &Arc<Self>,
        by: &str,
        id: &str,
        session: &str,
        input: Vec<Input>,
        request: Option<String>,
    ) -> Result<(), OperatorError> {
        let Some(request) = request else {
            return self.type_now(by, id, session, input).await;
        };
        check_request(&request).map_err(OperatorError::Invalid)?;
        let digest = self.terminals.digest(id, session, &input);
        let key = (by.to_owned(), request);
        let (done, mut wait) = {
            let mut typed = self.terminals.typed.lock().expect("typed");
            let now = std::time::Instant::now();
            typed.retain(|_, r| now.duration_since(r.at) < TYPED_FOR);
            if let Some(seen) = typed.get(&key) {
                if seen.digest != digest {
                    return Err(OperatorError::Invalid(
                        "this request id was already used to type something else".into(),
                    ));
                }
                (None, seen.done.clone())
            } else {
                if typed.len() >= TYPED_KEPT
                    && let Some(oldest) = typed
                        .iter()
                        .min_by_key(|(_, r)| r.at)
                        .map(|(k, _)| k.clone())
                {
                    typed.remove(&oldest);
                }
                let (tx, rx) = watch::channel(None);
                typed.insert(
                    key,
                    Request {
                        digest,
                        at: now,
                        done: rx.clone(),
                    },
                );
                (Some(tx), rx)
            }
        };
        if let Some(done) = done {
            // Typed to the end even if the browser hangs up meanwhile, so a
            // repeat learns how it went.
            let operator = self.clone();
            let (by, id, session) = (by.to_owned(), id.to_owned(), session.to_owned());
            tokio::spawn(async move {
                let outcome = operator.type_now(&by, &id, &session, input).await;
                done.send_replace(Some(outcome));
            });
        }
        match wait.wait_for(Option::is_some).await {
            Ok(outcome) => repeat(outcome.as_ref().expect("set")),
            Err(_) => Err(OperatorError::Broker("typing stopped half way".into())),
        }
    }

    async fn type_now(
        &self,
        by: &str,
        id: &str,
        session: &str,
        input: Vec<Input>,
    ) -> Result<(), OperatorError> {
        check_input(&input).map_err(OperatorError::Invalid)?;
        let (to, card) = self.terminal_card(id, session, TerminalAccess::can_type)?;
        let info = card.launcher.unwrap_or_default();
        if let Some(missing) = needed_features(&input).into_iter().find(|f| !info.has(f)) {
            return Err(OperatorError::Forbidden(format!(
                "the launcher on {} does not type {} keys: update koine there",
                card.host,
                missing.replace('_', " ")
            )));
        }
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
        let may_see = |session: &str| {
            self.live
                .get(&launcher)
                .filter(|c| c.online && super::launch::is_launcher(c))
                .and_then(|c| c.launcher)
                .is_some_and(|info: LauncherInfo| {
                    info.terminal.can_view() && info.sessions.iter().any(|s| s.name == session)
                })
        };
        if let Ok(screen) = serde_json::from_slice::<Screen>(payload) {
            if !may_see(&screen.session) {
                tracing::debug!(%launcher, session = %screen.session, "dropped a screen nobody may see");
                return;
            }
            // No receiver means nobody watches.
            let _ = self.screens.send(LauncherScreen { launcher, screen });
        } else if let Ok(history) = serde_json::from_slice::<ScreenHistory>(payload) {
            if !may_see(&history.session) {
                tracing::debug!(%launcher, session = %history.session, "dropped a history nobody may see");
                return;
            }
            let _ = self.histories.send(LauncherHistory { launcher, history });
        } else {
            tracing::debug!(%launcher, "dropped a malformed screen");
        }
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
    fn the_smallest_screen_that_asks_wins() {
        assert_eq!(smallest(&[]), None);
        assert_eq!(smallest(&[(1, None)]), None, "a computer does not ask");
        assert_eq!(
            smallest(&[(1, Some((46, 30))), (2, None), (3, Some((60, 20)))]),
            Some((46, 20))
        );
        assert_eq!(clamp_size((10, 5)), (FIT_MIN_COLS, FIT_MIN_ROWS));
        assert_eq!(clamp_size((900, 900)), (FIT_MAX_COLS, FIT_MAX_ROWS));
    }

    #[test]
    fn the_typing_digest_is_keyed_and_covers_where_and_what() {
        let a = TerminalState::new([1; 32]);
        let b = TerminalState::new([2; 32]);
        let input = [Input::Text("secret".into())];
        let d = a.digest("l", "s", &input);
        assert_eq!(d, a.digest("l", "s", &input));
        assert_ne!(d, b.digest("l", "s", &input), "keyed");
        assert_ne!(d, a.digest("l", "t", &input));
        assert_ne!(d, a.digest("l", "s", &[Input::Text("secreT".into())]));
        assert!(!String::from_utf8_lossy(&d).contains("secret"));
    }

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
