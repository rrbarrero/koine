//! `koine update`: replaces this binary with a published koine release.
//!
//! It downloads only from this project's GitHub releases, at addresses it
//! builds itself: nothing on the command line or in the environment changes
//! where it downloads from, so a rule allowing `koine update` allows nothing
//! else. The archive must match two SHA-256 digests that reach it by
//! different ways: the `.sha256` file the release workflow uploads next to
//! it, and the digest GitHub computes for the uploaded asset, given by its
//! API. Both come from GitHub, so they protect against a broken or swapped
//! upload, not against someone who controls the repository's releases;
//! TLS to github.com, with the public web roots built into koine, protects
//! the way there. The new binary must answer `--version` with the expected
//! version before it replaces this one, in one rename, and the previous
//! binary stays next to it for `koine rollback`. `koine update` only goes
//! forward; `koine downgrade` goes back, so that allowing `koine update`
//! never allows going back.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, bail};
use async_trait::async_trait;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::adapters::host::hostname;
use crate::adapters::mqtt::{self, BrokerUrl, Connection};
use crate::adapters::profiles::ProfileDir;
use crate::adapters::tls;
use crate::config::{DowngradeArgs, UpdateArgs, VERSION};
use koine_protocol::{AgentCard, Topics};

/// Where releases are described.
const RELEASES_API: &str = "https://api.github.com/repos/rrbarrero/koine/releases/tags/v";
/// Where release files are downloaded from.
const RELEASES_DOWNLOAD: &str = "https://github.com/rrbarrero/koine/releases/download/v";
/// Hosts a download may go through: GitHub sends release files from its
/// own storage hosts.
const ALLOWED_HOSTS: [&str; 4] = [
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
/// Largest archive accepted.
const MAX_ARCHIVE: usize = 64 * 1024 * 1024;
/// Largest release description or digest file accepted.
const MAX_SMALL: usize = 1024 * 1024;
/// How long a download may take.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
/// How long reading the enrolled koined's version may take.
const BUS_TIMEOUT: Duration = Duration::from_secs(10);
/// The previous binary, next to this one.
const PREVIOUS: &str = "koine.previous";

/// A release version, `X.Y.Z`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u32, u32, u32);

impl Version {
    /// Parses `X.Y.Z`, digits only, no leading zeros, nothing around it.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.');
        let mut num = || {
            let p = parts.next()?;
            let ok = !p.is_empty()
                && p.len() <= 6
                && p.bytes().all(|b| b.is_ascii_digit())
                && (p == "0" || !p.starts_with('0'));
            ok.then(|| p.parse().ok()).flatten()
        };
        let v = Self(num()?, num()?, num()?);
        parts.next().is_none().then_some(v)
    }
}

/// The release in what koine prints as its version (`0.33.0 (97e7676f4aa7)`)
/// or a card carries: its first word.
pub fn release_of(text: &str) -> Option<Version> {
    Version::parse(text.split_whitespace().next()?)
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// The release archive this build of koine runs: `None` where releases
/// publish none.
pub fn platform() -> Option<&'static str> {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("x86_64-unknown-linux-musl")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some("aarch64-unknown-linux-musl")
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("aarch64-apple-darwin")
    } else {
        None
    }
}

/// How to build `version` where there is no published binary.
pub fn cargo_command(version: Version) -> String {
    format!(
        "cargo install --locked --git https://github.com/rrbarrero/koine --tag v{version} koine"
    )
}

/// The archive's file name and the folder inside it.
fn archive_name(version: Version, target: &str) -> (String, String) {
    let folder = format!("koine-v{version}-{target}");
    (format!("{folder}.tar.gz"), folder)
}

/// A release as GitHub's API describes it.
#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
struct Asset {
    name: String,
    /// `sha256:<hex>`, computed by GitHub on upload.
    #[serde(default)]
    digest: Option<String>,
}

