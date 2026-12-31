//! `koine init`: redeem a machine invitation, save the machine profile and
//! print (or write) the client configuration. No agent is created here:
//! each client's bridge creates its own, one per project, the first time it
//! starts there (`koine bridge --project`).

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, bail};
use koine_protocol::{AgentId, Namespace};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{claude_check, clients};
use crate::adapters::mqtt::is_loopback;
use crate::adapters::profiles::{MachineProfile, ProfileDir, ProfileRef};
use crate::adapters::secrets::{Secret, read_secret_file};
use crate::adapters::tls;
use crate::config::{InitArgs, Target};

/// Everything `init` takes from the computer it runs on, so tests can
/// provide it.
pub struct Host<'a> {
    /// Where the machine profile goes.
    pub dirs: ProfileDir,
    /// Home directory (client configuration files).
    pub home: PathBuf,
    /// OpenCode's configuration directory ([`clients::opencode::config_dir`]).
    pub opencode_dir: PathBuf,
    /// Short hostname (default machine name).
    pub host: String,
    /// `KOINE_INVITE_TOKEN`.
    pub env_token: Option<String>,
    /// Standard input.
    pub stdin: &'a mut dyn BufRead,
    /// Whether standard input is a terminal.
    pub stdin_is_tty: bool,
    /// Asks for the token without echo.
    pub prompt: &'a mut dyn FnMut() -> std::io::Result<String>,
    /// Where the report goes.
    pub out: &'a mut dyn Write,
}

/// Validates and normalizes the bus URL: `https`, or `http` on loopback.
pub fn api_base(url: &str) -> anyhow::Result<reqwest::Url> {
    let parsed = reqwest::Url::parse(url).with_context(|| format!("invalid --url {url}"))?;
    let loopback = parsed.host_str().is_some_and(is_loopback);
    match parsed.scheme() {
        "https" => {}
        "http" if loopback => {}
        _ => bail!("--url must use https (plain http only on loopback)"),
    }
    if parsed.cannot_be_a_base() || parsed.query().is_some() {
        bail!("invalid --url {url}");
    }
    let mut base = parsed;
    if !base.path().ends_with('/') {
        let path = format!("{}/", base.path());
        base.set_path(&path);
    }
    Ok(base)
}

/// Reads the invitation from the first available source: file, stdin,
/// environment, then a prompt without echo.
pub fn invite_token(args: &InitArgs, m: &mut Host<'_>) -> anyhow::Result<Secret> {
    let raw = if let Some(path) = &args.invite_token_file {
        read_secret_file(path)?.expose().to_owned()
    } else if args.invite_token_stdin {
        let mut line = String::new();
        m.stdin
            .read_line(&mut line)
            .context("reading the invitation from stdin")?;
        line
    } else if let Some(t) = m.env_token.take() {
        t
    } else if m.stdin_is_tty {
        (m.prompt)().context("reading the invitation")?
    } else {
        bail!(
            "no invitation: run in a terminal to be asked for it, or use --invite-token-file, \
             --invite-token-stdin or KOINE_INVITE_TOKEN"
        );
    };
    let token = raw.trim();
    if !token.starts_with("kinv_") || token.len() < 10 || token.contains(char::is_whitespace) {
        bail!("that is not an invitation token (they start with kinv_)");
    }
    Ok(Secret::new(token.to_owned()))
}

/// Longest machine name the bus accepts.
const MAX_MACHINE_NAME: usize = 32;

/// `--name` default: the short hostname as a valid machine name.
fn machine_name(host: &str) -> AgentId {
    let raw: String = host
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
        .take(MAX_MACHINE_NAME)
        .collect();
    AgentId::parse(trimmed).unwrap_or_else(|_| AgentId::parse("machine").expect("valid name"))
}

/// What `POST /api/v1/enroll` returns.
#[derive(Deserialize)]
struct EnrolledMachine {
    namespace: Namespace,
    machine: AgentId,
    token: String,
    broker_url: String,
    api_url: String,
}

