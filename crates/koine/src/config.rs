//! Command line and `KOINE_*` environment configuration.

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::bail;
use clap::{Args, Parser, Subcommand, ValueEnum};
use koine_protocol::AgentId;

use crate::app::intake::VerifyMode;

/// Package version plus the git commit it was built from (`-dirty` when
/// the build inputs had uncommitted changes, `unknown` outside git).
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), " (", env!("KOINE_COMMIT"), ")");

/// `koine` command line.
#[derive(Debug, Parser)]
#[command(version = VERSION, about = "MCP bridge between coding agents and the koine bus")]
pub struct Cli {
    /// What to run.
    #[command(subcommand)]
    pub command: Command,
}

/// Subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the MCP bridge for one agent session.
    Bridge(Box<BridgeArgs>),
    /// Run a client tool approval hook.
    Hook {
        /// The client invoking the hook.
        #[command(subcommand)]
        client: HookClient,
    },
    /// Bind Koine delivery to a loaded Codex thread without starting a turn.
    CodexBind {
        /// Exact thread ID returned by Codex when opening or resuming a thread.
        #[arg(long)]
        thread: String,
    },
    /// Connect this machine to the bus with an invitation and print the
    /// client setup.
    Init(InitArgs),
    /// Write a client's local Koine configuration on a machine that is
    /// already connected (no invitation needed).
    Configure(ConfigureArgs),
    /// Check enrolled profiles: API, broker, card and running bridge.
    Status(StatusArgs),
    /// Wait until the agent has unread messages, then say how many and from
    /// whom. For clients that do not show messages on their own and can run
    /// a command in the background. Exit codes: 0 unread messages, 3 no
    /// running bridge announces them, 4 timed out, 1 any other error.
    Wait(WaitArgs),
    /// Capture client quota from a statusLine JSON payload and optionally chain an existing command.
    Statusline(StatuslineArgs),
    /// Open and close client sessions (in tmux) that the operator asks for
    /// from the panel.
    Launcher(LauncherArgs),
    /// Replace this binary with a newer published release (by default the
    /// enrolled koined's version) from the project's GitHub releases, then
    /// refresh koine's own client hooks. Never goes back; restarts nothing.
    Update(UpdateArgs),
    /// Replace this binary with an older published release.
    Downgrade(DowngradeArgs),
    /// Put back the binary the last update, downgrade or rollback replaced.
    Rollback,
}

/// Options of `koine update`. None of them changes where it downloads
/// from, and none goes back to an older release.
#[derive(Debug, clap::Args)]
pub struct UpdateArgs {
    /// Release to install, `X.Y.Z`, not older than this one; by default the
    /// enrolled koined's.
    #[arg(long, value_name = "X.Y.Z")]
    pub version: Option<String>,
    /// Download and check the release, and say what would change, without
    /// changing anything.
    #[arg(long)]
    pub check: bool,
    /// Only refresh koine's own entries in the client hooks already
    /// configured here (koine runs this after a change).
    #[arg(long, conflicts_with_all = ["version", "check"])]
    pub hooks: bool,
    /// Make every other koine file the launcher's service, the clients'
    /// settings or a running process use a link to this one, the old file
    /// kept beside it as `<file>.<version>`.
    #[arg(long, conflicts_with_all = ["version", "check", "hooks"])]
    pub unify: bool,
}

/// Options of `koine downgrade`.
#[derive(Debug, clap::Args)]
pub struct DowngradeArgs {
    /// Older release to install, `X.Y.Z`.
    #[arg(value_name = "X.Y.Z")]
    pub version: String,
    /// Download and check it without changing anything.
    #[arg(long)]
    pub check: bool,
}

/// Options of `koine statusline`.
#[derive(Debug, Args)]
pub struct StatuslineArgs {
    /// Client producing the statusLine JSON on stdin.
    #[arg(long, value_enum)]
    pub client: StatuslineClient,

    /// Existing statusLine command to run with the exact same stdin.
    #[arg(long, conflicts_with = "chain_file")]
    pub chain: Option<String>,

    /// Private file (mode 0600) holding the existing statusLine command to chain.
    #[arg(long)]
    pub chain_file: Option<PathBuf>,

    /// Override the private state directory (default: $KOINE_STATE_DIR,
    /// $XDG_STATE_HOME/koine or ~/.local/state/koine).
    #[arg(long, env = "KOINE_STATE_DIR")]
    pub state_dir: Option<PathBuf>,

    /// Do not print a compact fallback status line when no command is chained.
    #[arg(long)]
    pub quiet: bool,
}

/// Clients supported by `koine statusline`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum StatuslineClient {
    /// Antigravity CLI (`agy`).
    #[value(alias = "agy")]
    Antigravity,
}

