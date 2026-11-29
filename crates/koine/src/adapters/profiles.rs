//! Enrolled profiles on disk: `<config>/profiles/<ns>/<agent_id>.json` and
//! the signing key at `<config>/keys/<ns>/<agent_id>.key`, both `0600` in
//! `0700` directories. `<config>` is `$KOINE_CONFIG_DIR`, else
//! `$XDG_CONFIG_HOME/koine`, else `~/.config/koine`.

use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Context, bail};
use koine_protocol::{AgentId, AgentIdentity, Namespace, SigningKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::secrets::{Secret, check_private, read_secret_file};
use crate::config::Target;

/// `<namespace>/<agent_id>`: names a profile.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProfileRef {
    /// Namespace.
    pub namespace: Namespace,
    /// Agent id.
    pub agent_id: AgentId,
}

impl ProfileRef {
    /// The agent identity this profile is for.
    pub fn identity(&self) -> AgentIdentity {
        AgentIdentity::new(self.namespace.clone(), self.agent_id.clone())
    }
}

impl FromStr for ProfileRef {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> anyhow::Result<Self> {
        let (ns, id) = s
            .split_once('/')
            .with_context(|| format!("profile `{s}` must look like <namespace>/<agent_id>"))?;
        Ok(Self {
            namespace: Namespace::parse(ns)?,
            agent_id: AgentId::parse(id)?,
        })
    }
}

impl fmt::Display for ProfileRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.namespace, self.agent_id)
    }
}

/// What `koine init` saved for one enrolled agent.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Profile {
    /// Namespace joined.
    pub namespace: Namespace,
    /// Agent id inside the namespace.
    pub agent_id: AgentId,
    /// MQTT username.
    pub username: String,
    /// MQTT client id.
    pub client_id: String,
    /// Agent token (MQTT password and API bearer token).
    pub token: String,
    /// Broker URL.
    pub broker_url: String,
    /// koined API URL.
    pub api_url: String,
    /// Ed25519 signing key file.
    pub private_key_path: PathBuf,
    /// Private CA to trust, if the bus does not use a public one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_cert: Option<PathBuf>,
    /// Client this profile was created for (informative).
    #[serde(default)]
    pub target: String,
}

impl fmt::Debug for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Profile")
            .field("namespace", &self.namespace)
            .field("agent_id", &self.agent_id)
            .field("token", &"***")
            .field("broker_url", &self.broker_url)
            .field("api_url", &self.api_url)
            .finish_non_exhaustive()
    }
}

impl Profile {
    /// The profile's name.
    pub fn reference(&self) -> ProfileRef {
        ProfileRef {
            namespace: self.namespace.clone(),
            agent_id: self.agent_id.clone(),
        }
    }

    /// The token as a secret.
    pub fn token(&self) -> Secret {
        Secret::new(self.token.clone())
    }

    /// Reads the signing key (a private file with 64 hex characters).
    pub fn signing_key(&self) -> anyhow::Result<SigningKey> {
        read_signing_key(&self.private_key_path)
    }
}

/// Reads an Ed25519 secret key: one line of 64 hex characters in a
/// private file.
pub fn read_signing_key(path: &Path) -> anyhow::Result<SigningKey> {
    let hex_key = read_secret_file(path)?;
    let mut bytes = [0u8; 32];
    hex::decode_to_slice(hex_key.expose(), &mut bytes)
        .with_context(|| format!("{} must hold 64 hex characters", path.display()))?;
    Ok(SigningKey::from_bytes(&bytes))
}

/// The nearest Git worktree root, or the working directory outside Git.
pub fn project_root(cwd: &Path) -> anyhow::Result<PathBuf> {
    let cwd = cwd
        .canonicalize()
        .with_context(|| format!("resolving {}", cwd.display()))?;
    for dir in cwd.ancestors() {
        match dir.join(".git").symlink_metadata() {
            Ok(_) => return Ok(dir.to_owned()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(e)
                    .with_context(|| format!("checking {} for a Git worktree", dir.display()));
            }
        }
    }
    Ok(cwd)
}

/// The configuration directory holding profiles and keys.
#[derive(Debug, Clone)]
pub struct ProfileDir(PathBuf);

impl ProfileDir {
    /// Profiles under `root`.
    pub fn new(root: PathBuf) -> Self {
        Self(root)
    }

    /// `$KOINE_CONFIG_DIR`, `$XDG_CONFIG_HOME/koine` or `~/.config/koine`.
    pub fn from_env() -> anyhow::Result<Self> {
        let var = |k: &str| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        var("KOINE_CONFIG_DIR")
            .or_else(|| var("XDG_CONFIG_HOME").map(|d| d.join("koine")))
            .or_else(|| var("HOME").map(|h| h.join(".config").join("koine")))
            .map(Self)
            .context("no configuration directory: set KOINE_CONFIG_DIR or HOME")
    }

    /// Root directory.
    pub fn root(&self) -> &Path {
        &self.0
    }

