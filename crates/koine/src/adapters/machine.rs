//! Agents created by an enrolled machine. The first bridge started with
//! `--project` in a project with no bound profile asks the bus, with the
//! machine token, for an agent of its own (`<machine>-<client>-<directory>`),
//! saves its profile and binds it to the project. Later bridges there use
//! that profile like any other, after asking the bus whether the agent
//! still exists: if an administrator deleted it, they create it again.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use koine_protocol::{AgentId, SigningKey};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::profiles::{
    EnrolledAgent, MachineProfile, Profile, ProfileDir, ProfileRef, create_private_dir,
    new_signing_key,
};
use super::tls;
use crate::config::{Target, default_id};

/// Most attempts when the bus answers `429 Too Many Requests`.
const MAX_ATTEMPTS: u32 = 4;
/// Longest wait between two attempts.
const MAX_WAIT: Duration = Duration::from_secs(60);
/// Longest wait for the bus to say whether a bound agent still exists.
const CHECK_TIMEOUT: Duration = Duration::from_secs(5);

/// The profile for `target` in the project at `root`: the bound one, else a
/// new agent created by the enrolled machine (`choice`, or the only one).
/// Projects bound before machines existed keep their profile.
pub async fn project_profile(
    dirs: &ProfileDir,
    target: Target,
    root: &Path,
    choice: Option<&str>,
) -> anyhow::Result<Profile> {
    if let Err(e) = dirs.remember_project(root) {
        tracing::debug!("could not record the project for launchers: {e:#}");
    }
    if let Some(r) = dirs.project_binding(target, root)? {
        return bound(dirs, target, root, choice, r).await;
    }
    let machine = choose(dirs, target, root, choice)?;
    // Two bridges starting together in the same project must create one
    // agent: the second one waits here and then finds the binding.
    let _lock = lock(dirs.project_lock_path(target, root)).await?;
    if let Some(r) = dirs.project_binding(target, root)? {
        return dirs.load(&r);
    }
    let id = agent_id(&machine.name, target, root, |id| {
        dirs.exists(&ProfileRef {
            namespace: machine.namespace.clone(),
            agent_id: id.clone(),
        })
    });
    create(dirs, &machine, target, root, &id).await
}

/// The bound profile `r`. If a local machine created that agent and the bus
/// says it no longer exists (an administrator deleted it), the machine
/// creates it again with a new token and key. When the bus cannot answer,
/// the local profile is used as it is.
async fn bound(
    dirs: &ProfileDir,
    target: Target,
    root: &Path,
    choice: Option<&str>,
    r: ProfileRef,
) -> anyhow::Result<Profile> {
    let Some(machine) = creator(dirs, &r, choice) else {
        return dirs.load(&r);
    };
    match exists(&machine, &r.agent_id).await {
        Ok(false) => {}
        Ok(true) => return dirs.load(&r),
        Err(e) => {
            tracing::debug!(agent = %r.identity(), "could not check the agent on the bus: {e:#}");
            return dirs.load(&r);
        }
    }
    let _lock = lock(dirs.project_lock_path(target, root)).await?;
    // Another bridge may have created it again while this one waited.
    if let Some(current) = dirs.project_binding(target, root)?
        && (current != r || exists(&machine, &r.agent_id).await.unwrap_or(true))
    {
        return dirs.load(&current);
    }
    tracing::warn!(agent = %r.identity(), "this project's agent was deleted on the bus; creating it again");
    create(dirs, &machine, target, root, &r.agent_id).await
}

/// The local machine that created the agent of `r`: the chosen one, or
/// the one of its namespace whose name prefixes the agent id.
fn creator(dirs: &ProfileDir, r: &ProfileRef, choice: Option<&str>) -> Option<MachineProfile> {
    let refs = match choice {
        Some(c) => vec![c.parse().ok()?],
        None => dirs.list_machines().ok()?,
    };
    refs.iter()
        .filter_map(|m| dirs.load_machine(m).ok())
        .filter(|m| {
            m.namespace == r.namespace
                && r.agent_id
                    .as_str()
                    .strip_prefix(m.name.as_str())
                    .is_some_and(|rest| rest.len() > 1 && rest.starts_with('-'))
        })
        .max_by_key(|m| m.name.as_str().len())
}

/// Creates the agent `id` with `machine`, saves its profile and binds it to
/// the project. The previous profile with that id, if any, is backed up.
async fn create(
    dirs: &ProfileDir,
    machine: &MachineProfile,
    target: Target,
    root: &Path,
    id: &AgentId,
) -> anyhow::Result<Profile> {
    let key = new_signing_key()?;
    let enrolled = request(machine, id, &key).await?;
    let profile = enrolled.into_profile(dirs, machine.ca_cert.clone(), target);
    let r = profile.reference();
    dirs.backup(&r)?;
    dirs.save(&profile, &key, true)?;
    dirs.bind_project(target, root, &r)?;
    tracing::info!(
        agent = %r.identity(),
        machine = %machine.reference(),
        project = %root.display(),
        "created this project's agent"
    );
    Ok(profile)
}

/// The profile of this machine's launcher, `<machine>-launcher`, created
/// with the machine token the first time.
pub async fn launcher_profile(dirs: &ProfileDir, choice: Option<&str>) -> anyhow::Result<Profile> {
    let machine = choose(dirs, Target::Generic, Path::new("the launcher"), choice)?;
    let id = AgentId::parse(format!("{}-launcher", machine.name))
        .context("the machine name is too long for a launcher id")?;
    let r = ProfileRef {
        namespace: machine.namespace.clone(),
        agent_id: id.clone(),
    };
    if dirs.exists(&r) {
        return dirs.load(&r);
    }
    let key = new_signing_key()?;
    let enrolled = request(&machine, &id, &key).await?;
    let profile = enrolled.into_profile(dirs, machine.ca_cert.clone(), Target::Generic);
    dirs.save(&profile, &key, true)?;
    tracing::info!(agent = %r.identity(), "created this machine's launcher");
    Ok(profile)
}

