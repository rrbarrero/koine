use std::collections::HashMap;
use std::sync::Mutex;

use clap::Parser;
use koine_protocol::{AgentId, AgentKind};

use super::*;
use crate::config::{Cli, Command as Cmd};

const TARGET: &str = "x86_64-unknown-linux-musl";

fn v(text: &str) -> Version {
    Version::parse(text).unwrap()
}

#[test]
fn versions_are_three_plain_numbers() {
    assert_eq!(v("0.34.0"), Version(0, 34, 0));
    for bad in [
        "",
        "1",
        "1.2",
        "1.2.3.4",
        "01.2.3",
        "1.2.x",
        "v1.2.3",
        " 1.2.3",
        "1.2.3-rc1",
        "1..3",
        "1234567.0.0",
    ] {
        assert_eq!(Version::parse(bad), None, "{bad:?}");
    }
    assert!(v("0.10.0") > v("0.9.9"));
    assert_eq!(v("1.2.3").to_string(), "1.2.3");
    assert_eq!(release_of("0.33.0 (97e7676f4aa7)"), Some(v("0.33.0")));
    assert_eq!(release_of("0.33.0"), Some(v("0.33.0")));
    assert_eq!(release_of("dev"), None);
    assert_eq!(
        release_of(VERSION),
        Version::parse(env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn update_never_ends_on_an_older_release_whatever_it_is_given() {
    let current = v("0.34.0");
    let choices = [
        None,
        Some(v("0.33.0")),
        Some(v("0.34.0")),
        Some(v("0.35.0")),
    ];
    for asked in choices {
        for koined in choices {
            match forward(current, asked, koined) {
                Ok(Forward::Install(to)) => assert!(to > current, "{asked:?} {koined:?} -> {to}"),
                Ok(Forward::Same | Forward::KoinedOlder(_)) => {}
                Err(e) => {
                    let e = e.to_string();
                    assert!(
                        e.contains("koine downgrade") || e.contains("pass --version"),
                        "{asked:?} {koined:?}: {e}"
                    );
                }
            }
        }
    }
    let refused = forward(current, Some(v("0.33.0")), Some(v("0.35.0")))
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("only goes forward") && refused.contains("`koine downgrade 0.33.0`"),
        "{refused}"
    );
    assert_eq!(
        forward(current, None, Some(v("0.33.0"))).unwrap(),
        Forward::KoinedOlder(v("0.33.0"))
    );
    assert_eq!(
        forward(current, None, Some(v("0.35.0"))).unwrap(),
        Forward::Install(v("0.35.0"))
    );
    assert_eq!(
        forward(current, Some(v("0.34.0")), None).unwrap(),
        Forward::Same
    );
}

#[test]
fn downgrade_only_goes_back() {
    let current = v("0.34.0");
    assert_eq!(backward(current, v("0.33.0")).unwrap(), v("0.33.0"));
    assert!(
        backward(current, v("0.34.0"))
            .unwrap_err()
            .to_string()
            .contains("already")
    );
    assert!(
        backward(current, v("0.35.0"))
            .unwrap_err()
            .to_string()
            .contains("koine update --version 0.35.0")
    );
}

#[test]
fn the_command_line_takes_nothing_that_could_point_elsewhere_or_back() {
    let parse = |args: &[&str]| Cli::try_parse_from(["koine"].iter().chain(args));
    let Cmd::Update(a) = parse(&["update", "--version", "0.34.0", "--check"])
        .unwrap()
        .command
    else {
        panic!("not update")
    };
    assert_eq!(a.version.as_deref(), Some("0.34.0"));
    assert!(a.check && !a.hooks);
    for ok in [
        &["update"][..],
        &["update", "--check"],
        &["update", "--hooks"],
        &["update", "--version", "1.2.3"],
    ] {
        assert!(parse(ok).is_ok(), "{ok:?}");
    }
    for bad in [
        &["update", "--url", "https://example.com"][..],
        &["update", "https://example.com"],
        &["update", "--rollback"],
        &["update", "--allow-downgrade"],
        &["update", "--version", "0.33.0", "--allow-downgrade"],
        &["update", "--hooks", "--check"],
        &["update", "--", "sh"],
        &["rollback", "now"],
        &["downgrade"],
        &["downgrade", "0.33.0", "--url", "x"],
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
    let Cmd::Downgrade(d) = parse(&["downgrade", "0.33.0", "--check"]).unwrap().command else {
        panic!("not downgrade")
    };
    assert_eq!((d.version.as_str(), d.check), ("0.33.0", true));
    assert!(matches!(
        parse(&["rollback"]).unwrap().command,
        Cmd::Rollback
    ));
    assert!(
        Cli::try_parse_from(["koine", "--version"]).is_err(),
        "koine's own --version still prints"
    );
}

#[test]
fn platforms_with_a_published_binary() {
    if cfg!(target_os = "linux") || cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        assert!(platform().is_some());
    }
    assert!(cargo_command(v("0.34.0")).contains("--tag v0.34.0 koine"));
}

#[test]
fn reads_a_shasum_line() {
    let hex = "a".repeat(64);
    let text = format!("{hex}  koine-v1.0.0-x.tar.gz\n");
    assert_eq!(
        digest_in_file(&text, "koine-v1.0.0-x.tar.gz"),
        Some(hex.clone())
    );
    assert_eq!(
        digest_in_file(&format!("{hex} *koine.tar.gz"), "koine.tar.gz"),
        Some(hex.clone())
    );
    assert_eq!(digest_in_file(&text, "other.tar.gz"), None);
    assert_eq!(digest_in_file("abc  koine.tar.gz", "koine.tar.gz"), None);
}

/// GitHub, from memory.
#[derive(Default)]
struct FakeGitHub {
    files: HashMap<String, (u16, Vec<u8>)>,
    asked: Mutex<Vec<String>>,
}

#[async_trait]
impl Fetch for FakeGitHub {
    async fn get(&self, url: &str, limit: usize) -> anyhow::Result<(u16, Vec<u8>)> {
        self.asked.lock().unwrap().push(url.to_owned());
        let (status, body) = self.files.get(url).cloned().unwrap_or((404, Vec::new()));
        if body.len() > limit {
            bail!("{url} is larger than expected");
        }
        Ok((status, body))
    }
}

fn release(
    version: &str,
    target: &str,
    archive: &[u8],
    sha_file: Option<&str>,
    github: Option<&str>,
) -> FakeGitHub {
    let name = format!("koine-v{version}-{target}.tar.gz");
    let real = hex::encode(Sha256::digest(archive));
    let mut asset = serde_json::json!({ "name": name });
    if let Some(d) = github {
        asset["digest"] =
            serde_json::json!(format!("sha256:{}", if d == "real" { &real } else { d }));
    }
    let mut fake = FakeGitHub::default();
    let api = serde_json::json!({ "tag_name": format!("v{version}"), "draft": false, "prerelease": false, "assets": [asset] });
    fake.files.insert(
        format!("{RELEASES_API}{version}"),
        (200, api.to_string().into_bytes()),
    );
    let base = format!("{RELEASES_DOWNLOAD}{version}/{name}");
    fake.files.insert(base.clone(), (200, archive.to_vec()));
    if let Some(s) = sha_file {
        let line = format!("{}  {name}\n", if s == "real" { &real } else { s });
        fake.files
            .insert(format!("{base}.sha256"), (200, line.into_bytes()));
    }
    fake
}

#[tokio::test]
async fn an_archive_must_match_both_digests() {
    let bytes = b"archive bytes";
    let both = download(
        &release("1.2.3", TARGET, bytes, Some("real"), Some("real")),
        v("1.2.3"),
        TARGET,
    )
    .await
    .unwrap();
    assert_eq!(both.archive, bytes);
    assert_eq!(both.folder, format!("koine-v1.2.3-{TARGET}"));
    assert!(
        both.checked.contains(".sha256 file and GitHub"),
        "{}",
        both.checked
    );

    let only_file = download(
        &release("1.2.3", TARGET, bytes, Some("real"), None),
        v("1.2.3"),
        TARGET,
    )
    .await
    .unwrap();
    assert!(
        only_file.checked.contains("GitHub gave no asset digest"),
        "{}",
        only_file.checked
    );
    let only_github = download(
        &release("1.2.3", TARGET, bytes, None, Some("real")),
        v("1.2.3"),
        TARGET,
    )
    .await
    .unwrap();
    assert!(
        only_github.checked.contains("no .sha256 file"),
        "{}",
        only_github.checked
    );

    let wrong = "b".repeat(64);
    for fake in [
        release("1.2.3", TARGET, bytes, Some(&wrong), Some("real")),
        release("1.2.3", TARGET, bytes, Some("real"), Some(&wrong)),
    ] {
        let e = download(&fake, v("1.2.3"), TARGET)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("does not match") && e.contains("nothing was changed"),
            "{e}"
        );
    }
    let e = download(
        &release("1.2.3", TARGET, bytes, None, None),
        v("1.2.3"),
        TARGET,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(e.contains("no SHA-256 digest"), "{e}");
}

#[tokio::test]
async fn only_published_releases_of_this_project_and_platform() {
    let fake = release("1.2.3", TARGET, b"x", Some("real"), Some("real"));
    let e = download(&fake, v("9.9.9"), TARGET)
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("no published release v9.9.9"), "{e}");
    let e = download(&fake, v("1.2.3"), "aarch64-apple-darwin")
        .await
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("no macOS binary") && e.contains("cargo install --locked"),
        "{e}"
    );
    let e = download(&fake, v("1.2.3"), "aarch64-unknown-linux-musl")
        .await
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("no binary for aarch64-unknown-linux-musl"),
        "{e}"
    );

    let mut draft = release("1.2.3", TARGET, b"x", Some("real"), None);
    draft.files.insert(
        format!("{RELEASES_API}1.2.3"),
        (
            200,
            br#"{"tag_name":"v1.2.3","draft":true,"assets":[]}"#.to_vec(),
        ),
    );
    assert!(
        download(&draft, v("1.2.3"), TARGET)
            .await
            .unwrap_err()
            .to_string()
            .contains("not a published")
    );

    for url in fake.asked.lock().unwrap().iter() {
        assert!(
            url.starts_with("https://api.github.com/repos/rrbarrero/koine/releases/tags/v")
                || url.starts_with("https://github.com/rrbarrero/koine/releases/download/v"),
            "{url}"
        );
    }
}