    fn project_binding_path(&self, target: Target, root: &Path) -> PathBuf {
        let hash = Sha256::digest(root.as_os_str().as_encoded_bytes());
        self.0
            .join("projects")
            .join(target.as_str())
            .join(hex::encode(hash))
    }

    /// Bind an enrolled profile to a canonical project root and target.
    pub fn bind_project(
        &self,
        target: Target,
        root: &Path,
        profile: &ProfileRef,
    ) -> anyhow::Result<()> {
        self.load(profile)?;
        write_private(
            &self.project_binding_path(target, root),
            profile.to_string().as_bytes(),
        )
    }

    /// Select the enrolled profile for this canonical project root and target.
    pub fn project_profile(&self, target: Target, root: &Path) -> anyhow::Result<Profile> {
        let binding = self.project_binding_path(target, root);
        let name = match binding.symlink_metadata() {
            Ok(_) => read_secret_file(&binding)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!(
                "no koine profile for {} in {}; run `koine init --project --target {} --url <url>` \
                 or `koine bind-project --target {} --profile <namespace>/<agent_id>`",
                target.as_str(),
                root.display(),
                target.as_str(),
                target.as_str()
            ),
            Err(e) => return Err(e).with_context(|| format!("reading {}", binding.display())),
        };
        self.load(&name.expose().parse()?)
    }

    /// Where the profile `r` lives.
    pub fn profile_path(&self, r: &ProfileRef) -> PathBuf {
        self.0
            .join("profiles")
            .join(r.namespace.as_str())
            .join(format!("{}.json", r.agent_id))
    }

    /// Where the signing key of `r` lives.
    pub fn key_path(&self, r: &ProfileRef) -> PathBuf {
        self.0
            .join("keys")
            .join(r.namespace.as_str())
            .join(format!("{}.key", r.agent_id))
    }

    /// Whether `r` exists.
    pub fn exists(&self, r: &ProfileRef) -> bool {
        self.profile_path(r).exists()
    }

    /// Reads profile `r` (refused if other users can read it).
    pub fn load(&self, r: &ProfileRef) -> anyhow::Result<Profile> {
        let path = self.profile_path(r);
        if !path.exists() {
            bail!(
                "no profile {r} (looked for {}); run `koine init` first",
                path.display()
            );
        }
        check_private(&path)?;
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        let profile: Profile = serde_json::from_str(&text)
            .with_context(|| format!("{} is not a valid profile", path.display()))?;
        if &profile.reference() != r {
            bail!("{} belongs to {}", path.display(), profile.reference());
        }
        Ok(profile)
    }

    /// Every profile, sorted.
    pub fn list(&self) -> anyhow::Result<Vec<ProfileRef>> {
        let base = self.0.join("profiles");
        let mut out = Vec::new();
        let Ok(namespaces) = std::fs::read_dir(&base) else {
            return Ok(out);
        };
        for ns in namespaces {
            let ns = ns?;
            if !ns.file_type()?.is_dir() {
                continue;
            }
            for file in std::fs::read_dir(ns.path())? {
                let path = file?.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                let (Some(n), Some(id)) = (
                    ns.file_name().to_str().map(str::to_owned),
                    path.file_stem().and_then(|s| s.to_str()).map(str::to_owned),
                ) else {
                    continue;
                };
                if let Ok(r) = format!("{n}/{id}").parse() {
                    out.push(r);
                }
            }
        }
        out.sort();
        Ok(out)
    }

    /// Moves an existing profile `r` and its key aside (`*.bak-<unix
    /// time>`). Returns the moved profile path, if there was one.
    pub fn backup(&self, r: &ProfileRef) -> anyhow::Result<Option<PathBuf>> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut moved = None;
        for (i, path) in [self.profile_path(r), self.key_path(r)]
            .into_iter()
            .enumerate()
        {
            if path.exists() {
                let mut aside = path.clone().into_os_string();
                aside.push(format!(".bak-{stamp}"));
                let aside = PathBuf::from(aside);
                std::fs::rename(&path, &aside)
                    .with_context(|| format!("moving {} aside", path.display()))?;
                if i == 0 {
                    moved = Some(aside);
                }
            }
        }
        Ok(moved)
    }

    /// Saves `profile` and its signing `key`. Without `overwrite`, an
    /// existing profile or key is an error. Returns the profile path.
    pub fn save(
        &self,
        profile: &Profile,
        key: &SigningKey,
        overwrite: bool,
    ) -> anyhow::Result<PathBuf> {
        let r = profile.reference();
        let (path, key_path) = (self.profile_path(&r), self.key_path(&r));
        if !overwrite && (path.exists() || key_path.exists()) {
            bail!(
                "profile {r} already exists ({}); pass --force to replace it",
                path.display()
            );
        }
        if profile.private_key_path != key_path {
            bail!("the profile must point at {}", key_path.display());
        }
        write_private(&key_path, hex::encode(key.to_bytes()).as_bytes())?;
        let mut json = serde_json::to_vec_pretty(profile)?;
        json.push(b'\n');
        write_private(&path, &json)?;
        Ok(path)
    }
}