/// The hex digest in a `shasum -a 256` line for `name`.
fn digest_in_file(text: &str, name: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hex = parts.next()?;
        let file = parts.next()?.trim_start_matches('*');
        (file == name && is_hex64(hex)).then(|| hex.to_ascii_lowercase())
    })
}

fn is_hex64(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// What `koine update` does. It only goes forward: going back is
/// `koine downgrade` or `koine rollback`, so that a rule allowing
/// `koine update` never allows going back.
#[derive(Debug, PartialEq, Eq)]
pub enum Forward {
    /// Already there.
    Same,
    /// Install this newer release.
    Install(Version),
    /// The enrolled koined is older than this koine: nothing to do.
    KoinedOlder(Version),
}

/// From `current`, with `--version` as `asked` and the enrolled koined's
/// version as `koined`: never an older release.
pub fn forward(
    current: Version,
    asked: Option<Version>,
    koined: Option<Version>,
) -> anyhow::Result<Forward> {
    match (asked, koined) {
        (Some(v), _) if v < current => bail!(
            "{v} is older than this koine ({current}); `koine update` only goes forward: `koine downgrade {v}` goes back to it"
        ),
        (Some(v), _) if v == current => Ok(Forward::Same),
        (Some(v), _) => Ok(Forward::Install(v)),
        (None, Some(v)) if v < current => Ok(Forward::KoinedOlder(v)),
        (None, Some(v)) if v == current => Ok(Forward::Same),
        (None, Some(v)) => Ok(Forward::Install(v)),
        (None, None) => bail!(
            "cannot read the enrolled koined's version (no enrolled profile answered); pass --version X.Y.Z"
        ),
    }
}

/// From `current` back to `wanted`, which must be older.
pub fn backward(current: Version, wanted: Version) -> anyhow::Result<Version> {
    match wanted.cmp(&current) {
        std::cmp::Ordering::Less => Ok(wanted),
        std::cmp::Ordering::Equal => bail!("koine is already {current}"),
        std::cmp::Ordering::Greater => bail!(
            "{wanted} is newer than this koine ({current}): `koine update --version {wanted}` installs it"
        ),
    }
}

/// Downloads, so that tests need no network.
#[async_trait]
pub trait Fetch: Send + Sync {
    /// The body of `url` (at most `limit` bytes) and its HTTP status.
    async fn get(&self, url: &str, limit: usize) -> anyhow::Result<(u16, Vec<u8>)>;
}

/// HTTPS to GitHub only: the public web roots built into koine, no proxy
/// from the environment, redirects only to GitHub's hosts.
pub struct GitHub(reqwest::Client);

impl GitHub {
    /// The client.
    pub fn new() -> anyhow::Result<Self> {
        tls::install_crypto_provider();
        let tls = tls::client_config(None)?;
        let policy = reqwest::redirect::Policy::custom(|attempt| {
            let allowed = attempt.url().scheme() == "https"
                && attempt
                    .url()
                    .host_str()
                    .is_some_and(|h| ALLOWED_HOSTS.contains(&h));
            if !allowed || attempt.previous().len() > 5 {
                attempt.stop()
            } else {
                attempt.follow()
            }
        });
        let client = reqwest::Client::builder()
            .use_preconfigured_tls((*tls).clone())
            .no_proxy()
            .redirect(policy)
            .timeout(DOWNLOAD_TIMEOUT)
            .user_agent(format!("koine/{VERSION}"))
            .build()
            .context("failed to build HTTP client")?;
        Ok(Self(client))
    }
}

#[async_trait]
impl Fetch for GitHub {
    async fn get(&self, url: &str, limit: usize) -> anyhow::Result<(u16, Vec<u8>)> {
        let mut resp = self
            .0
            .get(url)
            .send()
            .await
            .with_context(|| format!("downloading {url}"))?;
        let status = resp.status().as_u16();
        let mut body = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .with_context(|| format!("downloading {url}"))?
        {
            if body.len() + chunk.len() > limit {
                bail!("{url} is larger than expected");
            }
            body.extend_from_slice(&chunk);
        }
        Ok((status, body))
    }
}

/// A checked archive of a release.
#[derive(Debug)]
pub struct Download {
    /// The `.tar.gz` bytes.
    pub archive: Vec<u8>,
    /// Its folder inside.
    pub folder: String,
    /// How its digest was checked, for the reader.
    pub checked: String,
}

/// Downloads `version`'s archive for `target` and checks its digests.
pub async fn download(
    fetch: &dyn Fetch,
    version: Version,
    target: &str,
) -> anyhow::Result<Download> {
    let (status, body) = fetch
        .get(&format!("{RELEASES_API}{version}"), MAX_SMALL)
        .await?;
    match status {
        200 => {}
        404 => bail!("there is no published release v{version}"),
        s => bail!("GitHub answered {s} when asked for the release v{version}"),
    }
    let release: Release =
        serde_json::from_slice(&body).context("GitHub's answer is not a release")?;
    if release.tag_name != format!("v{version}") || release.draft || release.prerelease {
        bail!("v{version} is not a published release");
    }
    let (name, folder) = archive_name(version, target);
    let Some(asset) = release.assets.iter().find(|a| a.name == name) else {
        if target.ends_with("apple-darwin") {
            bail!(
                "v{version} has no macOS binary (its build is allowed to fail). Build it with:\n  {}",
                cargo_command(version)
            );
        }
        bail!("v{version} has no binary for {target}");
    };
    let github = asset
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|h| is_hex64(h))
        .map(str::to_ascii_lowercase);
    let (status, sums) = fetch
        .get(
            &format!("{RELEASES_DOWNLOAD}{version}/{name}.sha256"),
            MAX_SMALL,
        )
        .await?;
    let published = (status == 200)
        .then(|| digest_in_file(&String::from_utf8_lossy(&sums), &name))
        .flatten();
    if github.is_none() && published.is_none() {
        bail!("v{version} gives no SHA-256 digest for {name}; nothing was changed");
    }
    let (status, archive) = fetch
        .get(&format!("{RELEASES_DOWNLOAD}{version}/{name}"), MAX_ARCHIVE)
        .await?;
    if status != 200 {
        bail!("GitHub answered {status} for {name}");
    }
    let actual = hex::encode(Sha256::digest(&archive));
    for (expected, source) in [
        (&published, "the .sha256 file"),
        (&github, "GitHub's asset digest"),
    ] {
        if let Some(expected) = expected
            && *expected != actual
        {
            bail!(
                "{name} does not match {source}: got {actual}, expected {expected}; nothing was changed"
            );
        }
    }
    let checked = match (&published, &github) {
        (Some(_), Some(_)) => format!(
            "sha256 {actual}, matching the release's .sha256 file and GitHub's asset digest"
        ),
        (Some(_), None) => format!(
            "sha256 {actual}, matching the release's .sha256 file (GitHub gave no asset digest)"
        ),
        _ => format!(
            "sha256 {actual}, matching GitHub's asset digest (the release has no .sha256 file)"
        ),
    };
    Ok(Download {
        archive,
        folder,
        checked,
    })
}