/// One redemption attempt. `Ok(None)` when the invitation needs a name.
async fn redeem(
    http: &reqwest::Client,
    base: &reqwest::Url,
    token: &Secret,
    name: Option<&AgentId>,
) -> anyhow::Result<Option<EnrolledMachine>> {
    let url = base.join("api/v1/enroll").expect("valid path");
    let resp = http
        .post(url)
        .json(&json!({
            "invite_token": token.expose(),
            "name": name.map(AgentId::as_str),
            "machine": true,
        }))
        .send()
        .await
        .with_context(|| format!("cannot reach {base}"))?;
    let status = resp.status();
    if status == reqwest::StatusCode::CREATED {
        return Ok(Some(
            resp.json().await.context("invalid enrollment response")?,
        ));
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        let retry = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("a few")
            .to_owned();
        bail!("too many attempts; retry in {retry} seconds");
    }
    let body: Value = resp.json().await.unwrap_or_default();
    let code = body["code"].as_str().unwrap_or_default();
    let detail = body["error"].as_str().unwrap_or("unexpected response");
    match code {
        "name_required" => Ok(None),
        "already_used" => bail!("this invitation was already used; ask for a new one"),
        "expired" => bail!("this invitation expired; ask for a new one"),
        "unknown_invite" => bail!("unknown invitation: check you copied all of it"),
        "machine_exists" => bail!("{detail}: choose another name with --name"),
        "name_mismatch" => bail!("{detail}: drop --name or use that one"),
        _ => bail!("enrollment refused (HTTP {}): {detail}", status.as_u16()),
    }
}

/// Runs `koine init`. Returns the saved machine (`<namespace>/<name>`).
pub async fn run(args: &InitArgs, mut m: Host<'_>) -> anyhow::Result<ProfileRef> {
    let base = api_base(&args.url)?;
    if args.install_hook && args.target != Some(Target::Antigravity) {
        bail!("--install-hook only applies to --target antigravity");
    }
    if args.install_statusline && args.target != Some(Target::Antigravity) {
        bail!("--install-statusline only applies to --target antigravity");
    }
    if args.install_approvals_hook && args.target != Some(Target::Antigravity) {
        bail!("--install-approvals-hook only applies to --target antigravity");
    }
    let requested = args.name.as_deref().map(AgentId::parse).transpose()?;
    let ca_cert = args
        .ca_cert
        .as_deref()
        .map(|p| std::fs::canonicalize(p).with_context(|| format!("reading {}", p.display())))
        .transpose()?;
    let token = invite_token(args, &mut m)?;
    let tls_config = tls::client_config(ca_cert.as_deref())?;
    let http = tls::http_client(&tls_config, Duration::from_secs(30))?;
    let enrolled = match redeem(&http, &base, &token, requested.as_ref()).await? {
        Some(e) => e,
        None => redeem(&http, &base, &token, Some(&machine_name(&m.host)))
            .await?
            .context("the bus keeps asking for a machine name")?,
    };
    let machine = MachineProfile {
        namespace: enrolled.namespace,
        name: enrolled.machine,
        token: enrolled.token,
        broker_url: enrolled.broker_url,
        api_url: enrolled.api_url,
        ca_cert,
    };
    let r = machine.reference();
    let path = m.dirs.save_machine(&machine)?;

    let out = &mut m.out;
    writeln!(
        out,
        "Connected this machine as {} to {}",
        r.identity(),
        machine.broker_url
    )?;
    writeln!(out, "Machine:     {} (0600)", path.display())?;
    writeln!(
        out,
        "\nEach client now joins the bus from any project with an agent of its own\n\
         ({}-<client>-<directory>), created the first time it starts there.\n",
        machine.name
    )?;
    match args.target {
        Some(Target::Opencode) if args.write_config => opencode_setup(&m.opencode_dir, out)?,
        Some(target) if args.write_config => {
            let file = clients::write_config(target, &m.home)?;
            writeln!(out, "Added the koine MCP server to {}", file.display())?;
        }
        Some(target @ (Target::Zeroclaw | Target::Generic)) => {
            writeln!(out, "Configure {} once:\n", target.as_str())?;
            writeln!(out, "{}", clients::snippet(target).trim_end())?;
        }
        Some(target) => {
            writeln!(
                out,
                "Set up {0} once with `koine configure {0}`, or by hand:\n",
                target.as_str()
            )?;
            writeln!(out, "{}", clients::snippet(target).trim_end())?;
        }
        None => {
            writeln!(
                out,
                "Set up each client once with `koine configure <client>` (claude, codex, \
                 antigravity, opencode), or by hand, for example:\n"
            )?;
            for target in [Target::Claude, Target::Codex] {
                writeln!(out, "{}\n", clients::snippet(target).trim_end())?;
            }
            writeln!(
                out,
                "Other clients: `koine init --target <client>` prints theirs, or see examples/."
            )?;
        }
    }
    // Without the hook Antigravity never starts listening, so writing its
    // configuration adds the hook too.
    let antigravity = args.target == Some(Target::Antigravity);
    if args.install_hook || (antigravity && args.write_config) {
        match clients::install_antigravity_hook(&m.home)? {
            Some(file) => writeln!(out, "Added the SessionStart hook to {}", file.display())?,
            None => writeln!(out, "The SessionStart hook is already installed")?,
        }
    }
    if args.install_statusline {
        match clients::install_antigravity_statusline(&m.home, m.dirs.root())? {
            Some(file) => writeln!(out, "Configured quota statusLine in {}", file.display())?,
            None => writeln!(out, "The quota statusLine is already installed")?,
        }
    }
    if args.install_approvals_hook {
        match clients::install_antigravity_approvals_hook(&m.home)? {
            Some(file) => writeln!(out, "Wrote the tool approval hook to {}", file.display())?,
            None => writeln!(out, "The tool approval hook is already installed")?,
        }
    }
    Ok(r)
}

