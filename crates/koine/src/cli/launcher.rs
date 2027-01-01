//! `koine launcher`: this host's launcher on the bus. It publishes what it
//! offers on its card and carries out the operator's signed commands.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use koine_protocol::launch::{
    LAUNCHER_KIND, LaunchCommand, LauncherInfo, Screen, WATCH_LEASE_SECS,
};
use koine_protocol::{
    AgentCard, AgentIdentity, AgentKind, Envelope, MessageId, SigningKey, Topics,
};
use sha2::{Digest, Sha256};

use crate::adapters::host::hostname;
use crate::adapters::logs::Journal;
use crate::adapters::machine;
use crate::adapters::mqtt::{self, BrokerUrl, BusOptions, Connection, MqttBus};
use crate::adapters::opencode_conversations::OpencodeConversations;
use crate::adapters::profiles::ProfileDir;
use crate::adapters::tls;
use crate::adapters::tmux::Tmux;
use crate::app::intake::{Intake, VerifyMode};
use crate::app::launcher::{
    Fitting, Launcher, ProjectFinder, codex_off_alt_screen, installed_clients,
};
use crate::config::{LauncherArgs, VERSION};
use crate::ports::BusPort;

/// Runs the launcher until interrupted.
pub async fn run(args: &LauncherArgs, journal: &Journal) -> anyhow::Result<()> {
    tls::install_crypto_provider();
    let tmux = Arc::new(Tmux::new(args.tmux.clone()).context("koine launcher needs tmux")?);
    let mut clients = installed_clients(std::env::var_os("PATH").as_deref());
    if clients.is_empty() {
        bail!("no client found on PATH (looked for codex, claude, agy and opencode)");
    }
    if !args.codex_alt_screen {
        codex_off_alt_screen(&mut clients, help_of);
    }
    let roots = args
        .roots
        .iter()
        .map(|r| {
            r.canonicalize()
                .with_context(|| format!("--root {} does not exist", r.display()))
        })
        .collect::<anyhow::Result<Vec<PathBuf>>>()?;

    let dirs = ProfileDir::from_env()?;
    let profile = machine::launcher_profile(&dirs, args.machine.as_deref()).await?;
    let signer = profile.signing_key()?;
    let identity = AgentIdentity::new(profile.namespace.clone(), profile.agent_id.clone());
    if let Some(dir) = crate::adapters::quota::default_state_dir() {
        journal.attach(&dir, &identity);
    }
    tracing::info!(%identity, version = VERSION, "launcher starting");

    let known = dirs.clone();
    let projects = Arc::new(ProjectFinder::new(
        Box::new(move || known.known_projects().unwrap_or_default()),
        roots,
    ));
    let mut launcher = Launcher::new(tmux.clone(), projects, clients)
        .with_conversations(Arc::new(OpencodeConversations::from_env()))
        .with_marks(tmux.clone());
    if args.terminal != crate::config::TerminalArg::Off {
        tracing::warn!(terminal = ?args.terminal, "the panel may use the sessions' terminals");
        launcher = launcher.with_terminal(args.terminal.into(), tmux);
    }
    let launcher = Arc::new(launcher);
    let info = current(&launcher).await?;

    let conn = Connection {
        url: BrokerUrl::parse(&profile.broker_url, false)?,
        credentials: Some((identity.to_string(), profile.token())),
        tls: tls::client_config(profile.ca_cert.as_deref())?,
    };
    let topics = Topics::new(identity.namespace().clone());
    let cards = mqtt::read_cards(&conn, &topics, &identity)
        .await
        .unwrap_or_default();
    if cards
        .iter()
        .any(|c| &c.id == identity.agent_id() && c.online)
        && mqtt::is_alive(&conn, &topics, &identity)
            .await
            .unwrap_or(false)
    {
        bail!("this machine's launcher ({identity}) is already running");
    }
    let (os, arch) = koine_protocol::card::local_platform();
    let card = AgentCard {
        id: identity.agent_id().clone(),
        alias: None,
        namespace: identity.namespace().clone(),
        kind: AgentKind::Other(LAUNCHER_KIND.into()),
        host: hostname(),
        cwd: std::env::var("HOME").unwrap_or_default(),
        description: "Opens client sessions from the panel".into(),
        online: true,
        since: chrono::Utc::now(),
        version: VERSION.to_owned(),
        public_key: Some(signer.public_key()),
        wake: false,
        group_modes: false,
        norms: false,
        for_user: false,
        prompts: false,
        approvals: Vec::new(),
        launcher: Some(info.clone()),
        quota: None,
        os,
        arch,
        last_failure: None,
        quota_pause: None,
        watches: Vec::new(),
    };
    let (bus, rx) = MqttBus::connect_with_cards(&conn, card, BusOptions::default(), cards)?;
    tracing::info!(%identity, "launcher running");
    serve(
        bus.clone(),
        rx,
        launcher,
        signer,
        identity,
        Duration::from_secs(args.refresh_secs),
        async {
            let _ = tokio::signal::ctrl_c().await;
        },
    )
    .await?;
    bus.shutdown().await;
    Ok(())
}