/// Options of `koine launcher`.
#[derive(Debug, clap::Args)]
pub struct LauncherArgs {
    /// Also offer the Git worktrees under this directory (repeatable). By
    /// default only projects where an agent already ran are offered.
    #[arg(long = "root", env = "KOINE_LAUNCHER_ROOTS", value_delimiter = ',')]
    pub roots: Vec<PathBuf>,
    /// Enrolled machine to use, when there are several.
    #[arg(long, env = "KOINE_MACHINE")]
    pub machine: Option<String>,
    /// tmux executable.
    #[arg(long, env = "KOINE_TMUX", default_value = "tmux")]
    pub tmux: PathBuf,
    /// Seconds between refreshes of the launcher's card.
    #[arg(long, default_value_t = 15, value_parser = clap::value_parser!(u64).range(5..=3600))]
    pub refresh_secs: u64,
    /// What the panel may do in the terminals of the sessions: `off`,
    /// `view` (see their screens) or `control` (also type into them, which
    /// lets whoever holds the panel run anything as this user).
    #[arg(long, env = "KOINE_LAUNCHER_TERMINAL", value_enum, default_value_t = TerminalArg::Off)]
    pub terminal: TerminalArg,
    /// Start Codex on the alternate screen, as it starts by default. Without
    /// this the launcher starts it with `--no-alt-screen` (when the
    /// installed Codex knows it), so its conversation stays in the session's
    /// history for the panel and for whoever attaches.
    #[arg(long, env = "KOINE_LAUNCHER_CODEX_ALT_SCREEN")]
    pub codex_alt_screen: bool,
}

/// `koine launcher --terminal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TerminalArg {
    /// The panel only opens and closes sessions.
    Off,
    /// The panel sees the sessions' screens.
    View,
    /// The panel sees and types into the sessions.
    Control,
}

impl From<TerminalArg> for koine_protocol::launch::TerminalAccess {
    fn from(arg: TerminalArg) -> Self {
        match arg {
            TerminalArg::Off => Self::Off,
            TerminalArg::View => Self::View,
            TerminalArg::Control => Self::Control,
        }
    }
}

/// Client-specific tool approval hooks.
#[derive(Debug, Subcommand)]
pub enum HookClient {
    /// Antigravity PreToolUse hook.
    Antigravity {
        /// Private directory shared with the project's bridge. By default,
        /// the one the bridge of the payload's project opens on its own.
        #[arg(long)]
        state_dir: Option<PathBuf>,
        /// Seconds to wait for the operator. Set the Antigravity hook timeout higher.
        #[arg(long, default_value_t = koine_protocol::approval::MAX_WAIT_SECONDS, value_parser = clap::value_parser!(u64).range(1..=koine_protocol::approval::MAX_WAIT_SECONDS))]
        timeout: u64,
        /// Tool names to review, replacing the default command and write
        /// tools; `*` reviews every tool except Koine's own.
        #[arg(long = "tool", value_delimiter = ',')]
        tools: Vec<String>,
        /// Tool names never to review.
        #[arg(long = "exclude-tool", value_delimiter = ',')]
        exclude: Vec<String>,
    },
    /// Claude Code PermissionRequest hook: its prompts and questions.
    Claude,
    /// Codex PermissionRequest hook for interactive Bash approvals.
    Codex {
        /// Seconds to wait for the operator. Set the Codex hook timeout higher.
        #[arg(long, default_value_t = koine_protocol::approval::MAX_WAIT_SECONDS, value_parser = clap::value_parser!(u64).range(1..=koine_protocol::approval::MAX_WAIT_SECONDS))]
        timeout: u64,
    },
}

/// Options of `koine configure`. Without any of `--mcp`, `--permissions`,
/// `--listen-hook`, `--approvals-hook` or `--statusline`, it sets up
/// everything the client needs. Running it again changes nothing.
#[derive(Debug, Args)]
pub struct ConfigureArgs {
    /// Client to configure (`koine configure codex`).
    #[arg(value_enum, required_unless_present = "target")]
    pub client: Option<Target>,
    /// Client to configure, as an option.
    #[arg(long, value_enum, conflicts_with = "client")]
    pub target: Option<Target>,
    /// Add the koine MCP server to the client's configuration.
    #[arg(long)]
    pub mcp: bool,
    /// Let the client run koine's tools without asking (Claude Code, Codex,
    /// Antigravity).
    #[arg(long)]
    pub permissions: bool,
    /// Antigravity: the SessionStart hook that starts listening.
    #[arg(long)]
    pub listen_hook: bool,
    /// Antigravity, Codex or Claude Code: the global tool approval hook. For
    /// Claude Code it is never part of the default: it says what it changes
    /// in the user settings, and asks first.
    #[arg(long)]
    pub approvals_hook: bool,
    /// Claude Code: write the hook without asking first.
    #[arg(long)]
    pub yes: bool,
    /// Antigravity: the quota statusLine.
    #[arg(long)]
    pub statusline: bool,
}