/// The binary this process runs, with links resolved.
fn this_binary() -> anyhow::Result<PathBuf> {
    let exe = std::env::current_exe().context("cannot tell where this koine is")?;
    exe.canonicalize()
        .with_context(|| format!("cannot resolve {}", exe.display()))
}

/// Refuses a folder this user cannot write in.
fn writable(dir: &Path) -> anyhow::Result<()> {
    let probe = dir.join(format!(".koine-update-probe-{}", std::process::id()));
    std::fs::write(&probe, b"").map_err(|e| {
        anyhow::anyhow!(
            "cannot write in {}: {e}; run it as the user that installed koine there",
            dir.display()
        )
    })?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

/// A work folder next to the binary, removed when dropped.
struct Work(PathBuf);

impl Work {
    fn new(dir: &Path) -> anyhow::Result<Self> {
        let path = dir.join(format!(".koine-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir(&path).with_context(|| format!("cannot create {}", path.display()))?;
        Ok(Self(path))
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What `bin --version` says, if it says it within a few seconds.
fn version_of(bin: &Path) -> anyhow::Result<String> {
    let mut child = Command::new(bin)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("cannot run {}", bin.display()))?;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait()? {
            Some(_) => break,
            None if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50))
            }
            None => {
                let _ = child.kill();
                let _ = child.wait();
                bail!("{} --version did not answer", bin.display());
            }
        }
    }
    let mut out = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take().context("no output")?, &mut out)?;
    Ok(out.trim().to_owned())
}

