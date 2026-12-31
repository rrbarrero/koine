//! Composition root of the `koine` binary: builds the adapters, wires them
//! into the use cases and serves MCP over stdio or loopback HTTP.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use clap::Parser;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use koine::adapters::alias_file::{AliasFile, starting_alias};
use koine::adapters::approvals;
use koine::adapters::blob_http::{HttpBlobStore, default_cache_dir};
use koine::adapters::blob_s3::{S3BlobStore, S3Location};
use koine::adapters::host::hostname;
use koine::adapters::logs::Journal;
use koine::adapters::machine;
use koine::adapters::mcp::McpServer;
use koine::adapters::mqtt::{self, BrokerUrl, BusOptions, Connection, MqttBus};
use koine::adapters::profiles::{ProfileDir, project_root, read_signing_key};
use koine::adapters::quota_reserve::{self, HttpReserves, PauseFile};
use koine::adapters::secrets::{Secret, read_secret_file};
use koine::adapters::telemetry_http::HttpTelemetry;
use koine::adapters::unread_file::UnreadFile;
use koine::adapters::wait_presence::WaitPresenceWatch;
use koine::adapters::{quota, targets, targets::codex, tls, wake::CommandTrigger};
use koine::app::inbox::Inbox;
use koine::app::intake::Intake;
use koine::app::quota as quota_app;
use koine::app::reserve::{self as reserve_app, GateSettings, QuotaGate};
use koine::app::service::BridgeService;
use koine::app::telemetry::{self, Telemetry, TelemetryTask};
use koine::app::wake::Wake;
use koine::cli::{clients, init, launcher, status, wait};
use koine::config::{BridgeArgs, Cli, Command, HookClient, InitArgs, VERSION, default_id};
use koine::ports::{BlobStore, BusPort};
use koine_protocol::telemetry::{Event as TelemetryEvent, field};
use koine_protocol::{AgentCard, AgentId, AgentIdentity, Alias, Namespace, SigningKey, Topics};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use rmcp::{ServiceExt, transport::stdio};
use tower_service::Service;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::prelude::*;

fn main() -> anyhow::Result<()> {
    let command = Cli::parse().command;
    // Fast path: `koine statusline` runs synchronously without spinning up a
    // Tokio runtime or writing tracing noise to stderr.
    if let Command::Statusline(args) = command {
        let code = quota::statusline::run(&args);
        if code != 0 {
            std::process::exit(code);
        }
        return Ok(());
    }
    // Nor does `koine wait`: it sleeps in the background, maybe for days.
    if let Command::Wait(args) = &command {
        std::process::exit(wait::run(args)?);
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async_main(command))
}

/// Target of the line that records how a bridge or launcher ended: the
/// file gets it, stderr already shows the error once.
const EXIT_TARGET: &str = "koine::exit";

fn log_filter() -> EnvFilter {
    EnvFilter::try_from_env("KOINE_LOG").unwrap_or_else(|_| "info".into())
}

/// Logs go to stderr (stdout carries the MCP protocol) and, once the agent
/// is known, to its file. The file never gets the transport libraries'
/// debug output, which can show request headers and login packets.
fn init_tracing(journal: &Journal) {
    let quiet = |filter: EnvFilter, directives: &[&str]| {
        directives.iter().fold(filter, |f, d| {
            f.add_directive(d.parse().expect("static log directive"))
        })
    };
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_ansi(false)
                .with_filter(quiet(log_filter(), &["koine::exit=off"])),
        )
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(journal.sink())
                .with_ansi(false)
                .with_filter(quiet(
                    log_filter(),
                    &[
                        "h2=info",
                        "hyper=info",
                        "hyper_util=info",
                        "reqwest=info",
                        "rustls=info",
                        "rumqttc=info",
                        "tungstenite=info",
                        "tokio_tungstenite=info",
                    ],
                )),
        )
        .init();
    // A panic reaches the file too, not only stderr.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!(target: EXIT_TARGET, "panic: {info}");
        default_hook(info);
    }));
}