impl ConfigureArgs {
    /// The client, given either way.
    pub fn client(&self) -> Target {
        self.client.or(self.target).expect("clap requires one")
    }

    /// Whether nothing in particular was chosen: everything then.
    pub fn everything(&self) -> bool {
        !(self.mcp
            || self.permissions
            || self.listen_hook
            || self.approvals_hook
            || self.statusline)
    }
}

/// Options of `koine init`. The invitation token is never an argument:
/// it is read from a prompt without echo, `--invite-token-file`,
/// `--invite-token-stdin` or the `KOINE_INVITE_TOKEN` variable.
#[derive(Debug, Args)]
pub struct InitArgs {
    /// URL of the bus (koined API), e.g. https://bus.example.com.
    #[arg(long)]
    pub url: String,

    /// Client whose configuration to print (or write with --write-config).
    /// Default: print Claude Code's and Codex's.
    #[arg(long, value_enum)]
    pub target: Option<Target>,

    /// Machine name to request. Default: the one fixed by the invitation,
    /// else the short hostname. Its agents are `<name>-<client>-<directory>`.
    #[arg(long)]
    pub name: Option<String>,

    /// Read the invitation from this file (mode 0600).
    #[arg(long, conflicts_with = "invite_token_stdin")]
    pub invite_token_file: Option<PathBuf>,

    /// Read the invitation from the first line of stdin.
    #[arg(long)]
    pub invite_token_stdin: bool,

    /// PEM file with a private CA to trust (kept in the profile).
    #[arg(long)]
    pub ca_cert: Option<PathBuf>,

    /// Also add the configuration to the client's file (Codex, OpenCode,
    /// Antigravity).
    #[arg(long, requires = "target")]
    pub write_config: bool,

    /// Antigravity: add a SessionStart hook that starts listening on the
    /// first turn (`--write-config` adds it too).
    #[arg(long)]
    pub install_hook: bool,

    /// Antigravity: configure statusLine in ~/.gemini/antigravity-cli/settings.json
    /// to capture quota (chaining any existing statusLine command).
    #[arg(long)]
    pub install_statusline: bool,

    /// Antigravity: add one global PreToolUse hook (`koine hook antigravity`)
    /// so the panel can review tool calls in any project.
    #[arg(long)]
    pub install_approvals_hook: bool,
}

/// Options of `koine status`.
#[derive(Debug, Args)]
pub struct StatusArgs {
    /// Profile to check (<namespace>/<agent_id>). Default: every profile.
    #[arg(long)]
    pub profile: Option<String>,
}

/// Options of `koine wait`.
#[derive(Debug, Args)]
pub struct WaitArgs {
    /// Agent to wait for (<namespace>/<agent_id>). Default: the one of the
    /// project in the working directory.
    #[arg(long, env = "KOINE_PROFILE")]
    pub agent: Option<String>,
    /// The project's agent for this client, when it has several.
    #[arg(long, value_enum, conflicts_with = "agent")]
    pub target: Option<Target>,
    /// Give up after this many seconds: exit code 4, or 3 if no bridge of the
    /// agent is running by then. Default: never.
    #[arg(long, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(1..))]
    pub timeout: Option<u64>,
}

/// Client that launches the bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Target {
    /// Claude Code: push through the `claude/channel` MCP extension.
    Claude,
    /// Codex: push with `codex queue`.
    Codex,
    /// OpenCode: push through the v2 service or the v1 HTTP server.
    Opencode,
    /// Antigravity: reactive `wait_message`.
    #[value(alias = "agy")]
    Antigravity,
    /// ZeroClaw: scheduled turns for late replies.
    Zeroclaw,
    /// Any other MCP client: no push.
    Generic,
}

impl Target {
    /// Name used in the default agent id.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Opencode => "opencode",
            Self::Antigravity => "antigravity",
            Self::Zeroclaw => "zeroclaw",
            Self::Generic => "generic",
        }
    }
}

/// `--verify-signatures` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum VerifyArg {
    /// Drop messages without a valid signature.
    Strict,
    /// Deliver everything, marking unverified messages.
    Warn,
    /// Do not check signatures.
    Off,
}

impl From<VerifyArg> for VerifyMode {
    fn from(v: VerifyArg) -> Self {
        match v {
            VerifyArg::Strict => Self::Strict,
            VerifyArg::Warn => Self::Warn,
            VerifyArg::Off => Self::Off,
        }
    }
}

