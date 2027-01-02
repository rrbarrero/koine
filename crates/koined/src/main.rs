//! Composition root of `koined`.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use clap::Parser;
use koine_protocol::Namespace;
use koined::adapters::inbound::card_watch::CardWatch;
use koined::adapters::inbound::operator_link::OperatorLink;
use koined::adapters::inbound::rate_limit::{Cidr, HttpLimits};
use koined::adapters::inbound::{PublicState, mqtt_hook, public_router};
use koined::adapters::outbound::fcm::Fcm;
use koined::adapters::outbound::mqtt::{MqttBrokerControl, MqttCards};
use koined::adapters::outbound::rustfs::RustFs;
use koined::adapters::outbound::sqlite::SqliteStore;
use koined::adapters::outbound::{OsRandom, SystemClock, install_crypto_provider};
use koined::app::admin::{Admin, DEFAULT_LOGIN_FAILURES, reset_totp};
use koined::app::attachments::Attachments;
use koined::app::confirmations::Confirmations;
use koined::app::enroll::Enrollment;
use koined::app::favorites::Favorites;
use koined::app::groups::WorkingGroups;
use koined::app::host_labels::HostLabels;
use koined::app::janitor::Janitor;
use koined::app::live::LiveCards;
use koined::app::mqtt_access::{AccessControl, InternalAccount};
use koined::app::norms::Norms;
use koined::app::operator::Operator;
use koined::app::passwords::{PasswordPool, PoolConfig};
use koined::app::proposals::Proposals;
use koined::app::push::{PushFeed, deliver};
use koined::app::reserves::{Reserves, wake_at_resets};
use koined::app::roster::{CardReads, Rosters};
use koined::app::starred::Starred;
use koined::app::tasks::{Tasks, keep_reconciled, notify};
use koined::app::telemetry::{BROKER_QUEUE, BrokerEvents, Retention, Telemetry, run_retention};
use koined::app::waiting::Waiting;
use koined::config::{Config, read_secret_file};
use koined::domain::flood::FloodPolicy;
use koined::domain::rate::Rate;
use koined::domain::task::TaskLimits;
use koined::domain::totp::TotpSecret;
use koined::ports::{Clock, PushSender, Random, Store};
use tracing_subscriber::EnvFilter;

/// How often expired probe sessions are swept.
const SWEEP_EVERY: Duration = Duration::from_secs(30);
/// How often the open prompts are checked for a bridge that still waits.
const FOLLOW_EVERY: Duration = Duration::from_secs(5);
/// How often old operational events are removed.
const TELEMETRY_RETENTION_EVERY: Duration = Duration::from_secs(3600);