#[cfg(unix)]
fn script(path: &Path, says: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, format!("#!/bin/sh\necho '{says}'\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn the_swap_keeps_the_previous_binary_and_a_rollback_toggles() {
    let dir = tempfile::tempdir().unwrap();
    let (binary, new, previous) = (
        dir.path().join("koine"),
        dir.path().join("new"),
        dir.path().join(PREVIOUS),
    );
    script(&binary, "koine 1.0.0");
    script(&new, "koine 2.0.0");
    swap(&binary, &new, &previous).unwrap();
    assert_eq!(version_of(&binary).unwrap(), "koine 2.0.0");
    assert_eq!(version_of(&previous).unwrap(), "koine 1.0.0");
    roll_back(&binary, &previous).unwrap();
    assert_eq!(version_of(&binary).unwrap(), "koine 1.0.0");
    assert_eq!(version_of(&previous).unwrap(), "koine 2.0.0");
    roll_back(&binary, &previous).unwrap();
    assert_eq!(version_of(&binary).unwrap(), "koine 2.0.0");
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 3, "nothing left behind: {names:?}");

    let empty = tempfile::tempdir().unwrap();
    let lone = empty.path().join("koine");
    script(&lone, "koine 1.0.0");
    assert!(
        roll_back(&lone, &empty.path().join(PREVIOUS))
            .unwrap_err()
            .to_string()
            .contains("no previous")
    );
    let liar = empty.path().join(PREVIOUS);
    script(&liar, "something else");
    assert!(roll_back(&lone, &liar).is_err());
    assert_eq!(version_of(&lone).unwrap(), "koine 1.0.0", "untouched");
}