/// What `exe --help` prints, if it answers within a few seconds.
fn help_of(exe: &str) -> Option<String> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(exe)
        .arg("--help")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut out = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take()?, &mut out).ok()?;
    Some(out)
}

/// How often a watched session's screen is read; it is published only when
/// it changed.
const FRAME_EVERY: Duration = Duration::from_millis(250);

/// A session the panel watches.
struct Watched {
    /// Until when, unless the panel asks again.
    until: tokio::time::Instant,
    /// Digest of the last screen published; `None` sends the next one.
    last: Option<[u8; 32]>,
    /// Until when it keeps the panel's size, unless the panel asks again.
    fit_until: Option<tokio::time::Instant>,
}

/// Carries out the operator's commands from `rx` and keeps the card in
/// step with what `launcher` offers, until `stop` completes or `rx` closes.
/// While the panel watches a session, publishes its screen when it changes.
pub async fn serve(
    bus: Arc<MqttBus>,
    mut rx: tokio::sync::mpsc::Receiver<crate::ports::Received>,
    launcher: Arc<Launcher>,
    signer: SigningKey,
    identity: AgentIdentity,
    refresh_every: Duration,
    stop: impl std::future::Future<Output = ()>,
) -> anyhow::Result<()> {
    let intake = Intake::new(identity.agent_id().clone(), Vec::new(), VerifyMode::Strict);
    let mut last = current(&launcher).await?;
    let mut tick = tokio::time::interval(refresh_every);
    tick.tick().await;
    let mut frames = tokio::time::interval(FRAME_EVERY);
    frames.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut watching: HashMap<String, Watched> = HashMap::new();
    // No fit outlives the launcher that made it.
    restore_fitted(&launcher).await;
    let_answer(&launcher).await;
    tokio::pin!(stop);
    loop {
        tokio::select! {
            received = rx.recv() => {
                let Some((env, ack)) = received else { break };
                let accepted = intake.accept(env, &bus.agents().await);
                // A command runs once: a launcher that dies mid-way does not
                // replay it on restart.
                ack.settle();
                let Some(msg) = accepted else { continue };
                let Some(command) = msg.envelope.launch.clone() else {
                    tracing::debug!(from = %msg.envelope.from, "ignored a message that is not a command");
                    continue;
                };
                if !msg.from_user {
                    tracing::warn!(from = %msg.envelope.from, "refused a command not signed by the operator");
                    continue;
                }
                if let LaunchCommand::Fit { .. } | LaunchCommand::Unfit { .. } | LaunchCommand::History { .. } = &command {
                    terminal_command(&bus, &launcher, &mut watching, command).await?;
                    continue;
                }
                // Terminal commands are not answered: the screen is the answer.
                if let LaunchCommand::Watch { session } | LaunchCommand::Keys { session, .. } = &command {
                    let session = session.clone();
                    let worker = launcher.clone();
                    let outcome = tokio::task::spawn_blocking(move || worker.handle(&command)).await?;
                    match outcome {
                        Err(reason) => tracing::warn!(%session, "refused a terminal command: {reason}"),
                        Ok(_) => {
                            let lease = tokio::time::Instant::now() + Duration::from_secs(WATCH_LEASE_SECS);
                            let watched = watching.entry(session).or_insert(Watched { until: lease, last: None, fit_until: None });
                            watched.last = None;
                            if matches!(msg.envelope.launch, Some(LaunchCommand::Watch { .. })) {
                                watched.until = lease;
                            }
                        }
                    }
                    continue;
                }
                let worker = launcher.clone();
                let outcome = tokio::task::spawn_blocking(move || worker.handle(&command)).await?;
                let text = outcome.unwrap_or_else(|reason| format!("Not done: {reason}"));
                if let Err(e) = answer(&bus, &signer, &identity, &msg.envelope, text).await {
                    tracing::warn!("could not answer the operator: {e:#}");
                }
                refresh(&bus, &launcher, &mut last).await;
            }
            _ = tick.tick() => refresh(&bus, &launcher, &mut last).await,
            _ = frames.tick(), if !watching.is_empty() => {
                publish_screens(&bus, &launcher, &mut watching).await;
            }
            () = &mut stop => break,
        }
    }
    restore_fitted(&launcher).await;
    // The mark stays: a prompt open now can still be answered while the
    // launcher restarts. One that lets nobody type takes it back.
    Ok(())
}