/// Records how a bridge or launcher run ended, in its log and failure file.
fn finish(journal: &Journal, result: anyhow::Result<()>) -> anyhow::Result<()> {
    match &result {
        Ok(()) => tracing::info!(target: EXIT_TARGET, "stopped"),
        Err(e) => tracing::error!(target: EXIT_TARGET, "stopped with an error: {e:#}"),
    }
    journal.finish(&result, chrono::Utc::now());
    result
}

async fn async_main(command: Command) -> anyhow::Result<()> {
    let journal = Journal::default();
    init_tracing(&journal);
    tls::install_crypto_provider();
    match command {
        Command::Statusline(_) | Command::Wait(_) => {
            unreachable!("handled before starting Tokio")
        }
        Command::Bridge(args) => {
            args.validate()?;
            let telemetry = TelemetrySlot::default();
            let result = bridge(&args, &journal, &telemetry).await;
            let sender = telemetry.lock().expect("telemetry slot").take();
            if let Some((events, sender)) = sender {
                events.record(TelemetryEvent::Stop {
                    at: chrono::Utc::now(),
                    clean: result.is_ok(),
                });
                sender.finish(TELEMETRY_FINISH).await;
            }
            finish(&journal, result)
        }
        Command::Hook {
            client:
                HookClient::Antigravity {
                    state_dir,
                    timeout,
                    tools,
                    exclude,
                },
        } => {
            #[cfg(unix)]
            koine::adapters::approvals::hook(state_dir.as_deref(), &tools, &exclude, timeout).await;
            #[cfg(not(unix))]
            let _ = (state_dir, timeout, tools, exclude);
            Ok(())
        }
        Command::Hook {
            client: HookClient::Codex { timeout },
        } => {
            #[cfg(unix)]
            koine::adapters::approvals::codex_hook(timeout).await;
            #[cfg(not(unix))]
            let _ = timeout;
            Ok(())
        }
        Command::Hook {
            client: HookClient::Claude,
        } => {
            #[cfg(unix)]
            koine::adapters::approvals::claude_hook().await;
            Ok(())
        }
        Command::CodexBind { thread } => {
            let home = codex::codex_home().context("cannot locate CODEX_HOME")?;
            codex::bind_thread(&home, clients::SERVER, &thread).await
        }
        Command::Init(args) => init(&args).await,
        Command::Configure(args) => init::configure(
            &args,
            &ProfileDir::from_env()?,
            &std::env::var_os("HOME")
                .map(std::path::PathBuf::from)
                .context("HOME is not set")?,
            &mut std::io::stdout(),
        ),
        Command::Launcher(args) => {
            let result = launcher::run(&args, &journal).await;
            finish(&journal, result)
        }
        Command::Update(args) => koine::cli::update::run(&args, &mut std::io::stdout()).await,
        Command::Downgrade(args) => {
            koine::cli::update::downgrade(&args, &mut std::io::stdout()).await
        }
        Command::Rollback => koine::cli::update::rollback(&mut std::io::stdout()),
        Command::Status(args) => {
            let dirs = ProfileDir::from_env()?;
            let only = args.profile.as_deref().map(str::parse).transpose()?;
            let ok = status::run(&dirs, only.as_ref(), &mut std::io::stdout()).await?;
            if !ok {
                std::process::exit(1);
            }
            Ok(())
        }
    }
}

async fn init(args: &InitArgs) -> anyhow::Result<()> {
    use std::io::IsTerminal;
    let stdin = std::io::stdin();
    let stdin_is_tty = stdin.is_terminal();
    let mut stdin = stdin.lock();
    let mut prompt = || rpassword::prompt_password("Invitation token (input hidden): ");
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .context("HOME is not set")?;
    let host = init::Host {
        dirs: ProfileDir::from_env()?,
        opencode_dir: clients::opencode::config_dir(&home, |name| std::env::var_os(name)),
        home,
        host: hostname(),
        env_token: std::env::var("KOINE_INVITE_TOKEN")
            .ok()
            .filter(|t| !t.is_empty()),
        stdin: &mut stdin,
        stdin_is_tty,
        prompt: &mut prompt,
        out: &mut std::io::stdout(),
    };
    init::run(args, host).await.map(|_| ())
}