/// How often koined looks for paused agents whose quota reset.
const QUOTA_WAKE_EVERY: std::time::Duration = std::time::Duration::from_secs(30);
/// How often tasks are checked against their groups' members.
const TASKS_RECONCILE_EVERY: std::time::Duration = std::time::Duration::from_secs(30);

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    install_crypto_provider();
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_env("KOINED_LOG").unwrap_or_else(|_| "info".into()))
        .init();
    let cfg = Config::parse();

    let sqlite = Arc::new(
        SqliteStore::open(&cfg.db).with_context(|| format!("opening {}", cfg.db.display()))?,
    );
    let store: Arc<dyn Store> = sqlite.clone();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let started = std::time::Instant::now();
    match sqlite.clean_old_approvals(clock.now()) {
        Ok(true) => tracing::info!(
            ms = started.elapsed().as_millis(),
            "rebuilt the database to remove old tool approvals"
        ),
        Ok(false) => {}
        Err(e) => tracing::warn!(
            "could not remove old tool approvals from the database, next start tries again: {e}"
        ),
    }
    if let Some(username) = &cfg.reset_totp {
        if reset_totp(&*store, &*clock, username)? {
            println!("removed the second factor of {username}; the next sign-in sets up a new one");
        } else {
            println!("{username} has no second factor");
        }
        return Ok(());
    }
    let random: Arc<dyn Random> = Arc::new(OsRandom);
    let telemetry = Arc::new(
        Telemetry::new(
            sqlite.clone(),
            clock.clone(),
            cfg.telemetry,
            Retention {
                max_age: chrono::Duration::days(cfg.telemetry_retention_days),
                max_rows: cfg.telemetry_max_events,
            },
        )
        .with_account_key(telemetry_account_key(&*store, &*random)?),
    );
    tokio::spawn(run_retention(telemetry.clone(), TELEMETRY_RETENTION_EVERY));
    let internal_password = read_secret_file(&cfg.internal_password_file)?;
    let broker = Arc::new(MqttBrokerControl::new(
        cfg.broker_host.clone(),
        cfg.broker_port,
        cfg.internal_user.clone(),
        internal_password.clone(),
    ));
    let access = Arc::new(
        AccessControl::new(
            store.clone(),
            clock.clone(),
            broker,
            InternalAccount::new(&cfg.internal_user, &internal_password),
            Rate {
                per_minute: cfg.rate_mqtt_failures_per_min,
                burst: cfg.rate_mqtt_failures_burst,
            },
            FloodPolicy {
                sender: Rate {
                    per_minute: cfg.flood_sender_per_min,
                    burst: cfg.flood_sender_burst,
                },
                pair_max: cfg.flood_pair_max,
                pair_window: chrono::Duration::seconds(cfg.flood_pair_window_secs.into()),
                pair_cooldown: chrono::Duration::seconds(cfg.flood_pair_cooldown_secs.into()),
            },
        )
        .context("restoring main MQTT sessions")?
        .with_events(if cfg.telemetry {
            BrokerEvents::spawn(sqlite.clone(), BROKER_QUEUE)
        } else {
            BrokerEvents::disabled()
        }),
    );

    let cards = Arc::new(MqttCards::new(
        cfg.broker_host.clone(),
        cfg.broker_port,
        cfg.internal_user.clone(),
        internal_password.clone(),
    ));

    let mut pool_config = PoolConfig::default();
    pool_config.max_inflight = cfg.argon2_max_concurrency.unwrap_or_else(|| {
        let cpus = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
        PoolConfig::max_inflight_for(cpus, cfg.argon2_mem_budget_mib, pool_config.m_cost_kib)
    });
    pool_config.queue_cap = cfg.argon2_queue_cap;
    pool_config.queue_timeout = Duration::from_millis(cfg.argon2_queue_timeout_ms);
    let pool = Arc::new(PasswordPool::new(pool_config));
    let admin = Arc::new(Admin::new(
        store.clone(),
        sqlite.clone(),
        clock.clone(),
        random.clone(),
        access.clone(),
        cards.clone(),
        pool,
        chrono::Duration::seconds(cfg.admin_session_ttl_secs),
        DEFAULT_LOGIN_FAILURES,
    ));
    let admin_password = cfg
        .admin_password_file
        .as_deref()
        .map(read_secret_file)
        .transpose()?;
    if let Some(generated) = admin.bootstrap(&cfg.admin_user, admin_password.as_deref())? {
        let path = cfg.db.with_file_name("initial-admin-password");
        write_private(&path, &generated)?;
        tracing::warn!(
            user = %cfg.admin_user,
            "created the first administrator with a generated password; read it from {} and delete the file",
            path.display()
        );
    }
    if let Some(path) = &cfg.admin_totp_secret_file {
        let secret = TotpSecret::parse_base32(&read_secret_file(path)?)
            .context("KOINED_ADMIN_TOTP_SECRET_FILE must hold a 20-byte base32 secret")?;
        if admin.bootstrap_totp(&cfg.admin_user, &secret)? {
            tracing::info!(user = %cfg.admin_user, "second factor set from KOINED_ADMIN_TOTP_SECRET_FILE");
        }
    }
    let default_ns = Namespace::default();
    if !store.namespace_exists(&default_ns)? {
        store.create_namespace(&default_ns, "default namespace", clock.now())?;
    }

    let trusted = cfg
        .trusted_proxies
        .iter()
        .filter(|s| !s.trim().is_empty())
        .map(|s| Cidr::parse(s))
        .collect::<anyhow::Result<Vec<_>>>()
        .context("KOINED_TRUSTED_PROXIES")?;
    let live = Arc::new(LiveCards::default());
    let rosters = Arc::new(Rosters::new(store.clone(), cards.clone()));
    let card_reads = Arc::new(CardReads::default());
    let roster_of = rosters.clone();
    tokio::spawn(
        CardWatch {
            host: cfg.broker_host.clone(),
            port: cfg.broker_port,
            username: cfg.internal_user.clone(),
            password: internal_password.clone(),
        }
        .run(
            live.clone(),
            Box::new(move || roster_of.expected()),
            card_reads.clone(),
        ),
    );
    let attachments = attachments(&cfg, &store, &clock)?.map(Arc::new);
    let operator = Arc::new(Operator::new(
        store.clone(),
        clock.clone(),
        &*random,
        cards.clone(),
        live.clone(),
        attachments.clone(),
        env!("CARGO_PKG_VERSION").to_owned(),
    )?);
    tokio::spawn(operator.clone().deliver_first_messages());
    tokio::spawn(operator.clone().tell_opens());
    let proposals = Arc::new(Proposals::new(
        store.clone(),
        sqlite.clone(),
        clock.clone(),
        live.clone(),
        operator.clone(),
    ));
    let confirmations = Arc::new(
        Confirmations::new(
            sqlite.clone(),
            clock.clone(),
            live.clone(),
            cfg.confirmations,
            cfg.confirmations_days,
        )
        .with_audit(store.clone()),
    );
    let waiting = Arc::new(Waiting::new(live.clone(), clock.clone()).with_store(sqlite.clone()));
    let push = push_sender(&cfg)?;
    if let Some(sender) = &push {
        // Following starts here, before anything can arrive.
        let (feed, notices) = PushFeed::new(operator.clone(), clock.clone())?;
        tokio::spawn(
            feed.with_proposals(proposals.clone())
                .with_unanswered(confirmations.clone())
                .with_waiting(waiting.clone())
                .run(),
        );
        tokio::spawn(deliver(
            notices,
            sqlite.clone(),
            sender.clone(),
            clock.clone(),
        ));
    }
    tokio::spawn(
        OperatorLink {
            host: cfg.broker_host.clone(),
            port: cfg.broker_port,
            username: cfg.internal_user.clone(),
            password: internal_password.clone(),
        }
        .run(operator.clone()),
    );
    let groups = Arc::new(WorkingGroups::new(
        store.clone(),
        clock.clone(),
        cards.clone(),
    ));
    let limits = TaskLimits {
        subtasks_per_task: cfg.task_max_subtasks.max(1),
        reassignments_per_hour: cfg.task_reassignments_per_hour,
        coordinator_wakes_per_hour: cfg.task_coordinator_wakes_per_hour.max(1),
    };
    let (notices, notices_rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(notify::deliver(
        notices_rx,
        operator.clone(),
        limits.coordinator_wakes_per_hour,
    ));
    let tasks = Arc::new(
        Tasks::new(
            store.clone(),
            sqlite.clone(),
            clock.clone(),
            live.clone(),
            limits,
            notices,
        )
        .with_accounts(telemetry.clone()),
    );
    tokio::spawn(keep_reconciled(tasks.clone(), TASKS_RECONCILE_EVERY));
    tokio::spawn(koined::app::tasks::quota::follow_quota(
        tasks.clone(),
        live.clone(),
    ));
    let public = Arc::new(PublicState {
        enrollment: Enrollment::new(
            access.clone(),
            clock.clone(),
            random.clone(),
            cfg.public_broker_url.clone(),
            cfg.public_api_url.clone(),
        ),
        admin,
        limits: HttpLimits::new(
            Rate {
                per_minute: cfg.rate_http_per_min,
                burst: cfg.rate_http_burst,
            },
            trusted,
            clock.clone(),
        ),
        invite_ttl: chrono::Duration::seconds(cfg.invite_default_ttl_secs),
        access: access.clone(),
        attachments,
        live: live.clone(),
        operator: operator.clone(),
        groups: groups.clone(),
        rosters: rosters.clone(),
        favorites: Arc::new(Favorites::new(store.clone(), clock.clone())),
        starred: Arc::new(Starred::new(store.clone(), clock.clone())),
        host_labels: Arc::new(HostLabels::new(store.clone(), clock.clone(), live.clone())),
        push: push.is_some(),
        public_host: public_host(&cfg.public_api_url),
        telemetry,
        reserves: Arc::new(Reserves::new(sqlite.clone(), store.clone(), clock.clone())),
        tasks: tasks.clone(),
        proposals: proposals.clone(),
        norms: Arc::new(Norms::new(store.clone(), sqlite.clone(), clock.clone())),
        confirmations: confirmations.clone(),
        waiting: waiting.clone(),
    });
    let (prompts, record) = (operator.clone(), confirmations.clone());
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(FOLLOW_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            match prompts.drop_unfollowed() {
                Ok(lost) => lost.iter().for_each(|id| record.withdrawn(id)),
                Err(e) => tracing::warn!("could not check the open prompts: {e}"),
            }
        }
    });
    tokio::spawn(wake_at_resets(
        live.clone(),
        operator.clone(),
        clock.clone(),
        QUOTA_WAKE_EVERY,
        Some(tasks.clone() as Arc<dyn koined::app::tasks::quota::PausedWork>),
    ));

    let sweeper = access.clone();
    let expirer = public.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(SWEEP_EVERY);
        loop {
            tick.tick().await;
            sweeper.sweep_probes().await;
            if let Err(e) = operator.settle_approvals() {
                tracing::warn!("could not clear old tool approvals: {e}");
            }
            if let Err(e) = confirmations.sweep_unanswered() {
                tracing::warn!("could not read what nobody answered: {e}");
            }
            waiting.sweep();
            if let Err(e) = confirmations.prune() {
                tracing::warn!("could not drop old confirmations: {e}");
            }
            if let Err(e) = proposals.sweep() {
                tracing::warn!("could not close old proposals: {e}");
            }
            // New namespaces get the operator's card; deleted ones lose it.
            if let Err(e) = operator.ensure_cards().await {
                tracing::warn!("could not publish the operator's cards: {e:#}");
            }
            // Groups changed elsewhere (a deleted agent) or a failed publish.
            if let Err(e) = groups.sync().await {
                tracing::warn!("could not publish the working groups: {e:#}");
            }
            if let Err(e) = rosters.sync().await {
                tracing::warn!("could not publish the rosters: {e:#}");
            }
            if let Some(att) = &expirer.attachments {
                match att.sweep_expired().await {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(removed = n, "expired attachments removed"),
                    Err(e) => tracing::warn!("attachment sweep failed: {e}"),
                }
            }
        }
    });

    let janitor = Janitor::new(
        store.clone(),
        cards,
        clock.clone(),
        chrono::Duration::seconds(cfg.janitor_ttl_secs),
    )
    .reporting_to(card_reads.clone());
    let janitor_every = Duration::from_secs(cfg.janitor_interval_secs.max(1));
    tokio::spawn(async move {
        // First pass after one interval: the broker may still be starting.
        let mut tick =
            tokio::time::interval_at(tokio::time::Instant::now() + janitor_every, janitor_every);
        loop {
            tick.tick().await;
            match janitor.pass().await {
                Ok(forgotten) if !forgotten.is_empty() => {
                    tracing::info!(count = forgotten.len(), "janitor pass forgot cards");
                }
                Ok(_) => {}
                // Never count an unreachable broker against the agents.
                Err(e) => tracing::warn!("janitor pass skipped: {e:#}"),
            }
        }
    });

    let public_listener = tokio::net::TcpListener::bind(cfg.public_listen).await?;
    let internal_listener = tokio::net::TcpListener::bind(cfg.internal_listen).await?;
    tracing::info!(public = %cfg.public_listen, internal = %cfg.internal_listen, "koined listening");
    let public_app = public_router(public).into_make_service_with_connect_info::<SocketAddr>();
    let internal_app = mqtt_hook::router(access, card_reads);
    tokio::try_join!(
        async { axum::serve(public_listener, public_app).await },
        async { axum::serve(internal_listener, internal_app).await },
    )?;
    Ok(())
}