/// Creates the directories of `path` (`0700`) and writes `content` to it
/// through a private temporary file renamed into place.
pub fn write_private(path: &Path, content: &[u8]) -> anyhow::Result<()> {
    let parent = path.parent().context("path without a directory")?;
    create_private_dir(parent)?;
    let tmp = parent.join(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| {
        let mut file = options
            .open(&tmp)
            .with_context(|| format!("creating {}", tmp.display()))?;
        file.write_all(content)?;
        file.sync_all()?;
        std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn create_private_dir(dir: &Path) -> anyhow::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(dir)
        .with_context(|| format!("creating {}", dir.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(dir: &ProfileDir, r: &ProfileRef) -> Profile {
        Profile {
            namespace: r.namespace.clone(),
            agent_id: r.agent_id.clone(),
            username: r.identity().to_string(),
            client_id: r.identity().to_string(),
            token: "koi_0123456789abcdef.secret".into(),
            broker_url: "wss://bus.example.com/mqtt".into(),
            api_url: "https://bus.example.com".into(),
            private_key_path: dir.key_path(r),
            ca_cert: None,
            target: "codex".into(),
        }
    }

    #[cfg(unix)]
    fn mode(p: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn refs_parse_and_print() {
        let r: ProfileRef = "team/dev".parse().unwrap();
        assert_eq!(r.to_string(), "team/dev");
        assert_eq!(r.identity().to_string(), "team:dev");
        for bad in ["team", "team/", "/dev", "Team/dev", "team/a/b", "team:dev"] {
            assert!(bad.parse::<ProfileRef>().is_err(), "{bad}");
        }
    }

    #[test]
    fn project_bindings_stay_within_the_worktree_and_target() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = ProfileDir::new(tmp.path().join("koine"));
        let root = tmp.path().join("repo");
        let nested = root.join("nested");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join(".git"), "gitdir: elsewhere\n").unwrap();

        let name: ProfileRef = "team/dev".parse().unwrap();
        let p = profile(&dirs, &name);
        let root = project_root(&root).unwrap();
        assert!(dirs.bind_project(Target::Codex, &root, &name).is_err());
        dirs.save(&p, &SigningKey::from_bytes(&[7; 32]), false)
            .unwrap();
        dirs.bind_project(Target::Codex, &root, &name).unwrap();
        assert_eq!(dirs.project_profile(Target::Codex, &root).unwrap(), p);
        assert!(dirs.project_profile(Target::Opencode, &root).is_err());
        let nested_root = project_root(&nested).unwrap();
        assert_eq!(nested_root, nested.canonicalize().unwrap());
        assert!(dirs.project_profile(Target::Codex, &nested_root).is_err());
        #[cfg(unix)]
        assert_eq!(
            mode(&dirs.project_binding_path(Target::Codex, &root)),
            0o600
        );
    }

    #[test]
    fn saved_profiles_are_private_and_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = ProfileDir::new(tmp.path().join("koine"));
        let r: ProfileRef = "team/dev".parse().unwrap();
        let p = profile(&dir, &r);
        let key = SigningKey::from_bytes(&[7; 32]);
        let path = dir.save(&p, &key, false).unwrap();
        assert_eq!(path, tmp.path().join("koine/profiles/team/dev.json"));
        #[cfg(unix)]
        {
            assert_eq!(mode(&path), 0o600);
            assert_eq!(mode(&dir.key_path(&r)), 0o600);
            assert_eq!(mode(path.parent().unwrap()), 0o700);
            assert_eq!(mode(dir.key_path(&r).parent().unwrap()), 0o700);
        }
        let loaded = dir.load(&r).unwrap();
        assert_eq!(loaded, p);
        assert_eq!(loaded.signing_key().unwrap().to_bytes(), [7; 32]);
        assert!(
            !format!("{loaded:?}").contains("secret"),
            "Debug hides the token"
        );
        assert_eq!(dir.list().unwrap(), std::slice::from_ref(&r));

        let err = dir.save(&p, &key, false).unwrap_err();
        assert!(err.to_string().contains("--force"), "{err}");
        dir.save(&p, &SigningKey::from_bytes(&[8; 32]), true)
            .unwrap();
        assert_eq!(
            dir.load(&r).unwrap().signing_key().unwrap().to_bytes(),
            [8; 32]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_readable_profile_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let dir = ProfileDir::new(tmp.path().to_path_buf());
        let r: ProfileRef = "team/dev".parse().unwrap();
        dir.save(&profile(&dir, &r), &SigningKey::from_bytes(&[7; 32]), false)
            .unwrap();
        std::fs::set_permissions(dir.profile_path(&r), std::fs::Permissions::from_mode(0o644))
            .unwrap();
        let err = dir.load(&r).unwrap_err();
        assert!(err.to_string().contains("chmod 600"), "{err}");
    }

    #[test]
    fn missing_profiles_say_how_to_create_them() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = ProfileDir::new(tmp.path().to_path_buf());
        assert!(dir.list().unwrap().is_empty());
        let err = dir.load(&"team/dev".parse().unwrap()).unwrap_err();
        assert!(err.to_string().contains("koine init"), "{err}");
    }
}