/// `koine configure`: writes the client's local configuration only.
pub fn configure(
    args: &crate::config::ConfigureArgs,
    dirs: &ProfileDir,
    home: &std::path::Path,
    out: &mut dyn Write,
) -> anyhow::Result<()> {
    let codex_home = std::env::var_os("CODEX_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    configure_with(
        args,
        dirs,
        home,
        &codex_home,
        &clients::opencode::config_dir(home, |name| std::env::var_os(name)),
        std::ffi::OsStr::new("claude"),
        out,
    )
}

/// [`configure`] with Codex's hooks in `codex_home`, OpenCode's
/// configuration in `opencode_dir`, running `claude` (Claude Code's CLI) to
/// add its MCP server.
pub fn configure_with(
    args: &crate::config::ConfigureArgs,
    dirs: &ProfileDir,
    home: &std::path::Path,
    codex_home: &std::path::Path,
    opencode_dir: &std::path::Path,
    claude: &std::ffi::OsStr,
    out: &mut dyn Write,
) -> anyhow::Result<()> {
    let target = args.client();
    let antigravity = target == Target::Antigravity;
    if !antigravity && (args.listen_hook || args.statusline) {
        bail!("--listen-hook and --statusline only apply to antigravity");
    }
    if args.approvals_hook
        && !matches!(target, Target::Antigravity | Target::Codex | Target::Claude)
    {
        bail!("--approvals-hook only applies to antigravity, codex or claude");
    }
    if args.yes && !(args.approvals_hook && target == Target::Claude) {
        bail!("--yes only applies to `koine configure claude --approvals-hook`");
    }
    if args.permissions && clients::permissions_file(target, home).is_none() {
        bail!("{} needs no permission for koine's tools", target.as_str());
    }
    let all = args.everything();
    if all && matches!(target, Target::Zeroclaw | Target::Generic) {
        bail!(
            "koine cannot configure {} on its own: `koine init --target {}` prints its setup",
            target.as_str(),
            target.as_str()
        );
    }
    let mcp = args.mcp || all;
    let permissions =
        args.permissions || (all && clients::permissions_file(target, home).is_some());
    let listen_hook = args.listen_hook || (all && antigravity);
    let approvals_hook =
        args.approvals_hook || (all && matches!(target, Target::Antigravity | Target::Codex));
    let statusline = args.statusline || (all && antigravity);

    if mcp {
        if target == Target::Claude {
            claude_mcp(claude, out)?;
        } else if target == Target::Opencode {
            opencode_setup(opencode_dir, out)?;
        } else {
            match clients::ensure_config(target, home)? {
                Some(file) => writeln!(out, "Added the koine MCP server to {}", file.display())?,
                None => writeln!(out, "The koine MCP server is already configured")?,
            }
        }
    }
    if permissions {
        match clients::allow_tools(target, home)? {
            Some(file) => writeln!(
                out,
                "Allowed koine's tools without asking in {}",
                file.display()
            )?,
            None => writeln!(out, "koine's tools already run without asking")?,
        }
    }
    if listen_hook {
        match clients::install_antigravity_hook(home)? {
            Some(file) => writeln!(out, "Added the SessionStart hook to {}", file.display())?,
            None => writeln!(out, "The SessionStart hook is already installed")?,
        }
    }
    if approvals_hook && target == Target::Claude {
        claude_hook(home, args.yes, out)?;
    } else if approvals_hook {
        let installed = if antigravity {
            clients::install_antigravity_approvals_hook(home)?
        } else {
            clients::install_codex_approvals_hook(codex_home)?
        };
        match installed {
            Some(file) => writeln!(out, "Wrote the tool approval hook to {}", file.display())?,
            None => writeln!(out, "The tool approval hook is already installed")?,
        }
        if !antigravity {
            writeln!(
                out,
                "Review and trust both koine hooks in Codex with /hooks: Bash approvals \
                 (PermissionRequest) and the quota pause (PreToolUse)."
            )?;
        }
    }
    if statusline {
        match clients::install_antigravity_statusline(home, dirs.root())? {
            Some(file) => writeln!(out, "Configured quota statusLine in {}", file.display())?,
            None => writeln!(out, "The quota statusLine is already installed")?,
        }
    }
    if target == Target::Claude && mcp {
        writeln!(
            out,
            "Start Claude Code with `claude --dangerously-load-development-channels server:{}` \
             so messages reach it on their own.",
            clients::SERVER
        )?;
    }
    Ok(())
}