/// Connection settings: from an enrolled profile or from the flags.
struct Settings {
    namespace: Namespace,
    agent_id: Option<String>,
    broker: String,
    token: Option<Secret>,
    api_url: Option<String>,
    signer: Option<SigningKey>,
    ca_cert: Option<std::path::PathBuf>,
}

async fn settings(args: &BridgeArgs, cwd: &Path) -> anyhow::Result<Settings> {
    let profile = if let Some(name) = &args.profile {
        Some(ProfileDir::from_env()?.load(&name.parse()?)?)
    } else if args.project {
        let dirs = ProfileDir::from_env()?;
        let root = project_root(cwd)?;
        Some(machine::project_profile(&dirs, args.target, &root, args.machine.as_deref()).await?)
    } else {
        None
    };
    if let Some(profile) = profile {
        return Ok(Settings {
            namespace: profile.namespace.clone(),
            agent_id: Some(profile.agent_id.to_string()),
            broker: profile.broker_url.clone(),
            token: Some(profile.token()),
            api_url: Some(profile.api_url.clone()),
            signer: Some(profile.signing_key()?),
            ca_cert: args.ca_cert.clone().or(profile.ca_cert),
        });
    }
    Ok(Settings {
        namespace: Namespace::parse(args.namespace.as_str())?,
        agent_id: args.id.clone(),
        broker: args.broker.clone(),
        token: args
            .token_file
            .as_deref()
            .map(read_secret_file)
            .transpose()?,
        api_url: args.api_url.clone(),
        signer: args
            .signing_key_file
            .as_deref()
            .map(read_signing_key)
            .transpose()?,
        ca_cert: args.ca_cert.clone(),
    })
}

/// The bridge's telemetry, kept where `async_main` can report the stop and
/// send the last events however the bridge ends.
type TelemetrySlot = std::sync::Mutex<Option<(Telemetry, TelemetryTask)>>;

/// Longest wait for the last telemetry events when the bridge stops.
const TELEMETRY_FINISH: Duration = Duration::from_secs(3);