#[cfg(unix)]
#[test]
fn only_the_binary_leaves_the_archive_and_it_must_say_its_version() {
    let pack = |says: &str, member: &str| {
        let src = tempfile::tempdir().unwrap();
        let folder = format!("koine-v2.0.0-{TARGET}");
        std::fs::create_dir(src.path().join(&folder)).unwrap();
        script(&src.path().join(&folder).join(member), says);
        std::fs::write(src.path().join(&folder).join("README.md"), "readme").unwrap();
        let out = src.path().join("a.tar.gz");
        assert!(
            Command::new("tar")
                .arg("-czf")
                .arg(&out)
                .arg("-C")
                .arg(src.path())
                .arg(&folder)
                .status()
                .unwrap()
                .success()
        );
        Download {
            archive: std::fs::read(out).unwrap(),
            folder,
            checked: String::new(),
        }
    };
    let work = tempfile::tempdir().unwrap();
    let new = unpack(
        &pack("koine 2.0.0 (0123456789ab)", "koine"),
        v("2.0.0"),
        work.path(),
    )
    .unwrap();
    assert_eq!(version_of(&new).unwrap(), "koine 2.0.0 (0123456789ab)");
    assert!(
        !work
            .path()
            .join(format!("koine-v2.0.0-{TARGET}/README.md"))
            .exists(),
        "only the binary"
    );

    let other = tempfile::tempdir().unwrap();
    let e = unpack(&pack("koine 1.9.0", "koine"), v("2.0.0"), other.path())
        .unwrap_err()
        .to_string();
    assert!(e.contains("nothing was changed"), "{e}");
    let empty = tempfile::tempdir().unwrap();
    assert!(unpack(&pack("koine 2.0.0", "not-koine"), v("2.0.0"), empty.path()).is_err());
}