/// Adds the hook for Claude Code's prompts to the user settings: shows the
/// change, and writes it only after a yes. Every open session reads them.
fn claude_hook(home: &std::path::Path, yes: bool, out: &mut dyn Write) -> anyhow::Result<()> {
    use std::io::IsTerminal;
    let config = clients::claude_config(home);
    let Some(hook) = clients::plan_claude_hook(&config)? else {
        writeln!(
            out,
            "The hook for Claude Code's prompts is already installed"
        )?;
        claude_check::tell_koine(out)?;
        claude_check::tell_sessions(&config, out)?;
        return Ok(());
    };
    writeln!(
        out,
        "This is added to `hooks.PermissionRequest` in {}, and nothing else changes:\n\n{}\n\n\
         Every Claude Code session of this user has it at once, also those already open. \
         It runs only when a prompt shows. It asks you elsewhere only for the agents where you \
         turn Tool approvals on in the panel; for the rest it does nothing.\n\n\
         Measured with Claude Code {}. If another version does something odd with its prompts, \
         look here first.",
        hook.file.display(),
        serde_json::to_string_pretty(&hook.entry)?,
        clients::CLAUDE_MEASURED
    )?;
    writeln!(out)?;
    claude_check::tell_koine(out)?;
    if !yes {
        if !std::io::stdin().is_terminal() {
            writeln!(
                out,
                "\nNothing was written. Run it again with --yes to write it."
            )?;
            return Ok(());
        }
        write!(out, "\nWrite it? [y/N] ")?;
        out.flush()?;
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        if !matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            writeln!(out, "Nothing was written.")?;
            return Ok(());
        }
    }
    let file = hook.file.clone();
    match clients::write_claude_hook(hook)? {
        Some(copy) => writeln!(
            out,
            "Wrote {}. The file as it was: {}",
            file.display(),
            copy.display()
        )?,
        None => writeln!(out, "Wrote {}", file.display())?,
    }
    writeln!(
        out,
        "Reconnect koine (`/mcp`) in the session you want to answer from the panel, or start it \
         again: then its Tool approvals can be turned on."
    )?;
    claude_check::tell_sessions(&config, out)?;
    Ok(())
}