async fn let_answer(launcher: &Arc<Launcher>) {
    let worker = launcher.clone();
    let _ = tokio::task::spawn_blocking(move || worker.let_answer()).await;
}

/// Gives back their own size to the launcher's fitted sessions.
async fn restore_fitted(launcher: &Arc<Launcher>) {
    let worker = launcher.clone();
    if let Ok(restored) = tokio::task::spawn_blocking(move || worker.restore_fitted()).await {
        for session in restored {
            tracing::info!(%session, "gave the session back its own size");
        }
    }
}

/// Carries out a fit, an unfit or a history request. None is answered as a
/// message: the screen, or the history on the screen topic, is the answer.
async fn terminal_command(
    bus: &MqttBus,
    launcher: &Arc<Launcher>,
    watching: &mut HashMap<String, Watched>,
    command: LaunchCommand,
) -> anyhow::Result<()> {
    let worker = launcher.clone();
    let lease = tokio::time::Instant::now() + Duration::from_secs(WATCH_LEASE_SECS);
    match command {
        LaunchCommand::Fit {
            session,
            cols,
            rows,
        } => {
            let outcome = tokio::task::spawn_blocking({
                let session = session.clone();
                move || worker.fit(&session, cols, rows)
            })
            .await?;
            match outcome {
                Err(reason) => tracing::warn!(%session, "refused to fit a session: {reason}"),
                Ok(fitting) => {
                    let watched = watching.entry(session).or_insert(Watched {
                        until: lease,
                        last: None,
                        fit_until: None,
                    });
                    watched.last = None;
                    watched.fit_until = (fitting == Fitting::Fitted).then_some(lease);
                }
            }
        }
        LaunchCommand::Unfit { session } => {
            let outcome = tokio::task::spawn_blocking({
                let session = session.clone();
                move || worker.unfit(&session)
            })
            .await?;
            if let Err(reason) = outcome {
                tracing::warn!(%session, "could not restore a session: {reason}");
            }
            if let Some(watched) = watching.get_mut(&session) {
                watched.fit_until = None;
                watched.last = None;
            }
        }
        LaunchCommand::History {
            session,
            request,
            lines,
        } => {
            let outcome = tokio::task::spawn_blocking({
                let session = session.clone();
                move || worker.history(&session, &request, lines)
            })
            .await?;
            match outcome {
                Err(reason) => tracing::warn!(%session, "refused a history request: {reason}"),
                Ok(history) => {
                    if let Err(e) = bus.publish_screen_history(&history).await {
                        tracing::warn!(%session, "could not publish the history: {e:#}");
                    }
                }
            }
        }
        LaunchCommand::Start { .. }
        | LaunchCommand::Stop { .. }
        | LaunchCommand::Wake { .. }
        | LaunchCommand::Watch { .. }
        | LaunchCommand::Keys { .. } => {}
    }
    Ok(())
}