/// Unpacks the binary from the archive into `work` and checks it says
/// `version`. Only that one file leaves the archive.
fn unpack(download: &Download, version: Version, work: &Path) -> anyhow::Result<PathBuf> {
    let archive = work.join("koine.tar.gz");
    std::fs::write(&archive, &download.archive)?;
    let member = format!("{}/koine", download.folder);
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(work)
        .arg(&member)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .context("cannot run tar")?;
    let new = work.join(&member);
    if !status.success() || !new.is_file() {
        bail!("the archive has no {member}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;
    }
    let said = version_of(&new)?;
    if said.strip_prefix("koine ").and_then(release_of) != Some(version) {
        bail!("the new binary says {said:?}, not koine {version}; nothing was changed");
    }
    Ok(new)
}

/// Puts `new` in place of `binary`, keeping `binary` as `previous`. The
/// last step is one rename, so `binary` is never missing.
pub fn swap(binary: &Path, new: &Path, previous: &Path) -> anyhow::Result<()> {
    let staged = binary.with_file_name(format!(".koine-new-{}", std::process::id()));
    let kept = previous.with_file_name(format!(".koine-previous-{}", std::process::id()));
    let result = (|| {
        std::fs::copy(new, &staged).context("cannot stage the new binary")?;
        std::fs::copy(binary, &kept).context("cannot keep the current binary")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
            std::fs::set_permissions(&kept, std::fs::Permissions::from_mode(0o755))?;
        }
        std::fs::rename(&kept, previous).context("cannot keep the current binary")?;
        std::fs::rename(&staged, binary).context("cannot put the new binary in place")
    })();
    let _ = std::fs::remove_file(&staged);
    let _ = std::fs::remove_file(&kept);
    result
}

/// Puts `previous` back in place of `binary`, and `binary` as the new
/// `previous`: a second rollback undoes the first.
pub fn roll_back(binary: &Path, previous: &Path) -> anyhow::Result<()> {
    if !previous.is_file() {
        bail!("there is no previous koine at {}", previous.display());
    }
    let said = version_of(previous)?;
    if !said.starts_with("koine ") {
        bail!("{} says {said:?}; nothing was changed", previous.display());
    }
    let staged = binary.with_file_name(format!(".koine-rollback-{}", std::process::id()));
    std::fs::copy(previous, &staged).context("cannot stage the previous binary")?;
    let result = swap(binary, &staged, previous);
    let _ = std::fs::remove_file(&staged);
    result
}

/// The enrolled koined's version and the cards of the bus, from the first
/// enrolled profile that answers.
async fn bus_view(dirs: &ProfileDir) -> Option<(Version, Vec<AgentCard>)> {
    for r in dirs.list().ok()? {
        let Ok(profile) = dirs.load(&r) else { continue };
        let Ok(tls) = tls::client_config(profile.ca_cert.as_deref()) else {
            continue;
        };
        let Ok(url) = BrokerUrl::parse(&profile.broker_url, false) else {
            continue;
        };
        let conn = Connection {
            url,
            credentials: Some((profile.username.clone(), profile.token())),
            tls,
        };
        let topics = Topics::new(r.namespace.clone());
        let read =
            tokio::time::timeout(BUS_TIMEOUT, mqtt::read_cards(&conn, &topics, &r.identity()))
                .await;
        let Ok(Ok(cards)) = read else { continue };
        let version = cards
            .iter()
            .find(|c| c.id.is_operator())
            .and_then(|c| release_of(&c.version));
        if let Some(v) = version {
            return Some((v, cards));
        }
    }
    None
}

