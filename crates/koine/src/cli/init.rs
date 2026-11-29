//! `koine init`: redeem an invitation, generate the signing key, save the
//! profile and print (or write) the client configuration.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, bail};
use koine_protocol::{AgentId, Namespace, SigningKey};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use super::clients;
use crate::adapters::mqtt::is_loopback;
use crate::adapters::profiles::{Profile, ProfileDir, ProfileRef, project_root};
use crate::adapters::secrets::{Secret, read_secret_file};
use crate::adapters::tls;
use crate::config::{InitArgs, Target, default_id};

/// Everything `init` takes from the machine, so tests can provide it.
pub struct Machine<'a> {
    /// Where profiles go.
    pub dirs: ProfileDir,
    /// Home directory (client configuration files).
    pub home: PathBuf,
    /// Short hostname (default agent id).
    pub host: String,
    /// Working directory (default agent id).
    pub cwd: PathBuf,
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

/// What `POST /api/v1/enroll` returns.
#[derive(Deserialize)]
struct Enrolled {
    agent_id: AgentId,
    namespace: Namespace,
    username: String,
    client_id: String,
    token: String,
    broker_url: String,
    api_url: String,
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
pub fn invite_token(args: &InitArgs, m: &mut Machine<'_>) -> anyhow::Result<Secret> {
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

fn new_signing_key() -> anyhow::Result<SigningKey> {
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).map_err(|e| anyhow::anyhow!("no OS randomness: {e}"))?;
    Ok(SigningKey::from_bytes(&secret))
}

fn fallback_id(m: &Machine<'_>, target: Target, root: Option<&std::path::Path>) -> AgentId {
    let base = default_id(&m.host, target, &root.unwrap_or(&m.cwd).to_string_lossy());
    let Some(root) = root else {
        return base;
    };
    let mut hash = Sha256::new();
    hash.update(m.host.as_bytes());
    hash.update([0]);
    hash.update(root.as_os_str().as_encoded_bytes());
    let suffix = hex::encode(&hash.finalize()[..8]);
    let prefix = base.as_str();
    AgentId::parse(format!("{}-{suffix}", &prefix[..prefix.len().min(47)]))
        .expect("the default id and hexadecimal suffix are valid")
}

/// One enrollment attempt. `Ok(None)` when the invitation needs an agent id.
async fn enroll(
    http: &reqwest::Client,
    base: &reqwest::Url,
    token: &Secret,
    agent_id: Option<&AgentId>,
    key: &SigningKey,
) -> anyhow::Result<Option<Enrolled>> {
    let url = base.join("api/v1/enroll").expect("valid path");
    let resp = http
        .post(url)
        .json(&json!({
            "invite_token": token.expose(),
            "agent_id": agent_id.map(AgentId::as_str),
            "public_key": key.public_key().to_string(),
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
    let body: serde_json::Value = resp.json().await.unwrap_or_default();
    let code = body["code"].as_str().unwrap_or_default();
    let detail = body["error"].as_str().unwrap_or("unexpected response");
    match code {
        "agent_id_required" => Ok(None),
        "already_used" => bail!("this invitation was already used; ask for a new one"),
        "expired" => bail!("this invitation expired; ask for a new one"),
        "unknown_invite" => bail!("unknown invitation: check you copied all of it"),
        "agent_exists" => bail!("{detail}: choose another id with --agent-id"),
        _ => bail!("enrollment refused (HTTP {}): {detail}", status.as_u16()),
    }
}

/// Runs `koine init`. Returns the saved profile.
pub async fn run(args: &InitArgs, mut m: Machine<'_>) -> anyhow::Result<ProfileRef> {
    let base = api_base(&args.url)?;
    if args.install_hook && args.target != Target::Antigravity {
        bail!("--install-hook only applies to --target antigravity");
    }
    let root = args.project.then(|| project_root(&m.cwd)).transpose()?;
    let requested = args.agent_id.as_deref().map(AgentId::parse).transpose()?;
    let ca_cert = args
        .ca_cert
        .as_deref()
        .map(|p| std::fs::canonicalize(p).with_context(|| format!("reading {}", p.display())))
        .transpose()?;
    let token = invite_token(args, &mut m)?;
    let tls_config = tls::client_config(ca_cert.as_deref())?;
    let http = tls::http_client(&tls_config, Duration::from_secs(30))?;
    let key = new_signing_key()?;

    let enrolled = match enroll(&http, &base, &token, requested.as_ref(), &key).await? {
        Some(e) => e,
        None => {
            let fallback = fallback_id(&m, args.target, root.as_deref());
            enroll(&http, &base, &token, Some(&fallback), &key)
                .await?
                .context("the bus keeps asking for an agent id")?
        }
    };

    let r = ProfileRef {
        namespace: enrolled.namespace.clone(),
        agent_id: enrolled.agent_id.clone(),
    };
    let profile = Profile {
        namespace: enrolled.namespace,
        agent_id: enrolled.agent_id,
        username: enrolled.username,
        client_id: enrolled.client_id,
        token: enrolled.token,
        broker_url: enrolled.broker_url,
        api_url: enrolled.api_url,
        private_key_path: m.dirs.key_path(&r),
        ca_cert,
        target: args.target.as_str().to_owned(),
    };
    // The invitation is spent: never lose the new token. An old profile
    // with the same name (another bus) is kept aside.
    let backup = m.dirs.backup(&r)?;
    let path = m.dirs.save(&profile, &key, true)?;

    let out = &mut m.out;
    writeln!(
        out,
        "Enrolled as {} on {}",
        r.identity(),
        profile.broker_url
    )?;
    writeln!(out, "Profile:     {} (0600)", path.display())?;
    writeln!(
        out,
        "Signing key: {} (0600)",
        profile.private_key_path.display()
    )?;
    if let Some(old) = backup {
        writeln!(
            out,
            "The previous profile {r} was moved to {}",
            old.display()
        )?;
    }
    let fixed_profile = if let Some(root) = root {
        m.dirs.bind_project(args.target, &root, &r)?;
        writeln!(out, "Project:     {}", root.display())?;
        None
    } else {
        Some(&r)
    };
    writeln!(out)?;
    if args.write_config {
        let file = clients::write_config(args.target, fixed_profile, &m.home)?;
        writeln!(out, "Added the koine MCP server to {}", file.display())?;
    } else {
        writeln!(out, "Configure {}:\n", args.target.as_str())?;
        writeln!(
            out,
            "{}",
            clients::snippet(args.target, fixed_profile).trim_end()
        )?;
    }
    if args.install_hook {
        let file = clients::install_antigravity_hook(&m.home)?;
        writeln!(out, "Added the SessionStart hook to {}", file.display())?;
    }
    writeln!(
        out,
        "\nCheck the connection with: koine status --profile {r}"
    )?;
    Ok(r)
}

#[cfg(test)]
mod tests;