async fn bridge(
    args: &BridgeArgs,
    journal: &Journal,
    telemetry_slot: &TelemetrySlot,
) -> anyhow::Result<()> {
    let cwd = std::env::current_dir().context("cannot read the working directory")?;
    let host = hostname();
    let Settings {
        namespace,
        agent_id,
        broker,
        token,
        api_url,
        signer,
        ca_cert,
    } = settings(args, &cwd).await?;
    let cwd = cwd.display().to_string();
    let agent_id = match agent_id {
        Some(id) => AgentId::parse(id)?,
        None => default_id(&host, args.target, &cwd),
    };
    let identity = AgentIdentity::new(namespace.clone(), agent_id.clone());
    let last_failure = quota::default_state_dir().and_then(|dir| journal.attach(&dir, &identity));
    tracing::info!(%identity, version = VERSION, "bridge starting");
    if let Some(failure) = &last_failure {
        tracing::warn!(at = %failure.at, "the previous run failed: {}", failure.error);
    }

    let tls_config = tls::client_config(ca_cert.as_deref())?;
    let conn = Connection {
        url: BrokerUrl::parse(&broker, args.allow_insecure)?,
        credentials: token.clone().map(|t| (identity.to_string(), t)),
        tls: tls_config.clone(),
    };
    let topics = Topics::new(namespace.clone());

    // One short connection gives the cards (for the alias) and the duplicate
    // id check: two bridges with the same id evict each other in a loop.
    let known = match mqtt::read_cards(&conn, &topics, &identity).await {
        Ok(cards) => cards,
        Err(e) => {
            tracing::warn!(
                "could not read the agents on the broker ({e:#}); skipping the id check"
            );
            Vec::new()
        }
    };
    if let Some(other) = known.iter().find(|c| c.id == agent_id && c.online) {
        if mqtt::is_alive(&conn, &topics, &identity)
            .await
            .unwrap_or(false)
        {
            bail!(
                "agent id `{agent_id}` is already in use by another bridge on {} ({}). Two bridges \
                 with the same id fight for the connection; set --id / KOINE_ID to a unique value.",
                other.host,
                other.cwd
            );
        }
        tracing::warn!(%agent_id, "online card present but nobody answered the liveness probe; starting");
    }
    let configured_alias = args
        .alias
        .as_deref()
        .map(Alias::normalize)
        .transpose()?
        .flatten();
    let alias_file = quota::default_state_dir()
        .map(|dir| AliasFile::new(&dir, &identity, configured_alias.clone()));
    let alias = starting_alias(
        &identity,
        configured_alias.as_ref(),
        alias_file.as_ref(),
        &known,
    );

    let built = targets::build(args, &identity.to_string(), &cwd)?;
    let telemetry = match (&api_url, &token) {
        (Some(api), Some(token)) if !args.no_telemetry => {
            let sink = HttpTelemetry::new(
                tls::http_client(&tls_config, telemetry::SEND_TIMEOUT)?,
                api,
                token.clone(),
            )?;
            let (events, sender) = Telemetry::spawn(Arc::new(sink));
            *telemetry_slot.lock().expect("telemetry slot") = Some((events.clone(), sender));
            events
        }
        _ => Telemetry::disabled(),
    };
    {
        let (os, arch) = koine_protocol::card::local_platform();
        telemetry.record(TelemetryEvent::Start {
            at: chrono::Utc::now(),
            version: field(VERSION),
            target: field(built.target.kind().as_str()),
            os: os.as_deref().map(field),
            arch: arch.as_deref().map(field),
        });
    }
    let wake = if let Some(command) = &args.on_wake {
        if built.target.supports_direct_push() {
            bail!("--on-wake requires a target without direct push");
        }
        let dir = args
            .wake_state_dir
            .as_deref()
            .context("--on-wake requires --wake-state-dir")?;
        let allowed = args
            .wake_from
            .iter()
            .map(AgentId::parse)
            .collect::<Result<_, _>>()?;
        let trigger = Arc::new(CommandTrigger::parse(command)?);
        let wake = Wake::open(dir, identity.clone(), allowed, trigger)?;
        wake.set_turn_limit(args.max_turns_per_hour);
        Some(wake)
    } else {
        None
    };
    #[cfg(unix)]
    let approval_socket = if !args.no_approvals
        && (args.approval_state_dir.is_some()
            || (api_url.is_some() && token.is_some() && signer.is_some()))
    {
        match koine::adapters::approvals::ApprovalSocket::prepare(
            args.target,
            args.approval_state_dir.as_deref(),
            Path::new(&cwd),
        ) {
            Ok(socket) => socket,
            Err(error) if args.approval_state_dir.is_none() => {
                tracing::warn!("tool approvals unavailable: {error:#}");
                None
            }
            Err(error) => return Err(error),
        }
    } else {
        None
    };
    // OpenCode v2 asks through its service: no hook or socket to set up.
    let opencode_approvals = match (args.target, &args.opencode_url, &api_url, &token, &signer) {
        (koine::config::Target::Opencode, None, Some(_), Some(_), Some(_))
            if !args.no_approvals =>
        {
            args.opencode_service_file.clone().or_else(|| {
                koine::adapters::targets::opencode::service_path(
                    std::env::var_os("XDG_STATE_HOME")
                        .as_deref()
                        .map(std::path::Path::new),
                    std::env::var_os("HOME")
                        .as_deref()
                        .map(std::path::Path::new),
                )
            })
        }
        _ => None,
    };
    let mut approvals = Vec::new();
    #[cfg(unix)]
    // The socket is there for a hook added later; the switch in the panel only
    // where turning it on does something.
    let asks = args.target != koine::config::Target::Claude
        || std::env::var_os("HOME")
            .is_some_and(|home| clients::claude_asks(&clients::claude_config(Path::new(&home))));
    #[cfg(unix)]
    if approval_socket.is_some() && asks {
        approvals.push(args.target.as_str().to_owned());
    }
    if opencode_approvals.is_some() {
        approvals.push("opencode".to_owned());
    }
    let (os, arch) = koine_protocol::card::local_platform();
    let mut watches = match (&api_url, &token) {
        (Some(_), Some(_)) if built.target.supports_direct_push() => {
            vec![koine_protocol::waiting::WATCH_UNDELIVERED.to_owned()]
        }
        (Some(_), Some(_)) => vec![koine_protocol::waiting::WATCH_UNREAD.to_owned()],
        _ => Vec::new(),
    };
    // Only with a way to hear of the client's calls.
    let hears_calls = opencode_approvals.is_some()
        || (approvals.iter().any(|a| a == "antigravity")
            && std::env::var_os("HOME").is_some_and(|home| {
                koine::cli::clients::antigravity_tells_calls(Path::new(&home))
            }))
        || (approvals.iter().any(|a| a == "codex")
            && koine::adapters::targets::codex::codex_home()
                .is_some_and(|home| koine::cli::clients::codex_tells_calls(&home)));
    if !watches.is_empty() && hears_calls {
        watches.push(koine_protocol::waiting::WATCH_TERMINAL.to_owned());
    }
    let card = AgentCard {
        id: agent_id.clone(),
        alias: Some(alias),
        namespace,
        kind: built.target.kind(),
        host,
        cwd: cwd.clone(),
        description: args.description.clone(),
        online: true,
        since: chrono::Utc::now(),
        version: VERSION.to_owned(),
        public_key: signer.as_ref().map(SigningKey::public_key),
        wake: wake.is_some(),
        group_modes: true,
        norms: api_url.is_some() && token.is_some(),
        for_user: false,
        prompts: false,
        approvals,
        launcher: None,
        quota: None,
        os,
        arch,
        last_failure: last_failure.clone(),
        quota_pause: None,
        watches,
    };
    let waits = koine::app::waiting::Waits::default();
    let calls = koine::app::calls::Calls::new(waits.clone());
    let (bus, bus_rx) = MqttBus::connect_with_cards(&conn, card, BusOptions::default(), known)?;
    let mqtt_bus = bus.clone();
    let bus: Arc<dyn BusPort> = bus;

    #[cfg(unix)]
    let _approval_server = if let Some(socket) = approval_socket {
        let client = koine::adapters::approval_client::ApprovalClient::new(
            tls::http_client(&tls_config, Duration::from_secs(3))?,
            api_url
                .as_deref()
                .context("approvals require an enrolled agent API URL")?,
            token
                .clone()
                .context("approvals require an enrolled agent token")?,
            signer
                .clone()
                .context("approvals require an enrolled signing key")?,
            bus.clone(),
        )?
        .with_telemetry(telemetry.clone(), args.target.as_str());
        Some(koine::adapters::approvals::ApprovalBridge::serve_with(
            client,
            socket,
            Some(calls.clone()),
            (args.target == koine::config::Target::Antigravity).then(|| {
                koine::adapters::approvals::Prompts {
                    panes: Arc::new(koine::adapters::own_pane::OwnPane::default()),
                    wait: Duration::from_secs(args.prompt_timeout),
                }
            }),
        )?)
    } else {
        None
    };

    let state_dir = quota::default_state_dir();
    let provider = if args.no_quota {
        None
    } else {
        quota::build_provider(args.target, state_dir.as_deref(), &cwd)
    };
    let gate = (provider.is_some() && !args.no_quota_reserve).then(|| {
        let client = args.target.as_str();
        let cache = state_dir.as_deref().map(quota_reserve::cache_file);
        let reserve = cache
            .as_deref()
            .and_then(quota_reserve::cached)
            .map(|r| r.get(client))
            .unwrap_or_default();
        let max_age = args.quota_max_age.map_or(
            match args.target {
                koine::config::Target::Codex => reserve_app::CODEX_MAX_AGE,
                _ => reserve_app::ANTIGRAVITY_MAX_AGE,
            },
            |secs| chrono::Duration::seconds(secs as i64),
        );
        let gate = QuotaGate::new(
            reserve,
            GateSettings {
                margin: args.quota_margin / 100.0,
                max_age,
            },
        )
        .with_telemetry(telemetry.clone());
        if let (Some(api), Some(token)) = (&api_url, &token) {
            match tls::http_client(&tls_config, Duration::from_secs(10))
                .and_then(|http| HttpReserves::new(http, api, token.clone(), cache))
            {
                Ok(source) => {
                    tokio::spawn(reserve_app::follow_reserves(
                        gate.clone(),
                        Arc::new(source),
                        client.to_owned(),
                        reserve_app::RESERVE_REFRESH,
                        reserve_app::RESERVE_REFRESH_WATCHING,
                    ));
                }
                Err(e) => tracing::warn!("quota reserves from koined unavailable: {e:#}"),
            }
        }
        gate
    });
    let pause_marker: Option<Arc<PauseFile>> = match &gate {
        Some(_) => match approvals::client_dir(
            args.target,
            args.approval_state_dir.as_deref(),
            Path::new(&cwd),
        ) {
            Ok(dir) => dir.map(|dir| Arc::new(PauseFile::new(&dir))),
            Err(e) => {
                tracing::warn!("the tool hooks will not see quota pauses: {e:#}");
                None
            }
        },
        None => None,
    };
    let tasks: Option<Arc<dyn koine::ports::TaskApi>> = match (&api_url, &token) {
        (Some(api), Some(token)) => tls::http_client(&tls_config, Duration::from_secs(15))
            .and_then(|http| koine::adapters::tasks_http::HttpTasks::new(http, api, token.clone()))
            .map(|t| Arc::new(t) as Arc<dyn koine::ports::TaskApi>)
            .inspect_err(|e| tracing::warn!("group tasks unavailable: {e:#}"))
            .ok(),
        _ => None,
    };
    if let Some(gate) = &gate {
        tokio::spawn(reserve_app::publish_pauses(
            gate.clone(),
            bus.clone(),
            pause_marker
                .clone()
                .map(|m| m as Arc<dyn koine::ports::PauseMarker>),
            quota_reserve::PAUSE_REFRESH,
            tasks.clone(),
        ));
        if let Some(wake) = &wake {
            wake.set_quota_gate(gate.clone());
        }
    }
    let quota_task = provider.map(|provider| {
        tokio::spawn(quota_app::run(
            provider,
            bus.clone(),
            telemetry.clone(),
            gate.clone(),
        ))
    });

    let mut inbox = Inbox::new(built.target.clone(), wake.clone(), args.session.clone())
        .with_turn_limit(args.max_turns_per_hour)
        .with_telemetry(telemetry.clone());
    if let Some(gate) = &gate {
        inbox = inbox.with_quota_gate(gate.clone());
    }
    // Before the bridge shows: a wait makes itself known when it sees it.
    let wait_watch = state_dir
        .as_deref()
        .map(|dir| Arc::new(WaitPresenceWatch::open(dir, &identity)) as Arc<_>);
    let unread = state_dir.as_deref().and_then(|dir| {
        UnreadFile::open(dir, &identity)
            .inspect_err(|e| tracing::warn!("`koine wait` will not work: {e:#}"))
            .ok()
    });
    let announces = unread.is_some();
    if let Some(unread) = unread {
        inbox = inbox.with_unread_signal(unread);
    }
    let (inbox_tx, inbox_rx) = tokio::sync::mpsc::channel(mqtt::INBOUND_CAPACITY);
    let intake = Intake::new(agent_id, args.allow_from.clone(), args.verify_mode());
    tokio::spawn(intake.run(bus.clone(), bus_rx, inbox_tx));
    tokio::spawn(inbox.clone().run(inbox_rx));

    if let (Some(api), Some(token)) = (&api_url, &token) {
        let api = tls::http_client(&tls_config, Duration::from_secs(10)).and_then(|http| {
            koine::adapters::waiting_http::HttpWaiting::new(http, api, token.clone())
        });
        match api {
            Ok(api) => {
                tokio::spawn(koine::app::waiting::watch_unread(
                    inbox.clone(),
                    waits.clone(),
                    calls.clone(),
                    koine::app::waiting::UNREAD_AFTER,
                ));
                #[cfg(unix)]
                tokio::spawn(koine::app::calls::watch_calls(
                    calls.clone(),
                    Arc::new(koine::adapters::processes::ClientProcesses),
                ));
                tokio::spawn(koine::app::waiting::tell(waits, Arc::new(api)));
            }
            Err(e) => tracing::warn!("koined will not know when the agent is stuck: {e:#}"),
        }
    }

    let _opencode_approvals = match opencode_approvals {
        Some(service_file) => {
            use koine::adapters::opencode_approvals as oc;
            let client = koine::adapters::approval_client::ApprovalClient::new(
                tls::http_client(&tls_config, Duration::from_secs(3))?,
                api_url
                    .as_deref()
                    .context("approvals require an enrolled agent API URL")?,
                token
                    .clone()
                    .context("approvals require an enrolled agent token")?,
                signer
                    .clone()
                    .context("approvals require an enrolled signing key")?,
                bus.clone(),
            )?
            .with_telemetry(telemetry.clone(), "opencode");
            let api = oc::ServiceApi::new(
                tls::http_client(&tls_config, Duration::from_secs(10))?,
                tls::stream_client(&tls_config)?,
                service_file,
                cwd.clone(),
            );
            Some(
                oc::OpencodeApprovals::new(
                    Arc::new(api),
                    Arc::new(client),
                    Arc::new(inbox.clone()),
                    oc::Settings::new(cwd.clone()),
                )
                .with_calls(calls.clone())
                .spawn(),
            )
        }
        None => None,
    };

    let cache = || default_cache_dir().context("no cache directory: set XDG_CACHE_HOME or HOME");
    let blobs: Option<Arc<dyn BlobStore>> = match (&api_url, &token, args.s3()) {
        (_, _, Some(endpoint)) => {
            let key = |f: &Option<std::path::PathBuf>, flag: &str| {
                f.as_deref()
                    .with_context(|| format!("--s3-endpoint needs {flag}"))
                    .and_then(read_secret_file)
            };
            let http = tls::http_client(&tls_config, Duration::from_secs(600))?;
            Some(Arc::new(S3BlobStore::new(
                http,
                &S3Location {
                    endpoint: endpoint.to_owned(),
                    bucket: args.s3_bucket.clone(),
                    region: args.s3_region.clone(),
                },
                &key(&args.s3_access_key_file, "--s3-access-key-file")?,
                &key(&args.s3_secret_key_file, "--s3-secret-key-file")?,
                identity.clone(),
                cache()?,
            )?))
        }
        (Some(api), Some(token), None) => {
            let http = tls::http_client(&tls_config, Duration::from_secs(600))?;
            Some(Arc::new(HttpBlobStore::new(
                http,
                api,
                token.clone(),
                cache()?,
            )?))
        }
        (Some(_), None, None) => {
            tracing::warn!("--api-url needs --token-file; attachments disabled");
            None
        }
        _ => None,
    };
    let task_work = match &tasks {
        Some(tasks) => {
            let repo = koine::adapters::git::Git::open(Path::new(&cwd))
                .await
                .map(|g| Arc::new(g) as Arc<dyn koine::ports::Repo>)
                .map_err(|e| format!("{e:#}"));
            // The operator approves each integration push, whatever the
            // agent's approval management says.
            let approval = match (&api_url, &token, &signer) {
                (Some(api), Some(token), Some(signer)) => {
                    koine::adapters::approval_client::ApprovalClient::new(
                        tls::http_client(&tls_config, Duration::from_secs(10))?,
                        api,
                        token.clone(),
                        signer.clone(),
                        bus.clone(),
                    )
                    .map(|c| Arc::new(c) as Arc<dyn koine::ports::OperatorApproval>)
                    .ok()
                }
                _ => None,
            };
            Some(Arc::new(koine::app::task_work::TaskWork::new(
                tasks.clone(),
                blobs.clone(),
                repo,
                approval,
                identity.clone(),
                cache()?.join("tasks"),
            )))
        }
        None => None,
    };
    let service = BridgeService::new(
        bus.clone(),
        inbox.clone(),
        built.target.clone(),
        blobs,
        wake.clone(),
        signer,
    )
    .with_alias(
        configured_alias,
        alias_file.map(|f| Arc::new(f) as Arc<dyn koine::ports::AliasStore>),
    )
    .with_role_store(quota::default_state_dir().map(|dir| {
        Arc::new(koine::adapters::role_file::RoleFile::new(&dir, &identity))
            as Arc<dyn koine::ports::RoleStore>
    }))
    .with_send_limit(args.max_sends_per_min)
    .with_wait_command(announces)
    .with_wait_watch(wait_watch)
    .with_quota_gate(gate.clone())
    .with_tasks(tasks)
    .with_task_work(task_work);
    // The instructions name the agent's groups and role: wait briefly.
    tokio::join!(
        service.load_my_groups(GROUPS_WAIT),
        service.load_my_role(GROUPS_WAIT),
        service.load_my_norms(GROUPS_WAIT),
    );
    let server = McpServer::new(service);
    match args.http_listen {
        Some(listen) => serve_http(server, listen, wake.as_ref()).await?,
        None => {
            let mut initialized = server.initialized();
            let running = server
                .serve(stdio())
                .await
                .context("MCP handshake failed")?;
            // The handshake ends when the server answers; a client may
            // drop notifications sent before it says it is initialized, so
            // the waiting messages go only then.
            if tokio::time::timeout(INITIALIZED_WAIT, initialized.wait_for(|done| *done))
                .await
                .is_err()
            {
                tracing::warn!(
                    "the client did not confirm its initialization within {}s; delivering anyway",
                    INITIALIZED_WAIT.as_secs()
                );
            }
            if let Some(peer) = &built.claude_peer {
                let _ = peer.set(running.peer().clone());
            }
            // Messages that arrived before the client was ready.
            inbox.flush().await;
            let worker = wake.as_ref().map(Wake::start);
            let result = running.waiting().await;
            if let Some(worker) = worker {
                worker.abort();
            }
            result?;
        }
    }
    if let Some(task) = quota_task {
        task.abort();
    }
    // The hooks must not keep refusing tools once the bridge is gone.
    if let Some(marker) = &pause_marker {
        use koine::ports::PauseMarker as _;
        let _ = marker.mark(None, None);
    }
    // This session ended well: the last card stops showing the old failure.
    if last_failure.is_some()
        && let Err(e) = mqtt_bus.update_card(|card| card.last_failure = None).await
    {
        tracing::debug!("could not clear the last failure from the card: {e:#}");
    }
    bus.shutdown().await;
    Ok(())
}