/// The koine processes of this host the bus sees on another version than
/// `version`: they keep running the old binary until restarted.
pub fn still_old(cards: &[AgentCard], host: &str, version: Version) -> Vec<String> {
    let mut out: Vec<String> = cards
        .iter()
        .filter(|c| c.online && c.host == host && !c.id.is_operator())
        .filter(|c| release_of(&c.version) != Some(version))
        .map(|c| {
            let name = c
                .alias
                .as_ref()
                .map_or_else(|| c.id.to_string(), ToString::to_string);
            format!(
                "{name} ({}, {})",
                c.kind.as_str(),
                if c.version.is_empty() {
                    "unknown version"
                } else {
                    &c.version
                }
            )
        })
        .collect();
    out.sort();
    out
}

/// Refreshes koine's own entries in the client hooks already configured
/// here; never permissions or allow lists.
fn refresh_hooks(out: &mut dyn Write) -> anyhow::Result<()> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .context("HOME is not set")?;
    let codex_home = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    let changed = super::clients::refresh_hooks(&home, &codex_home)?;
    if changed.is_empty() {
        writeln!(out, "koine's client hooks are up to date")?;
    }
    for file in changed {
        writeln!(out, "Refreshed koine's hooks in {}", file.display())?;
    }
    // Hooks up to date say nothing of what else runs another koine.
    let this = this_binary()?;
    inuse::tell(&inuse::others(&home, &this), &this, &home, out)?;
    Ok(())
}

/// This binary, the one `koine` that a change replaces, and where the
/// previous one is kept. Run as `koine.previous` (after going back to a
/// release without these commands), it changes `koine` next to it.
fn places() -> anyhow::Result<(PathBuf, PathBuf, PathBuf)> {
    let mut binary = this_binary()?;
    let dir = binary
        .parent()
        .context("the binary has no folder")?
        .to_owned();
    let previous = dir.join(PREVIOUS);
    if binary == previous {
        binary = dir.join("koine");
    }
    Ok((binary, dir, previous))
}

fn current() -> anyhow::Result<Version> {
    release_of(VERSION).context("this koine has no release version")
}

fn target_platform() -> anyhow::Result<&'static str> {
    platform().with_context(|| {
        format!(
            "koine publishes no binary for this platform ({} {}); build it with cargo",
            std::env::consts::OS,
            std::env::consts::ARCH
        )
    })
}

/// `koine update`: forward only.
pub async fn run(args: &UpdateArgs, out: &mut dyn Write) -> anyhow::Result<()> {
    if args.hooks {
        return refresh_hooks(out);
    }
    if args.unify {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .context("HOME is not set")?;
        let (binary, _, _) = places()?;
        let others = inuse::others(&home, &binary);
        if others.is_empty() {
            writeln!(
                out,
                "Everything here runs this koine ({}).",
                inuse::shown(&binary, &home)
            )?;
            return Ok(());
        }
        return inuse::unify(&others, &binary, &home, out);
    }
    let (binary, dir, previous) = places()?;
    let current = current()?;
    let asked = args
        .version
        .as_deref()
        .map(|v| Version::parse(v).context("--version takes X.Y.Z"))
        .transpose()?;
    let view = bus_view(&ProfileDir::from_env()?).await;
    match forward(current, asked, view.as_ref().map(|(v, _)| *v))? {
        Forward::Same => {
            writeln!(out, "koine is already {current} ({})", binary.display())?;
            if !args.check {
                after(&binary, current, view.as_ref(), out)?;
            }
            Ok(())
        }
        Forward::KoinedOlder(v) => {
            writeln!(
                out,
                "The enrolled koined is {v}, older than this koine ({current}): nothing changed. \
                 `koine downgrade {v}` goes back to it."
            )?;
            Ok(())
        }
        Forward::Install(v) => {
            install(&binary, &dir, &previous, current, v, args.check, out).await?;
            if !args.check {
                after(&binary, v, view.as_ref(), out)?;
            }
            Ok(())
        }
    }
}

