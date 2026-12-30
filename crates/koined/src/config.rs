//! `koined` configuration (`KOINED_*` environment variables or flags).

use std::net::SocketAddr;
use std::path::PathBuf;

use clap::Parser;

/// Control plane of the koine agent bus.
#[derive(Debug, Parser)]
#[command(version, about)]
pub struct Config {
    /// SQLite database file.
    #[arg(long, env = "KOINED_DB", default_value = "/data/koined.db")]
    pub db: PathBuf,

    /// Public listener (API and panel, behind the edge proxy).
    #[arg(long, env = "KOINED_PUBLIC_LISTEN", default_value = "0.0.0.0:8080")]
    pub public_listen: SocketAddr,

    /// Internal listener (broker auth hook and metrics). Never expose it.
    #[arg(long, env = "KOINED_INTERNAL_LISTEN", default_value = "0.0.0.0:8081")]
    pub internal_listen: SocketAddr,

    /// Broker URL handed to enrolled clients (e.g. mqtts://bus.example.com).
    #[arg(long, env = "KOINED_PUBLIC_BROKER_URL")]
    pub public_broker_url: String,

    /// API URL handed to enrolled clients (e.g. https://bus.example.com).
    #[arg(long, env = "KOINED_PUBLIC_API_URL")]
    pub public_api_url: String,

    /// Broker host on the internal network, for kicking sessions.
    #[arg(long, env = "KOINED_BROKER_HOST", default_value = "mosquitto")]
    pub broker_host: String,

    /// Broker plain MQTT port on the internal network.
    #[arg(long, env = "KOINED_BROKER_PORT", default_value_t = 1883)]
    pub broker_port: u16,

    /// Username of the internal broker account.
    #[arg(long, env = "KOINED_INTERNAL_USER", default_value = "koined")]
    pub internal_user: String,

    /// File (mode 0600) with the internal account password.
    #[arg(long, env = "KOINED_INTERNAL_PASSWORD_FILE")]
    pub internal_password_file: PathBuf,

    /// First administrator, created on an empty database.
    #[arg(long, env = "KOINED_ADMIN_USER", default_value = "admin")]
    pub admin_user: String,

    /// File (mode 0600) with the first administrator's password. Without it
    /// a random password is written to `initial-admin-password` (mode 0600)
    /// next to the database; it never goes to the logs.
    #[arg(long, env = "KOINED_ADMIN_PASSWORD_FILE")]
    pub admin_password_file: Option<PathBuf>,

    /// File (mode 0600) with a base32 second-factor secret for the first
    /// administrator, set if it has none yet. For automated set-ups (the
    /// development stack); otherwise the panel sets it up at first sign-in.
    #[arg(long, env = "KOINED_ADMIN_TOTP_SECRET_FILE")]
    pub admin_totp_secret_file: Option<PathBuf>,

    /// Remove this administrator's second factor and exit; the next sign-in
    /// sets up a new one. For a lost authenticator without recovery codes.
    #[arg(long, value_name = "USERNAME")]
    pub reset_totp: Option<String>,