#[test]
fn a_folder_it_cannot_write_is_refused() {
    let e = writable(Path::new("/nonexistent-koine-dir"))
        .unwrap_err()
        .to_string();
    assert!(e.contains("cannot write in /nonexistent-koine-dir"), "{e}");
    assert!(writable(&std::env::temp_dir()).is_ok());
}

fn card(id: &str, host: &str, version: &str, online: bool) -> AgentCard {
    AgentCard {
        id: AgentId::parse(id).unwrap(),
        alias: None,
        namespace: koine_protocol::Namespace::parse("team").unwrap(),
        kind: AgentKind::Codex,
        host: host.into(),
        cwd: "/w".into(),
        description: String::new(),
        online,
        since: chrono::DateTime::UNIX_EPOCH,
        version: version.into(),
        public_key: None,
        wake: false,
        group_modes: false,
        norms: false,
        for_user: false,
        prompts: false,
        approvals: Vec::new(),
        launcher: None,
        quota: None,
        os: None,
        arch: None,
        last_failure: None,
        quota_pause: None,
        watches: Vec::new(),
    }
}

#[test]
fn lists_this_hosts_processes_on_another_version() {
    let cards = [
        card("a-codex", "box", "0.33.0", true),
        card("b-codex", "box", "0.34.0", true),
        card("c-codex", "other", "0.33.0", true),
        card("d-codex", "box", "0.33.0", false),
        card("e-codex", "box", "", true),
        card("f-codex", "box", "0.34.0 (0123456789ab)", true),
    ];
    assert_eq!(
        still_old(&cards, "box", v("0.34.0")),
        [
            "a-codex (codex, 0.33.0)",
            "e-codex (codex, unknown version)"
        ]
    );
}

#[test]
fn hooks_are_refreshed_only_where_koine_already_has_some_and_only_koines() {
    use crate::cli::clients::refresh_hooks;
    let home = tempfile::tempdir().unwrap();
    let codex = home.path().join(".codex");
    assert!(refresh_hooks(home.path(), &codex).unwrap().is_empty());
    assert!(
        !home.path().join(".gemini").exists() && !codex.exists(),
        "nothing created where nothing was configured"
    );

    let agy = home.path().join(".gemini/config/hooks.json");
    std::fs::create_dir_all(agy.parent().unwrap()).unwrap();
    let mine = serde_json::json!({ "PreToolUse": [ { "matcher": "Bash", "hooks": [ { "type": "command", "command": "my-own-check", "timeout": 5 } ] } ] });
    std::fs::write(&agy, serde_json::json!({
        "user-hook": mine,
        "koine-approvals": { "PreToolUse": [ { "matcher": ".*", "hooks": [ { "type": "command", "command": "koine hook antigravity", "timeout": 10 } ] } ] },
    }).to_string()).unwrap();
    std::fs::create_dir_all(&codex).unwrap();
    std::fs::write(codex.join("hooks.json"), serde_json::json!({ "hooks": {
        "PermissionRequest": [ { "matcher": "^Bash$", "hooks": [ { "type": "command", "command": "koine hook codex", "timeout": 10 } ] } ],
        "Stop": [ { "hooks": [ { "type": "command", "command": "their-stop" } ] } ],
    } }).to_string()).unwrap();

    let changed = refresh_hooks(home.path(), &codex).unwrap();
    assert_eq!(changed, [agy.clone(), codex.join("hooks.json")]);
    let agy_now: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&agy).unwrap()).unwrap();
    assert_eq!(agy_now["user-hook"], mine, "not koine's: untouched");
    assert!(
        agy_now["koine-approvals"]["PreToolUse"][0]["hooks"][0]["timeout"]
            .as_u64()
            .unwrap()
            > 10
    );
    assert!(
        agy_now.get("koine-autolisten").is_none(),
        "not installed before: not added"
    );
    let codex_now: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(codex.join("hooks.json")).unwrap()).unwrap();
    assert_eq!(
        codex_now["hooks"]["Stop"][0]["hooks"][0]["command"],
        "their-stop"
    );
    assert_eq!(
        codex_now["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
        "koine hook codex"
    );
    for never in [
        ".codex/config.toml",
        ".gemini/settings.json",
        ".gemini/config/mcp_config.json",
        ".gemini/antigravity-cli/settings.json",
    ] {
        assert!(
            !home.path().join(never).exists(),
            "{never}: permissions and configuration are never written"
        );
    }
    assert!(
        refresh_hooks(home.path(), &codex).unwrap().is_empty(),
        "a second run changes nothing"
    );
}