/// `koine downgrade X.Y.Z`: back to an older release.
pub async fn downgrade(args: &DowngradeArgs, out: &mut dyn Write) -> anyhow::Result<()> {
    let (binary, dir, previous) = places()?;
    let current = current()?;
    let wanted = backward(
        current,
        Version::parse(&args.version).context("downgrade takes X.Y.Z")?,
    )?;
    install(&binary, &dir, &previous, current, wanted, args.check, out).await?;
    if !args.check {
        let view = bus_view(&ProfileDir::from_env()?).await;
        after(&binary, wanted, view.as_ref(), out)?;
    }
    Ok(())
}

/// `koine rollback`: puts the previous binary back.
pub fn rollback(out: &mut dyn Write) -> anyhow::Result<()> {
    let (binary, dir, previous) = places()?;
    writable(&dir)?;
    roll_back(&binary, &previous)?;
    writeln!(
        out,
        "{} is back: {}",
        version_of(&binary)?,
        binary.display()
    )?;
    Ok(())
}

/// Downloads, checks and puts `wanted` in place of `binary`.
async fn install(
    binary: &Path,
    dir: &Path,
    previous: &Path,
    current: Version,
    wanted: Version,
    check: bool,
    out: &mut dyn Write,
) -> anyhow::Result<()> {
    let target = target_platform()?;
    writable(dir)?;
    let fetch = GitHub::new()?;
    let download = download(&fetch, wanted, target).await?;
    writeln!(out, "Checked the archive of {wanted}: {}", download.checked)?;
    if check {
        writeln!(
            out,
            "It would replace {} ({current}) with {wanted}. Nothing was changed.",
            binary.display()
        )?;
        return Ok(());
    }
    let work = Work::new(dir)?;
    let new = unpack(&download, wanted, &work.0)?;
    swap(binary, &new, previous)?;
    drop(work);
    writeln!(
        out,
        "koine {wanted} is in place: {} (the previous one is {}; `koine rollback` puts it back)",
        binary.display(),
        previous.display()
    )?;
    Ok(())
}

/// After a change: the hooks, refreshed by the binary now in place, and the
/// processes still on another version.
fn after(
    binary: &Path,
    now: Version,
    view: Option<&(Version, Vec<AgentCard>)>,
    out: &mut dyn Write,
) -> anyhow::Result<()> {
    // The binary in place knows its own hooks.
    let refreshed = Command::new(binary)
        .args(["update", "--hooks"])
        .stdin(Stdio::null())
        .output()
        .context("cannot run koine to refresh the hooks")?;
    out.write_all(&refreshed.stdout)?;
    if !refreshed.status.success() {
        let said = String::from_utf8_lossy(&refreshed.stderr);
        if said.contains("unrecognized subcommand") {
            writeln!(
                out,
                "koine {now} cannot refresh client hooks (it has no `koine update`): they stay as they were"
            )?;
        } else {
            writeln!(out, "Could not refresh the client hooks: {}", said.trim())?;
        }
    }
    match view {
        Some((_, cards)) => {
            let old = still_old(cards, &hostname(), now);
            if old.is_empty() {
                writeln!(out, "No koine process of this host is on another version.")?;
            } else {
                writeln!(
                    out,
                    "Still running another version until restarted (nothing was restarted):"
                )?;
                for line in old {
                    writeln!(out, "  {line}")?;
                }
            }
        }
        None => writeln!(
            out,
            "Bridges and launchers already running keep the old binary until restarted."
        )?,
    }
    Ok(())
}

pub mod inuse;

#[cfg(test)]
mod tests;