/// Host (and port) of the public API URL.
fn public_host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split('/').next().unwrap_or(rest).to_owned()
}

/// Writes `secret` to a new file only its owner can read.
fn write_private(path: &std::path::Path, secret: &str) -> anyhow::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .with_context(|| format!("creating {}", path.display()))?;
    file.write_all(secret.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

/// The attachment proxy, if an object store is configured.
fn attachments(
    cfg: &Config,
    store: &Arc<dyn Store>,
    clock: &Arc<dyn Clock>,
) -> anyhow::Result<Option<Attachments>> {
    let Some(endpoint) = &cfg.s3_endpoint else {
        tracing::warn!("KOINED_S3_ENDPOINT not set: attachments disabled");
        return Ok(None);
    };
    let key = |f: &Option<std::path::PathBuf>, name: &str| {
        f.as_deref()
            .with_context(|| format!("{name} is required with KOINED_S3_ENDPOINT"))
            .and_then(read_secret_file)
    };
    let objects = RustFs::new(
        endpoint,
        &cfg.s3_bucket,
        key(&cfg.s3_access_key_file, "KOINED_S3_ACCESS_KEY_FILE")?,
        key(&cfg.s3_secret_key_file, "KOINED_S3_SECRET_KEY_FILE")?,
    )?;
    Ok(Some(Attachments::new(
        store.clone(),
        Arc::new(objects),
        clock.clone(),
        cfg.max_attachment_bytes,
        chrono::Duration::days(cfg.attachment_ttl_days),
    )))
}

/// Who sends notifications to devices, if there is a key for it.
fn push_sender(cfg: &Config) -> anyhow::Result<Option<Arc<dyn PushSender>>> {
    let Some(path) = &cfg.fcm_key_file else {
        tracing::info!("KOINED_FCM_KEY_FILE not set: no notifications to devices");
        return Ok(None);
    };
    let sender = Fcm::new(&read_secret_file(path)?).context("KOINED_FCM_KEY_FILE")?;
    Ok(Some(Arc::new(sender)))
}

/// The key of client accounts in events: derived from the operator's
/// signing key, so it is secret and the same after a restart.
fn telemetry_account_key(store: &dyn Store, random: &dyn Random) -> anyhow::Result<[u8; 32]> {
    use hmac::{KeyInit, Mac};
    let mut fresh = [0u8; 32];
    random.fill(&mut fresh);
    let operator = store.operator_key(&fresh)?;
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(&operator).expect("any key length");
    mac.update(b"koine telemetry account key");
    Ok(mac.finalize().into_bytes().into())
}
