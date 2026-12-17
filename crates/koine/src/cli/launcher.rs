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

use crate::adapters::logs::Journal;
use crate::adapters::machine;
use crate::adapters::mqtt::{self, BrokerUrl, BusOptions, Connection, MqttBus};
use crate::adapters::opencode_conversations::OpencodeConversations;
use crate::adapters::profiles::ProfileDir;
use crate::adapters::tls;
use crate::adapters::tmux::Tmux;
use crate::app::intake::{Intake, VerifyMode};
use crate::app::launcher::{Launcher, ProjectFinder, installed_clients};
use crate::config::{LauncherArgs, VERSION};
use crate::ports::BusPort;

/// Runs the launcher until interrupted.
pub async fn run(args: &LauncherArgs, journal: &Journal) -> anyhow::Result<()> {
    tls::install_crypto_provider();
    let tmux = Arc::new(Tmux::new(args.tmux.clone()).context("koine launcher needs tmux")?);
    let clients = installed_clients(std::env::var_os("PATH").as_deref());
    if clients.is_empty() {
        bail!("no client found on PATH (looked for codex, claude, agy and opencode)");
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
        .with_conversations(Arc::new(OpencodeConversations::from_env()));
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
        approvals: Vec::new(),
        launcher: Some(info.clone()),
        quota: None,
        os,
        arch,
        last_failure: None,
        quota_pause: None,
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

/// How often a watched session's screen is read; it is published only when
/// it changed.
const FRAME_EVERY: Duration = Duration::from_millis(250);

/// A session the panel watches.
struct Watched {
    /// Until when, unless the panel asks again.
    until: tokio::time::Instant,
    /// Digest of the last screen published; `None` sends the next one.
    last: Option<[u8; 32]>,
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
                // Terminal commands are not answered: the screen is the answer.
                if let LaunchCommand::Watch { session } | LaunchCommand::Keys { session, .. } = &command {
                    let session = session.clone();
                    let worker = launcher.clone();
                    let outcome = tokio::task::spawn_blocking(move || worker.handle(&command)).await?;
                    match outcome {
                        Err(reason) => tracing::warn!(%session, "refused a terminal command: {reason}"),
                        Ok(_) => {
                            let lease = tokio::time::Instant::now() + Duration::from_secs(WATCH_LEASE_SECS);
                            let watched = watching.entry(session).or_insert(Watched { until: lease, last: None });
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
    watching.retain(|_, w| w.until > now);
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
        if watched.last == Some(digest) {
            continue;
        }
        match bus.publish_screen(&screen).await {
            Ok(()) => watched.last = Some(digest),
            Err(e) => tracing::warn!(session = %name, "could not publish the screen: {e:#}"),
        }
    }
}

/// What tells two screens apart: their contents, cursor and size.
fn digest(screen: &Screen) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(screen.content.as_bytes());
    for n in [screen.cols, screen.rows, screen.cursor_x, screen.cursor_y] {
        h.update(n.to_le_bytes());
    }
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

fn hostname() -> String {
    std::process::Command::new("hostname")
        .arg("-s")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into())
}