fn choose(
    dirs: &ProfileDir,
    target: Target,
    root: &Path,
    choice: Option<&str>,
) -> anyhow::Result<MachineProfile> {
    if let Some(choice) = choice {
        return dirs.load_machine(&choice.parse()?);
    }
    match dirs.list_machines()?.as_slice() {
        [one] => dirs.load_machine(one),
        [] => bail!(
            "no koine agent for {} in {}, and this machine is not connected: \
             run `koine init --url <url>` once with an invitation from the panel",
            target.as_str(),
            root.display(),
        ),
        many => bail!(
            "several enrolled machines ({}); choose one with --machine or KOINE_MACHINE",
            many.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// `<machine>-<target>-<directory>`, or with a suffix from the project path
/// when another local profile already has that id (another project with
/// the same directory name).
pub fn agent_id(
    machine: &AgentId,
    target: Target,
    root: &Path,
    taken: impl Fn(&AgentId) -> bool,
) -> AgentId {
    let base = default_id(machine.as_str(), target, &root.to_string_lossy());
    if !taken(&base) {
        return base;
    }
    let hash = Sha256::digest(root.as_os_str().as_encoded_bytes());
    let suffix = hex::encode(&hash[..8]);
    let prefix = base.as_str();
    AgentId::parse(format!("{}-{suffix}", &prefix[..prefix.len().min(47)]))
        .expect("the default id and hexadecimal suffix are valid")
}

/// Takes the exclusive lock at `path`, released when the file is dropped.
async fn lock(path: PathBuf) -> anyhow::Result<std::fs::File> {
    tokio::task::spawn_blocking(move || {
        create_private_dir(path.parent().context("lock path without a directory")?)?;
        let mut options = std::fs::OpenOptions::new();
        options.create(true).truncate(false).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        file.lock()
            .with_context(|| format!("locking {}", path.display()))?;
        Ok(file)
    })
    .await
    .context("lock task failed")?
}

fn api_url(machine: &MachineProfile) -> anyhow::Result<reqwest::Url> {
    let mut base = reqwest::Url::parse(&machine.api_url)
        .with_context(|| format!("invalid api_url in machine {}", machine.reference()))?;
    if !base.path().ends_with('/') {
        let path = format!("{}/", base.path());
        base.set_path(&path);
    }
    Ok(base.join("api/v1/machine/agents").expect("valid path"))
}

/// Whether the agent `id` of `machine` exists on the bus.
async fn exists(machine: &MachineProfile, id: &AgentId) -> anyhow::Result<bool> {
    let mut url = api_url(machine)?;
    url.path_segments_mut()
        .expect("an http(s) URL has a path")
        .push(id.as_str());
    let tls_config = tls::client_config(machine.ca_cert.as_deref())?;
    let http = tls::http_client(&tls_config, CHECK_TIMEOUT)?;
    let resp = http
        .get(url)
        .bearer_auth(machine.token().expose())
        .send()
        .await
        .with_context(|| format!("cannot reach {}", machine.api_url))?;
    match resp.status() {
        reqwest::StatusCode::OK => Ok(true),
        reqwest::StatusCode::NOT_FOUND => {
            let body: serde_json::Value = resp.json().await.unwrap_or_default();
            // Only a koined that knows this endpoint says the agent is gone.
            if body["code"] == "agent_not_found" {
                Ok(false)
            } else {
                bail!("the bus does not report agents")
            }
        }
        status => bail!("HTTP {}", status.as_u16()),
    }
}

/// Asks the bus for the agent `id` with the signing key `key`.
async fn request(
    machine: &MachineProfile,
    id: &AgentId,
    key: &SigningKey,
) -> anyhow::Result<EnrolledAgent> {
    let url = api_url(machine)?;
    let tls_config = tls::client_config(machine.ca_cert.as_deref())?;
    let http = tls::http_client(&tls_config, Duration::from_secs(30))?;
    let body = json!({ "agent_id": id.as_str(), "public_key": key.public_key().to_string() });
    let mut attempt = 1;
    loop {
        let resp = http
            .post(url.clone())
            .bearer_auth(machine.token().expose())
            .json(&body)
            .send()
            .await
            .with_context(|| format!("cannot reach {}", machine.api_url))?;
        let status = resp.status();
        if status == reqwest::StatusCode::CREATED {
            return resp
                .json()
                .await
                .context("invalid response creating the agent");
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS && attempt < MAX_ATTEMPTS {
            let wait = resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse().ok())
                .map_or(Duration::from_secs(5), Duration::from_secs)
                .min(MAX_WAIT);
            tracing::warn!(?wait, "the bus is limiting new agents; retrying");
            tokio::time::sleep(wait).await;
            attempt += 1;
            continue;
        }
        let body: serde_json::Value = resp.json().await.unwrap_or_default();
        let detail = body["error"].as_str().unwrap_or("unexpected response");
        match body["code"].as_str().unwrap_or_default() {
            "unauthorized" => bail!(
                "the bus refused machine {}: it was disabled or its token is not current. \
                 Connect it again with `koine init`",
                machine.reference()
            ),
            _ => bail!(
                "could not create agent {id} (HTTP {}): {detail}",
                status.as_u16()
            ),
        }
    }
}

#[cfg(test)]
mod tests;