/// Publishes the screens of the watched sessions that changed, and stops
/// watching those whose lease ended or that can no longer be read.
async fn publish_screens(
    bus: &MqttBus,
    launcher: &Arc<Launcher>,
    watching: &mut HashMap<String, Watched>,
) {
    let now = tokio::time::Instant::now();
    // A fit nobody renewed ends: the panel went away.
    let ended: Vec<String> = watching
        .iter()
        .filter(|(_, w)| w.fit_until.is_some_and(|t| t <= now))
        .map(|(name, _)| name.clone())
        .collect();
    for name in ended {
        unfit(launcher, &name).await;
        if let Some(w) = watching.get_mut(&name) {
            w.fit_until = None;
            w.last = None;
        }
    }
    watching.retain(|_, w| w.until > now || w.fit_until.is_some());
    let names: Vec<String> = watching.keys().cloned().collect();
    let worker = launcher.clone();
    let Ok(screens) = tokio::task::spawn_blocking(move || {
        names
            .into_iter()
            .map(|name| {
                let screen = worker.capture(&name);
                (name, screen)
            })
            .collect::<Vec<_>>()
    })
    .await
    else {
        return;
    };
    for (name, screen) in screens {
        let screen = match screen {
            Ok(screen) => screen,
            Err(reason) => {
                tracing::info!(session = %name, "stopped watching: {reason}");
                watching.remove(&name);
                continue;
            }
        };
        let digest = digest(&screen);
        let Some(watched) = watching.get_mut(&name) else {
            continue;
        };
        // Someone attached on the host: tmux's hook already gave them the
        // session at their size; the mark and the hook go too.
        if screen.attached && watched.fit_until.is_some() {
            watched.fit_until = None;
            unfit(launcher, &name).await;
        }
        if watched.until <= now {
            continue;
        }
        if watched.last == Some(digest) {
            continue;
        }
        match bus.publish_screen(&screen).await {
            Ok(()) => watched.last = Some(digest),
            Err(e) => tracing::warn!(session = %name, "could not publish the screen: {e:#}"),
        }
    }
}

async fn unfit(launcher: &Arc<Launcher>, session: &str) {
    let worker = launcher.clone();
    let name = session.to_owned();
    match tokio::task::spawn_blocking(move || worker.unfit(&name)).await {
        Ok(Ok(())) => tracing::info!(%session, "gave the session back its own size"),
        Ok(Err(reason)) => tracing::warn!(%session, "could not restore a session: {reason}"),
        Err(e) => tracing::warn!(%session, "could not restore a session: {e}"),
    }
}

/// What tells two screens apart: their contents, cursor, size and state.
fn digest(screen: &Screen) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(screen.content.as_bytes());
    for n in [screen.cols, screen.rows, screen.cursor_x, screen.cursor_y] {
        h.update(n.to_le_bytes());
    }
    h.update(screen.history.to_le_bytes());
    h.update([
        u8::from(screen.alternate),
        u8::from(screen.fitted),
        u8::from(screen.attached),
    ]);
    h.finalize().into()
}

async fn current(launcher: &Arc<Launcher>) -> anyhow::Result<LauncherInfo> {
    let launcher = launcher.clone();
    Ok(tokio::task::spawn_blocking(move || launcher.info()).await?)
}

/// Republishes the card when what the launcher offers changed.
async fn refresh(bus: &MqttBus, launcher: &Arc<Launcher>, last: &mut LauncherInfo) {
    let Ok(info) = current(launcher).await else {
        return;
    };
    if &info == last {
        return;
    }
    let published = info.clone();
    match bus
        .update_card(|card| card.launcher = Some(published))
        .await
    {
        Ok(()) => *last = info,
        Err(e) => tracing::warn!("could not update the launcher card: {e:#}"),
    }
}

async fn answer(
    bus: &MqttBus,
    signer: &SigningKey,
    me: &AgentIdentity,
    command: &Envelope,
    text: String,
) -> anyhow::Result<()> {
    let mut env = Envelope {
        id: MessageId::parse(uuid::Uuid::new_v4().to_string())?,
        from: me.agent_id().clone(),
        to: Some(command.from.clone()),
        group: None,
        wake: false,
        fyi: false,
        for_user: None,
        launch: None,
        text,
        in_reply_to: Some(command.id.clone()),
        hops: command.hops + 1,
        sent_at: chrono::Utc::now(),
        attachments: Vec::new(),
        signature: None,
    };
    signer.sign(&mut env);
    bus.publish(&env).await
}