    /// Proxies whose `X-Real-Ip` header is trusted (comma separated
    /// CIDRs). Default: the edge proxy's fixed address.
    #[arg(
        long,
        env = "KOINED_TRUSTED_PROXIES",
        value_delimiter = ',',
        default_value = "172.30.0.10/32"
    )]
    pub trusted_proxies: Vec<String>,

    /// Requests per minute per IP on login and enroll.
    #[arg(long, env = "KOINED_RATE_HTTP_PER_MIN", default_value_t = 10.0)]
    pub rate_http_per_min: f64,

    /// Burst per IP on login and enroll.
    #[arg(long, env = "KOINED_RATE_HTTP_BURST", default_value_t = 5.0)]
    pub rate_http_burst: f64,

    /// Failed MQTT authentications per minute per identity.
    #[arg(
        long,
        env = "KOINED_RATE_MQTT_FAILURES_PER_MIN",
        default_value_t = 20.0
    )]
    pub rate_mqtt_failures_per_min: f64,

    /// Burst of failed MQTT authentications per identity.
    #[arg(long, env = "KOINED_RATE_MQTT_FAILURES_BURST", default_value_t = 10.0)]
    pub rate_mqtt_failures_burst: f64,

    /// Messages one agent may send per minute (storm guard); a namespace
    /// broadcast costs one per live agent.
    #[arg(long, env = "KOINED_FLOOD_SENDER_PER_MIN", default_value_t = 30.0)]
    pub flood_sender_per_min: f64,

    /// Burst of messages one agent may send at once (storm guard).
    #[arg(long, env = "KOINED_FLOOD_SENDER_BURST", default_value_t = 30.0)]
    pub flood_sender_burst: f64,

    /// Messages two agents may exchange within the pair window before the
    /// pair is cut (storm guard).
    #[arg(long, env = "KOINED_FLOOD_PAIR_MAX", default_value_t = 20)]
    pub flood_pair_max: usize,

    /// Window of `--flood-pair-max`, in seconds.
    #[arg(long, env = "KOINED_FLOOD_PAIR_WINDOW_SECS", default_value_t = 600)]
    pub flood_pair_window_secs: u32,

    /// How long a cut pair stays cut, in seconds.
    #[arg(long, env = "KOINED_FLOOD_PAIR_COOLDOWN_SECS", default_value_t = 900)]
    pub flood_pair_cooldown_secs: u32,

    /// Memory budget for concurrent Argon2id hashes, in MiB.
    #[arg(long, env = "KOINED_ARGON2_MEM_BUDGET_MIB", default_value_t = 64)]
    pub argon2_mem_budget_mib: u32,

    /// Explicit Argon2id concurrency (overrides the memory/CPU rule).
    #[arg(long, env = "KOINED_ARGON2_MAX_CONCURRENCY")]
    pub argon2_max_concurrency: Option<usize>,

    /// Requests allowed to wait for an Argon2id slot.
    #[arg(long, env = "KOINED_ARGON2_QUEUE_CAP", default_value_t = 32)]
    pub argon2_queue_cap: usize,

    /// Longest wait for an Argon2id slot, in milliseconds.
    #[arg(long, env = "KOINED_ARGON2_QUEUE_TIMEOUT_MS", default_value_t = 2000)]
    pub argon2_queue_timeout_ms: u64,

    /// Admin session lifetime in seconds.
    #[arg(long, env = "KOINED_ADMIN_SESSION_TTL_SECS", default_value_t = 43_200)]
    pub admin_session_ttl_secs: i64,

    /// S3 endpoint of the object store on the internal network
    /// (e.g. http://rustfs:9000). Without it, attachments are disabled.
    #[arg(long, env = "KOINED_S3_ENDPOINT")]
    pub s3_endpoint: Option<String>,

    /// Bucket for attachments.
    #[arg(long, env = "KOINED_S3_BUCKET", default_value = "koine")]
    pub s3_bucket: String,

    /// File (mode 0600) with the S3 access key.
    #[arg(long, env = "KOINED_S3_ACCESS_KEY_FILE")]
    pub s3_access_key_file: Option<PathBuf>,

    /// File (mode 0600) with the S3 secret key.
    #[arg(long, env = "KOINED_S3_SECRET_KEY_FILE")]
    pub s3_secret_key_file: Option<PathBuf>,

    /// File (mode 0600) with the JSON key of a Google service account that
    /// may send Firebase Cloud Messaging notifications to the
    /// administrators' devices. Without it koined sends none.
    #[arg(long, env = "KOINED_FCM_KEY_FILE")]
    pub fcm_key_file: Option<PathBuf>,

    /// Largest attachment in bytes.
    #[arg(
        long,
        env = "KOINED_MAX_ATTACHMENT_BYTES",
        default_value_t = 26_214_400
    )]
    pub max_attachment_bytes: u64,

    /// Most subtasks a group task may have.
    #[arg(long, env = "KOINED_TASK_MAX_SUBTASKS", default_value_t = 12)]
    pub task_max_subtasks: usize,

    /// Most reassignments of a task's subtasks per hour.
    #[arg(long, env = "KOINED_TASK_REASSIGNMENTS_PER_HOUR", default_value_t = 10)]
    pub task_reassignments_per_hour: usize,

    /// Most messages that wake a group's coordinator per hour.
    #[arg(
        long,
        env = "KOINED_TASK_COORDINATOR_WAKES_PER_HOUR",
        default_value_t = 6
    )]
    pub task_coordinator_wakes_per_hour: usize,

    /// Days attachments are kept.
    #[arg(long, env = "KOINED_ATTACHMENT_TTL_DAYS", default_value_t = 7)]
    pub attachment_ttl_days: i64,

    /// Seconds an absent agent's card is kept before the janitor forgets it.
    #[arg(long, env = "KOINED_JANITOR_TTL_SECS", default_value_t = 604_800)]
    pub janitor_ttl_secs: i64,

    /// Seconds between janitor passes.
    #[arg(long, env = "KOINED_JANITOR_INTERVAL_SECS", default_value_t = 3600)]
    pub janitor_interval_secs: u64,

    /// Whether koined stores operational events: bridges' reports and the
    /// broker's publishes (never message content).
    #[arg(
        long,
        env = "KOINED_TELEMETRY",
        default_value_t = true,
        action = clap::ArgAction::Set
    )]
    pub telemetry: bool,

    /// Days operational events are kept.
    #[arg(long, env = "KOINED_TELEMETRY_RETENTION_DAYS", default_value_t = 30)]
    pub telemetry_retention_days: i64,

    /// Most operational events kept; older ones go first.
    #[arg(long, env = "KOINED_TELEMETRY_MAX_EVENTS", default_value_t = 200_000)]
    pub telemetry_max_events: u64,

    /// What is kept of each confirmation agents ask for: `full` (the
    /// command, with known shapes of secrets covered), `groups` (only what
    /// similar commands have in common) or `off`.
    #[arg(long, env = "KOINED_CONFIRMATIONS", default_value = "full")]
    pub confirmations: crate::domain::confirmation::Keep,

    /// Days confirmations are kept.
    #[arg(long, env = "KOINED_CONFIRMATIONS_DAYS", default_value_t = 30)]
    pub confirmations_days: i64,

    /// Default invitation lifetime in seconds (at most 86400).
    #[arg(long, env = "KOINED_INVITE_DEFAULT_TTL_SECS", default_value_t = 900)]
    pub invite_default_ttl_secs: i64,
}

/// Reads a one-line secret from a file other users cannot read.
pub fn read_secret_file(path: &std::path::Path) -> anyhow::Result<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)?.permissions().mode();
        anyhow::ensure!(
            mode & 0o077 == 0,
            "{} must not be accessible by group or others (chmod 600)",
            path.display()
        );
    }
    let value = std::fs::read_to_string(path)?.trim().to_owned();
    anyhow::ensure!(!value.is_empty(), "{} is empty", path.display());
    Ok(value)
}