/// Adds the koine MCP server to OpenCode and keeps OpenCode from closing
/// the bridge of an idle directory, and says what it did. A file with
/// comments is never rewritten: the output says what to add by hand.
fn opencode_setup(dir: &std::path::Path, out: &mut dyn Write) -> anyhow::Result<()> {
    use clients::opencode::{self, Edit};
    let by_hand = |out: &mut dyn Write, file: &std::path::Path, how: &str| {
        writeln!(
            out,
            "{} has comments or trailing commas, which koine does not rewrite. \
             Add this by hand {how}\n",
            file.display()
        )
    };
    match opencode::ensure_mcp(dir)? {
        Edit::Written(file) => writeln!(out, "Added the koine MCP server to {}", file.display())?,
        Edit::ByHand(file, how) => by_hand(out, &file, &how)?,
        Edit::Present | Edit::Kept(..) => {
            writeln!(out, "The koine MCP server is already configured")?;
        }
    }
    match opencode::keep_loaded(dir)? {
        Edit::Written(file) => writeln!(
            out,
            "Set experimental.location_idle_timeout to false in {}, so OpenCode keeps the \
             bridge running in idle directories",
            file.display()
        )?,
        Edit::ByHand(file, how) => {
            writeln!(
                out,
                "OpenCode closes the bridge after 60 minutes without session activity."
            )?;
            by_hand(out, &file, &how)?;
        }
        Edit::Present => {
            writeln!(
                out,
                "OpenCode already keeps the bridge running in idle directories"
            )?;
        }
        Edit::Kept(file, value) => writeln!(
            out,
            "Warning: {} sets experimental.location_idle_timeout to {value}; left as it is. \
             OpenCode closes the bridge after that long without session activity, and the \
             agent stays offline until the session is used again. Set it to false to keep it \
             online.",
            file.display()
        )?,
    }
    Ok(())
}

/// Adds the koine MCP server to Claude Code for every project, with its
/// own CLI, unless it has it already.
fn claude_mcp(claude: &std::ffi::OsStr, out: &mut dyn Write) -> anyhow::Result<()> {
    use std::process::{Command, Stdio};
    let run = |args: &[&str]| {
        Command::new(claude)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
    };
    let present = run(&["mcp", "get", clients::SERVER]).with_context(|| {
        format!(
            "running `{}` (Claude Code); add the server by hand: {}",
            claude.to_string_lossy(),
            clients::snippet(Target::Claude)
                .lines()
                .next()
                .unwrap_or_default()
        )
    })?;
    if present.status.success() {
        writeln!(out, "Claude Code already has the koine MCP server")?;
        return Ok(());
    }
    let mut add = vec!["mcp", "add", clients::SERVER, "-s", "user", "--", "koine"];
    let bridge = clients::bridge_args(Target::Claude);
    add.extend(bridge.iter().map(String::as_str));
    let added = run(&add)?;
    if !added.status.success() {
        bail!(
            "`claude mcp add` failed: {}",
            String::from_utf8_lossy(&added.stderr).trim()
        );
    }
    writeln!(
        out,
        "Added the koine MCP server to Claude Code (user scope)"
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