/// Options of `koine bridge`.
#[derive(Debug, Args)]
pub struct BridgeArgs {
    /// Client that launches this bridge.
    #[arg(long, env = "KOINE_TARGET", value_enum)]
    pub target: Target,

    /// Agent profile (<namespace>/<agent_id>, see `koine status`):
    /// gives the namespace, id, broker, token, API URL, signing key and CA.
    #[arg(
        long,
        env = "KOINE_PROFILE",
        conflicts_with_all = ["namespace", "id", "broker", "token_file", "api_url", "signing_key_file", "s3_endpoint"]
    )]
    pub profile: Option<String>,

    /// Use the agent of this project and client. The first time, the
    /// enrolled machine (`koine init`) creates it and binds it.
    #[arg(
        long,
        conflicts_with_all = ["profile", "namespace", "id", "broker", "token_file", "api_url", "signing_key_file", "s3_endpoint"]
    )]
    pub project: bool,

    /// Enrolled machine (<namespace>/<name>) that creates the project's
    /// agent with --project. Needed only when several are enrolled.
    #[arg(long, env = "KOINE_MACHINE")]
    pub machine: Option<String>,

    /// Namespace to join.
    #[arg(long, env = "KOINE_NAMESPACE", default_value = koine_protocol::ids::DEFAULT_NAMESPACE)]
    pub namespace: String,

    /// Agent id inside the namespace. Default: <hostname>-<target>-<cwd name>.
    #[arg(long, env = "KOINE_ID")]
    pub id: Option<String>,

    /// Short name other agents can use instead of the id. Default: a word
    /// derived from the id, kept across restarts. Letters (made lowercase),
    /// digits, `-` and `_`, 32 at most. For one agent only: in settings that
    /// several agents read, the first to start has it and the others another
    /// word. An alias set later with the `set_alias` tool wins until this
    /// value changes.
    #[arg(long, env = "KOINE_ALIAS")]
    pub alias: Option<String>,

    /// Free text shown to other agents in list_agents.
    #[arg(long, env = "KOINE_DESCRIPTION", default_value = "")]
    pub description: String,

    /// Session to deliver into (Codex thread id, OpenCode session id). Can
    /// also be set at runtime with bind_session.
    #[arg(long, env = "KOINE_SESSION")]
    pub session: Option<String>,

    /// Serve MCP over HTTP on this loopback address instead of stdio
    /// (generic and zeroclaw only).
    #[arg(long, env = "KOINE_HTTP_LISTEN")]
    pub http_listen: Option<SocketAddr>,

    /// Only accept messages from these agent ids or aliases (comma separated).
    #[arg(long, env = "KOINE_ALLOW_FROM", value_delimiter = ',')]
    pub allow_from: Vec<String>,

    /// How to check inbound signatures. Default: strict with an enrolled
    /// profile, warn otherwise.
    #[arg(long, env = "KOINE_VERIFY_SIGNATURES", value_enum)]
    pub verify_signatures: Option<VerifyArg>,

    /// Broker URL: mqtts://host[:8883], wss://host[:443][/mqtt], or
    /// mqtt:// / ws:// on loopback.
    #[arg(long, env = "KOINE_BROKER", default_value = "mqtt://127.0.0.1:1883")]
    pub broker: String,

    /// Allow mqtt:// and ws:// to hosts other than loopback (unencrypted).
    #[arg(long, env = "KOINE_ALLOW_INSECURE")]
    pub allow_insecure: bool,

    /// File (mode 0600) with the agent token, used as MQTT password and API
    /// bearer token. Without it the bridge connects anonymously.
    #[arg(long, env = "KOINE_TOKEN_FILE")]
    pub token_file: Option<PathBuf>,

    /// PEM file with a private CA to trust besides the public roots.
    #[arg(long, env = "KOINE_CA_CERT")]
    pub ca_cert: Option<PathBuf>,

    /// Base URL of the koined API for attachments (e.g. https://bus.example.com).
    /// Without it, attachments are disabled.
    #[arg(long, env = "KOINE_API_URL")]
    pub api_url: Option<String>,

    /// S3 endpoint for attachments without koined (standalone bus). Every
    /// agent holding the bucket keys can read every attachment.
    #[arg(long, env = "KOINE_S3_ENDPOINT", conflicts_with = "api_url")]
    pub s3_endpoint: Option<String>,

    /// S3 bucket for attachments.
    #[arg(long, env = "KOINE_S3_BUCKET", default_value = "koine")]
    pub s3_bucket: String,

    /// S3 region (RustFS and MinIO ignore it).
    #[arg(long, env = "KOINE_S3_REGION", default_value = "us-east-1")]
    pub s3_region: String,

    /// File (mode 0600) with the S3 access key.
    #[arg(long, env = "KOINE_S3_ACCESS_KEY_FILE", requires = "s3_endpoint")]
    pub s3_access_key_file: Option<PathBuf>,

    /// File (mode 0600) with the S3 secret key.
    #[arg(long, env = "KOINE_S3_SECRET_KEY_FILE", requires = "s3_endpoint")]
    pub s3_secret_key_file: Option<PathBuf>,

    /// File (mode 0600) with the agent's Ed25519 secret key (64 hex
    /// characters). Outgoing messages are signed with it and the public key
    /// is published in the agent card.
    #[arg(long, env = "KOINE_SIGNING_KEY_FILE")]
    pub signing_key_file: Option<PathBuf>,

    /// Codex executable used for delivery.
    #[arg(long, env = "KOINE_CODEX_BIN", default_value = "codex")]
    pub codex_bin: PathBuf,

    /// Force the OpenCode v1 HTTP server instead of detecting its service.
    #[arg(
        long,
        env = "KOINE_OPENCODE_URL",
        conflicts_with = "opencode_service_file"
    )]
    pub opencode_url: Option<String>,

    /// Force OpenCode v2 using this service state file (otherwise autodetected).
    #[arg(long, env = "KOINE_OPENCODE_SERVICE_FILE")]
    pub opencode_service_file: Option<PathBuf>,

    /// Outgoing messages this bridge may send per minute, counting each
    /// copy of a group or broadcast message (storm guard).
    #[arg(long, env = "KOINE_MAX_SENDS_PER_MIN", default_value_t = crate::app::guard::DEFAULT_SENDS_PER_MIN)]
    pub max_sends_per_min: u32,

    /// Model turns incoming messages may start per hour, through pushes or
    /// wakes (storm guard). The rest wait in the inbox; the operator's
    /// messages always go through.
    #[arg(long, env = "KOINE_MAX_TURNS_PER_HOUR", default_value_t = crate::app::guard::DEFAULT_TURNS_PER_HOUR)]
    pub max_turns_per_hour: u32,

    /// JSON argv for the wake command, with one standalone {message_id} argument.
    #[arg(long, env = "KOINE_ON_WAKE")]
    pub on_wake: Option<String>,

    /// Private directory for the durable wake state.
    #[arg(long, env = "KOINE_WAKE_STATE_DIR", requires = "on_wake")]
    pub wake_state_dir: Option<PathBuf>,

    /// Private (0700) state directory for the Antigravity approval socket.
    /// By default an Antigravity bridge opens one per project under the
    /// state directory, where `koine hook antigravity` finds it.
    #[arg(long, env = "KOINE_APPROVAL_STATE_DIR")]
    pub approval_state_dir: Option<PathBuf>,

    /// Do not relay tool approvals to the panel (the Antigravity and Codex
    /// approval sockets, OpenCode v2 permission requests).
    #[arg(
        long,
        env = "KOINE_NO_APPROVALS",
        conflicts_with = "approval_state_dir"
    )]
    pub no_approvals: bool,

    /// Antigravity: seconds the operator has to answer a prompt of the
    /// client's terminal; then the bridge answers No.
    #[arg(long, env = "KOINE_PROMPT_TIMEOUT", default_value_t = koine_protocol::approval::MAX_WAIT_SECONDS, value_parser = clap::value_parser!(u64).range(5..=koine_protocol::approval::MAX_WAIT_SECONDS))]
    pub prompt_timeout: u64,

    /// Disable publishing client quota on the agent card.
    #[arg(long, env = "KOINE_NO_QUOTA")]
    pub no_quota: bool,

    /// Start turns whatever the quota: no pause when a window falls below
    /// the reserve koined keeps for the client.
    #[arg(long, env = "KOINE_NO_QUOTA_RESERVE")]
    pub no_quota_reserve: bool,

    /// Points above the reserve where the bridge stops starting turns: what
    /// a turn already running may still spend.
    #[arg(long, env = "KOINE_QUOTA_MARGIN", default_value_t = 2.0, value_parser = margin)]
    pub quota_margin: f64,

    /// Seconds after which a quota reading is too old to end a pause
    /// (default: 300 for Codex, 600 for Antigravity).
    #[arg(long, env = "KOINE_QUOTA_MAX_AGE", value_parser = clap::value_parser!(u64).range(30..=86_400))]
    pub quota_max_age: Option<u64>,

    /// Do not send operational events (deliveries, turns, quota readings,
    /// approvals; never message content) to koined.
    #[arg(long, env = "KOINE_NO_TELEMETRY")]
    pub no_telemetry: bool,

    /// Exact peer IDs allowed to request a wake.
    #[arg(
        long,
        env = "KOINE_WAKE_FROM",
        value_delimiter = ',',
        requires = "on_wake"
    )]
    pub wake_from: Vec<String>,
}