/// How long the bridge waits for the working groups before the MCP
/// handshake (they never come without koined).
const GROUPS_WAIT: Duration = Duration::from_secs(2);
/// How long the bridge waits for the client's `notifications/initialized`
/// before delivering what arrived during the handshake.
const INITIALIZED_WAIT: Duration = Duration::from_secs(10);

/// One bus connection serves any number of MCP HTTP sessions.
async fn serve_http(
    server: McpServer,
    listen: std::net::SocketAddr,
    wake: Option<&Wake>,
) -> anyhow::Result<()> {
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .with_context(|| format!("failed to bind MCP HTTP endpoint at {listen}"))?;
    let service: StreamableHttpService<McpServer, LocalSessionManager> = StreamableHttpService::new(
        move || Ok(server.clone()),
        Arc::new(LocalSessionManager::default()),
        StreamableHttpServerConfig::default(),
    );
    tracing::info!(address = %listen, "MCP HTTP endpoint listening");
    let worker = wake.map(Wake::start);
    loop {
        let (stream, _) = match listener.accept().await {
            Ok(connection) => connection,
            Err(e) => {
                if let Some(worker) = worker {
                    worker.abort();
                }
                return Err(e.into());
            }
        };
        let service = service.clone();
        tokio::spawn(async move {
            let handler = service_fn(move |request| {
                let mut service = service.clone();
                async move { service.call(request).await }
            });
            if let Err(e) = http1::Builder::new()
                .serve_connection(TokioIo::new(stream), handler)
                .await
            {
                tracing::debug!("MCP HTTP connection closed: {e}");
            }
        });
    }
}