impl BridgeArgs {
    /// Checks combinations clap cannot express.
    pub fn validate(&self) -> anyhow::Result<()> {
        if self.approval_state_dir.is_some() && (!cfg!(unix) || self.target != Target::Antigravity)
        {
            bail!("--approval-state-dir requires Antigravity on Unix");
        }
        if let Some(listen) = self.http_listen {
            if !listen.ip().is_loopback() {
                bail!("--http-listen must bind to a loopback address");
            }
            if !matches!(self.target, Target::Generic | Target::Zeroclaw) {
                bail!("--http-listen requires --target generic or zeroclaw");
            }
        } else if self.target == Target::Zeroclaw {
            bail!("--target zeroclaw requires --http-listen");
        }
        if self.target == Target::Zeroclaw && self.on_wake.is_none() {
            bail!("--target zeroclaw requires --on-wake");
        }
        if self.on_wake.is_some() {
            if self.wake_state_dir.is_none() {
                bail!("--on-wake requires --wake-state-dir");
            }
            if self.verify_mode() == VerifyMode::Off {
                bail!("--on-wake requires signature verification");
            }
        }
        Ok(())
    }

    /// Signature mode: the explicit flag, else `strict` with an enrolled
    /// profile (every agent has a key) and `warn` without.
    pub fn verify_mode(&self) -> VerifyMode {
        let default = if self.profile.is_some() || self.project {
            VerifyMode::Strict
        } else {
            VerifyMode::Warn
        };
        self.verify_signatures.map_or(default, Into::into)
    }

    /// Whether attachments go straight to an S3 bucket.
    pub fn s3(&self) -> Option<&str> {
        self.s3_endpoint.as_deref()
    }
}

/// `<host>-<target>-<cwd name>`, lowercased, with anything outside
/// `[a-z0-9_-]` replaced by `_`, cut to 64 characters.
pub fn default_id(host: &str, target: Target, cwd: &str) -> AgentId {
    let dir = std::path::Path::new(cwd)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let raw: String = format!("{host}-{}-{dir}", target.as_str())
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let trimmed: String = raw
        .trim_start_matches(['-', '_'])
        .chars()
        .take(64)
        .collect();
    AgentId::parse(trimmed).unwrap_or_else(|_| {
        AgentId::parse(format!("agent-{}", target.as_str())).expect("valid fallback id")
    })
}

/// A margin in percentage points, `0..=50`.
fn margin(s: &str) -> Result<f64, String> {
    let value: f64 = s.parse().map_err(|e| format!("{e}"))?;
    if (0.0..=50.0).contains(&value) {
        Ok(value)
    } else {
        Err("the margin is in points, from 0 to 50".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn bridge(args: &[&str]) -> anyhow::Result<BridgeArgs> {
        let mut argv = vec!["koine", "bridge"];
        argv.extend_from_slice(args);
        let Command::Bridge(b) = Cli::try_parse_from(argv)?.command else {
            unreachable!("bridge subcommand")
        };
        b.validate()?;
        Ok(*b)
    }

    fn opencode(args: &[&str]) -> anyhow::Result<BridgeArgs> {
        let mut all = vec!["--target", "opencode"];
        all.extend_from_slice(args);
        bridge(&all)
    }

    #[test]
    fn opencode_overrides_are_optional_and_mutually_exclusive() {
        let auto = opencode(&[]).unwrap();
        assert!(auto.opencode_url.is_none() && auto.opencode_service_file.is_none());
        let v1 = opencode(&["--opencode-url", "http://127.0.0.1:5000"]).unwrap();
        assert_eq!(v1.opencode_url.as_deref(), Some("http://127.0.0.1:5000"));
        let v2 = opencode(&["--opencode-service-file", "/state/service.json"]).unwrap();
        assert_eq!(
            v2.opencode_service_file.as_deref(),
            Some(Path::new("/state/service.json"))
        );
        assert!(
            opencode(&[
                "--opencode-url",
                "http://127.0.0.1:5000",
                "--opencode-service-file",
                "/state/service.json"
            ])
            .is_err()
        );
    }

    #[test]
    fn opencode_environment_overrides_conflict_without_mutating_the_test_process() {
        const CHILD: &str = "KOINE_TEST_OPENCODE_ENV";
        if let Ok(case) = std::env::var(CHILD) {
            match case.as_str() {
                "url" => assert!(opencode(&[]).unwrap().opencode_url.is_some()),
                "file" => assert!(opencode(&[]).unwrap().opencode_service_file.is_some()),
                "both" => assert!(opencode(&[]).is_err()),
                "mixed" => assert!(opencode(&["--opencode-url", "http://127.0.0.1:5000"]).is_err()),
                _ => panic!("unknown case"),
            }
            return;
        }
        for case in ["url", "file", "both", "mixed"] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact", "config::tests::opencode_environment_overrides_conflict_without_mutating_the_test_process"])
                .env(CHILD, case)
                .env_remove("KOINE_OPENCODE_URL")
                .env_remove("KOINE_OPENCODE_SERVICE_FILE");
            if matches!(case, "url" | "both") {
                child.env("KOINE_OPENCODE_URL", "http://127.0.0.1:5000");
            }
            if matches!(case, "file" | "both" | "mixed") {
                child.env("KOINE_OPENCODE_SERVICE_FILE", "/state/service.json");
            }
            let output = child.output().unwrap();
            assert!(
                output.status.success(),
                "{case}: {} {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    #[test]
    fn a_profile_replaces_the_connection_flags_and_turns_on_strict_signatures() {
        let b = bridge(&["--target", "codex", "--profile", "team/dev"]).unwrap();
        assert_eq!(b.profile.as_deref(), Some("team/dev"));
        assert_eq!(b.verify_mode(), VerifyMode::Strict);
        for clash in [
            ["--namespace", "x"],
            ["--id", "x"],
            ["--broker", "wss://x"],
            ["--token-file", "/x"],
            ["--api-url", "https://x"],
            ["--signing-key-file", "/x"],
            ["--s3-endpoint", "https://x"],
        ] {
            let mut args = vec!["--target", "codex", "--profile", "team/dev"];
            args.extend(clash);
            assert!(bridge(&args).is_err(), "{clash:?}");
        }
        let b = bridge(&[
            "--target",
            "codex",
            "--profile",
            "team/dev",
            "--verify-signatures",
            "warn",
        ]);
        assert_eq!(b.unwrap().verify_mode(), VerifyMode::Warn);
    }

    #[test]
    fn a_project_profile_is_strict_and_conflicts_with_a_fixed_profile_or_connection_flags() {
        let b = bridge(&["--target", "codex", "--project"]).unwrap();
        assert!(b.project && b.machine.is_none());
        let b = bridge(&["--target", "codex", "--project", "--machine", "team/ser5"]).unwrap();
        assert_eq!(b.machine.as_deref(), Some("team/ser5"));
        assert_eq!(b.verify_mode(), VerifyMode::Strict);
        for flags in [
            ["--profile", "team/dev"],
            ["--broker", "wss://x"],
            ["--id", "x"],
        ] {
            let mut args = vec!["--target", "codex", "--project"];
            args.extend(flags);
            assert!(bridge(&args).is_err(), "{flags:?}");
        }
    }

    #[test]
    fn s3_attachments_exclude_the_api() {
        let b = bridge(&[
            "--target",
            "generic",
            "--s3-endpoint",
            "https://s3.example.com",
        ])
        .unwrap();
        assert_eq!(
            (b.s3(), b.s3_bucket.as_str()),
            (Some("https://s3.example.com"), "koine")
        );
        assert!(
            bridge(&[
                "--target",
                "generic",
                "--s3-endpoint",
                "https://s",
                "--api-url",
                "https://a"
            ])
            .is_err()
        );
        assert!(bridge(&["--target", "generic", "--s3-access-key-file", "/k"]).is_err());
    }

    #[test]
    fn init_never_takes_the_invitation_as_an_argument() {
        let init = |extra: &[&str]| {
            let mut argv = vec!["koine", "init", "--url", "https://bus.example.com"];
            argv.extend_from_slice(extra);
            Cli::try_parse_from(argv)
        };
        assert!(init(&[]).is_ok(), "no client needed");
        for flag in ["--token", "--invite-token", "--invite"] {
            assert!(init(&[flag, "kinv_x"]).is_err(), "{flag} must not exist");
        }
        assert!(init(&["--invite-token-file", "/t", "--invite-token-stdin"]).is_err());
        assert!(
            init(&["--write-config"]).is_err(),
            "--write-config needs --target"
        );
        for gone in ["--project", "--agent-id", "--machine"] {
            assert!(init(&[gone]).is_err(), "{gone} no longer exists");
        }
        let Command::Init(a) = init(&[
            "--invite-token-stdin",
            "--name",
            "ser5",
            "--target",
            "codex",
        ])
        .unwrap()
        .command
        else {
            panic!("init")
        };
        assert!(a.invite_token_stdin && a.name.as_deref() == Some("ser5"));
        assert!(Cli::try_parse_from(["koine", "bind-project"]).is_err());
    }

    #[test]
    fn version_names_the_package_and_the_commit() {
        let commit = VERSION
            .strip_prefix(concat!(env!("CARGO_PKG_VERSION"), " ("))
            .and_then(|rest| rest.strip_suffix(')'))
            .expect("`<version> (<commit>)`");
        let sha = commit.strip_suffix("-dirty").unwrap_or(commit);
        assert!(
            sha == "unknown" || (sha.len() == 12 && sha.bytes().all(|b| b.is_ascii_hexdigit())),
            "{commit}"
        );
        let err = Cli::try_parse_from(["koine", "--version"]).unwrap_err();
        assert!(err.to_string().contains(VERSION), "{err}");
    }

    #[test]
    fn network_flags_default_to_a_local_broker() {
        let b = bridge(&["--target", "generic"]).unwrap();
        assert_eq!(b.broker, "mqtt://127.0.0.1:1883");
        assert!(!b.allow_insecure && b.token_file.is_none() && b.api_url.is_none());
    }

    #[test]
    fn default_id_is_a_valid_agent_id() {
        assert_eq!(
            default_id("Mac.lan", Target::Codex, "/srv/My API+x").as_str(),
            "mac_lan-codex-my_api_x"
        );
        assert_eq!(
            default_id("host", Target::Antigravity, "/work/app").as_str(),
            "host-antigravity-app"
        );
        assert_eq!(
            default_id("-x", Target::Generic, "/").as_str(),
            "x-generic-"
        );
        assert_eq!(
            default_id(&"h".repeat(100), Target::Claude, "/w")
                .as_str()
                .len(),
            64
        );
    }

    #[test]
    fn http_listen_rules() {
        assert!(bridge(&["--target", "generic", "--http-listen", "127.0.0.1:1"]).is_ok());
        assert!(
            bridge(&[
                "--target",
                "zeroclaw",
                "--http-listen",
                "127.0.0.1:1",
                "--on-wake",
                r#"["program","{message_id}"]"#,
                "--wake-state-dir",
                "/tmp/wake",
            ])
            .is_ok()
        );
        assert!(bridge(&["--target", "zeroclaw"]).is_err());
        assert!(bridge(&["--target", "generic", "--http-listen", "192.168.1.1:1"]).is_err());
        assert!(bridge(&["--target", "codex", "--http-listen", "127.0.0.1:1"]).is_err());
        assert!(bridge(&["--target", "codex"]).is_ok());
        assert!(bridge(&["--target", "agy"]).is_ok());
    }

    #[test]
    fn allow_from_and_verify_flags() {
        let b = bridge(&["--target", "generic", "--allow-from", "alice,faro"]).unwrap();
        assert_eq!(b.allow_from, ["alice", "faro"]);
        assert_eq!(b.verify_mode(), VerifyMode::Warn);
        let b = bridge(&["--target", "generic", "--verify-signatures", "strict"]).unwrap();
        assert_eq!(b.verify_mode(), VerifyMode::Strict);
    }

    #[test]
    fn configure_takes_the_client_as_an_argument_or_an_option() {
        let parse = |argv: &[&str]| match Cli::try_parse_from(argv).map(|c| c.command) {
            Ok(Command::Configure(a)) => Ok((a.client(), a.everything())),
            Ok(other) => panic!("{other:?}"),
            Err(e) => Err(e),
        };
        assert_eq!(
            parse(&["koine", "configure", "codex"]).unwrap(),
            (Target::Codex, true)
        );
        assert_eq!(
            parse(&["koine", "configure", "agy"]).unwrap(),
            (Target::Antigravity, true)
        );
        assert_eq!(
            parse(&[
                "koine",
                "configure",
                "--target",
                "codex",
                "--approvals-hook"
            ])
            .unwrap(),
            (Target::Codex, false)
        );
        assert!(parse(&["koine", "configure"]).is_err(), "which client?");
        assert!(parse(&["koine", "configure", "codex", "--target", "claude"]).is_err());
    }

    #[test]
    fn statusline_command_parses_client_and_chain_options() {
        let Command::Statusline(s) =
            Cli::try_parse_from(["koine", "statusline", "--client", "agy"])
                .unwrap()
                .command
        else {
            panic!("statusline");
        };
        assert_eq!(s.client, StatuslineClient::Antigravity);
        assert!(s.chain.is_none() && s.chain_file.is_none());

        assert!(
            Cli::try_parse_from([
                "koine",
                "statusline",
                "--client",
                "antigravity",
                "--chain",
                "echo ok",
                "--chain-file",
                "/tmp/cmd",
            ])
            .is_err()
        );
    }
}
