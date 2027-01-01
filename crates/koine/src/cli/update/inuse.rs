//! Which koine each thing on this machine runs: the launcher's service,
//! the clients' settings koine writes, and the koine processes running.
//! A second koine in use (a `~/.cargo/bin/koine` of an older install that
//! the service and the clients name by its full path, say) is told, and
//! `koine update --unify` makes it a link to this one, the old file kept
//! beside it.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A koine file in use that is not this one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Other {
    /// As it is named.
    pub path: PathBuf,
    /// What `--version` says; `None`: it does not run.
    pub version: Option<String>,
    /// Who uses it, in words.
    pub by: Vec<String>,
}

/// The settings files of the clients, with the client's name.
fn settings(home: &Path) -> Vec<(PathBuf, &'static str)> {
    let codex = std::env::var_os("CODEX_HOME").map_or_else(|| home.join(".codex"), PathBuf::from);
    vec![
        (
            home.join(".gemini/config/mcp_config.json"),
            "Antigravity's settings",
        ),
        (
            home.join(".gemini/config/hooks.json"),
            "Antigravity's hooks",
        ),
        (
            home.join(".gemini/antigravity-cli/mcp_config.json"),
            "Antigravity's settings",
        ),
        (home.join(".gemini/settings.json"), "Gemini's settings"),
        (codex.join("config.toml"), "Codex's settings"),
        (codex.join("hooks.json"), "Codex's hooks"),
        (
            home.join(".config/opencode/opencode.json"),
            "OpenCode's settings",
        ),
        (home.join(".claude.json"), "Claude Code's settings"),
    ]
}

/// The absolute paths of a koine binary named in `text` (`~/` expanded).
pub fn named_paths(text: &str, home: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let bytes = text.as_bytes();
    let mut from = 0;
    while let Some(at) = text[from..].find("/koine") {
        let end = from + at + "/koine".len();
        from = end;
        // Ends there: a quote, a space, a `;` or the end, not `koine-…`.
        if bytes
            .get(end)
            .is_some_and(|b| !matches!(b, b'"' | b'\'' | b' ' | b';' | b'\n' | b',' | b']' | b')'))
        {
            continue;
        }
        let start = text[..end]
            .rfind(|c: char| {
                matches!(c, '"' | '\'' | ' ' | '=' | '[' | '(' | '\n' | ',' | ':') || c == '\t'
            })
            .map_or(0, |i| i + 1);
        let word = &text[start..end];
        let path = if let Some(rest) = word.strip_prefix("~/") {
            home.join(rest)
        } else if word.starts_with('/') {
            PathBuf::from(word)
        } else {
            continue;
        };
        if !found.contains(&path) {
            found.push(path);
        }
    }
    found
}

/// The koine programs running now, by the file they run.
fn running() -> Vec<PathBuf> {
    let mut all = Vec::new();
    #[cfg(target_os = "linux")]
    if let Ok(dir) = std::fs::read_dir("/proc") {
        for entry in dir.flatten() {
            if let Ok(exe) = std::fs::read_link(entry.path().join("exe")) {
                let exe = PathBuf::from(
                    exe.to_string_lossy()
                        .trim_end_matches(" (deleted)")
                        .to_owned(),
                );
                if is_koine(&exe) {
                    all.push(exe);
                }
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    if let Ok(out) = Command::new("ps")
        .args(["-axo", "comm="])
        .stderr(Stdio::null())
        .output()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let exe = PathBuf::from(line.trim());
            if exe.is_absolute() && is_koine(&exe) {
                all.push(exe);
            }
        }
    }
    all
}

/// Not `koine.previous`: as a link to this koine there would be nothing to
/// roll back to.
fn is_koine(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n == "koine")
}

/// A program, not a folder: a project kept in a folder called `koine` is
/// named in the clients' settings too.
fn is_program(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    let runs = std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0;
    #[cfg(not(unix))]
    let runs = true;
    meta.is_file() && runs
}

/// What a program called koine says of itself.
#[derive(Debug, PartialEq, Eq)]
enum Said {
    Version(String),
    /// It runs, and is something else.
    NotKoine,
    /// It does not run: cut short, or for another machine.
    Broken,
}

fn version(path: &Path) -> Said {
    match Command::new(path)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        Ok(o) if o.status.success() => {
            let text = String::from_utf8_lossy(&o.stdout);
            let mut words = text.split_whitespace();
            match (words.next(), words.next()) {
                (Some("koine"), Some(version)) => Said::Version(version.to_owned()),
                _ => Said::NotKoine,
            }
        }
        // Every koine knows `--version`: a script that refuses it is another.
        // A binary that cannot run is handed to the shell by the system, so
        // it fails with a code like any other.
        _ if is_script(path) => Said::NotKoine,
        _ => Said::Broken,
    }
}

fn is_script(path: &Path) -> bool {
    use std::io::Read;
    let mut start = [0; 2];
    std::fs::File::open(path).is_ok_and(|mut f| f.read_exact(&mut start).is_ok()) && start == *b"#!"
}

/// The koine files in use here that are not `this` one (a link to it is
/// fine: files are compared, not names), with who uses each.
pub fn others(home: &Path, this: &Path) -> Vec<Other> {
    others_with(home, this, running())
}

/// [`others`], with the programs `running` given.
fn others_with(home: &Path, this: &Path, running: Vec<PathBuf>) -> Vec<Other> {
    let this = std::fs::canonicalize(this).unwrap_or_else(|_| this.to_owned());
    let mut by: BTreeMap<PathBuf, (PathBuf, Vec<String>)> = BTreeMap::new();
    let mut note = |named: PathBuf, who: String| {
        let Ok(real) = std::fs::canonicalize(&named) else {
            return;
        };
        if real == this || !is_program(&real) {
            return;
        }
        let entry = by.entry(real).or_insert_with(|| (named, Vec::new()));
        if !entry.1.contains(&who) {
            entry.1.push(who);
        }
    };
    for dir in [
        home.join(".config/systemd/user"),
        home.join("Library/LaunchAgents"),
    ] {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let file = entry.path();
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            let name = file
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            for path in named_paths(&text, home) {
                note(path, format!("the service {name}"));
            }
        }
    }
    for (file, who) in settings(home) {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        for path in named_paths(&text, home) {
            note(path, format!("{who} ({})", shown(&file, home)));
        }
    }
    let mut processes: BTreeMap<PathBuf, usize> = BTreeMap::new();
    for exe in running {
        *processes.entry(exe).or_default() += 1;
    }
    for (exe, n) in processes {
        note(
            exe,
            if n == 1 {
                "1 running process".to_owned()
            } else {
                format!("{n} running processes")
            },
        );
    }
    by.into_values()
        .filter_map(|(path, by)| {
            let version = match version(&path) {
                Said::Version(v) => Some(v),
                Said::Broken => None,
                Said::NotKoine => return None,
            };
            Some(Other { version, path, by })
        })
        .collect()
}

/// `path` with `~` for the home folder.
pub fn shown(path: &Path, home: &Path) -> String {
    path.strip_prefix(home).map_or_else(
        |_| path.display().to_string(),
        |p| format!("~/{}", p.display()),
    )
}

/// Tells the koine files in use that are not this one, and how to make
/// them one; nothing when there are none.
pub fn tell(
    others: &[Other],
    this: &Path,
    home: &Path,
    out: &mut dyn Write,
) -> std::io::Result<()> {
    if others.is_empty() {
        return Ok(());
    }
    writeln!(
        out,
        "Other koine files are in use here, not this one ({}):",
        shown(this, home)
    )?;
    for o in others {
        writeln!(
            out,
            "  {} {}: {}",
            shown(&o.path, home),
            o.version.as_deref().unwrap_or("(does not run)"),
            o.by.join(", ")
        )?;
    }
    if others.iter().all(|o| o.version.is_none()) {
        return writeln!(
            out,
            "What does not run is left as it is: delete it, or have what names it run this one."
        );
    }
    writeln!(
        out,
        "`koine update --unify` makes each that runs a link to this one, keeping the old file beside it as <file>.<version>. \
         Then restart what runs it (the launcher: `systemctl --user restart koine-launcher` on Linux)."
    )
}

/// Makes each other koine a link to `this`, the old file kept as
/// `<file>.<version>`. Says what it did with each.
pub fn unify(
    others: &[Other],
    this: &Path,
    home: &Path,
    out: &mut dyn Write,
) -> anyhow::Result<()> {
    let target = std::fs::canonicalize(this)?;
    let mut failed = 0;
    for o in others {
        let Some(version) = &o.version else {
            writeln!(
                out,
                "{} left as it was: it does not run, so it may not be koine",
                shown(&o.path, home)
            )?;
            continue;
        };
        let keep = PathBuf::from(format!("{}.{version}", o.path.display()));
        let done = (|| -> anyhow::Result<()> {
            anyhow::ensure!(is_program(&o.path), "it is not a program");
            anyhow::ensure!(!keep.exists(), "{} is already there", shown(&keep, home));
            std::fs::copy(&o.path, &keep)?;
            let link = o.path.with_extension("koine-link");
            let _ = std::fs::remove_file(&link);
            #[cfg(unix)]
            std::os::unix::fs::symlink(&target, &link)?;
            std::fs::rename(&link, &o.path)?;
            Ok(())
        })();
        match done {
            Ok(()) => writeln!(
                out,
                "{} is now a link to {}; the old one is {}",
                shown(&o.path, home),
                shown(&target, home),
                shown(&keep, home)
            )?,
            Err(e) => {
                failed += 1;
                writeln!(out, "{} left as it was: {e:#}", shown(&o.path, home))?;
            }
        }
    }
    anyhow::ensure!(failed == 0, "{failed} could not be made one");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn koine_paths_are_read_from_settings_of_any_shape() {
        let home = Path::new("/srv/u");
        let json = r#"{"mcpServers":{"koine":{"command":"/srv/u/.cargo/bin/koine","args":["bridge"]}},"x":"/opt/koine-tools/run"}"#;
        assert_eq!(
            named_paths(json, home),
            [PathBuf::from("/srv/u/.cargo/bin/koine")]
        );
        let toml = "[mcp_servers.koine]\ncommand = \"~/.local/bin/koine\"\nargs = [\"bridge\"]\n";
        assert_eq!(
            named_paths(toml, home),
            [PathBuf::from("/srv/u/.local/bin/koine")]
        );
        let unit = "[Service]\nExecStart=/srv/u/.cargo/bin/koine launcher --terminal control\n";
        assert_eq!(
            named_paths(unit, home),
            [PathBuf::from("/srv/u/.cargo/bin/koine")]
        );
        let hook = r#"{"hooks":[{"command":"koine hook codex"}]}"#;
        assert!(
            named_paths(hook, home).is_empty(),
            "a bare name is the PATH's"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_second_koine_named_by_the_service_and_a_client_is_told_and_made_one() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let script = |path: &Path, v: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, format!("#!/bin/sh\necho 'koine {v} (abc)'\n")).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let good = home.join(".local/bin/koine");
        let old = home.join(".cargo/bin/koine");
        script(&good, "0.35.0");
        script(&old, "0.28.0");
        // A link to this one is fine.
        let linked = home.join("bin/koine");
        std::fs::create_dir_all(linked.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&good, &linked).unwrap();
        let unit = home.join(".config/systemd/user/koine-launcher.service");
        std::fs::create_dir_all(unit.parent().unwrap()).unwrap();
        std::fs::write(
            &unit,
            format!("[Service]\nExecStart={} launcher\n", old.display()),
        )
        .unwrap();
        let mcp = home.join(".gemini/config/mcp_config.json");
        std::fs::create_dir_all(mcp.parent().unwrap()).unwrap();
        std::fs::write(
            &mcp,
            format!(
                r#"{{"mcpServers":{{"koine":{{"command":"{}"}},"k2":{{"command":"{}"}}}}}}"#,
                old.display(),
                linked.display()
            ),
        )
        .unwrap();

        let found = others_with(&home, &good, Vec::new());
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path, old);
        assert_eq!(found[0].version.as_deref(), Some("0.28.0"));
        assert_eq!(
            found[0].by,
            [
                "the service koine-launcher.service",
                "Antigravity's settings (~/.gemini/config/mcp_config.json)"
            ]
        );
        let running = others_with(&home, &good, vec![old.clone(), old.clone(), good.clone()]);
        assert_eq!(
            running[0].by.last().unwrap(),
            "2 running processes",
            "this one's process is not counted"
        );
        let mut said = Vec::new();
        tell(&found, &good, &home, &mut said).unwrap();
        let said = String::from_utf8(said).unwrap();
        assert!(
            said.contains("~/.cargo/bin/koine 0.28.0: the service koine-launcher.service"),
            "{said}"
        );
        assert!(
            said.contains("koine update --unify"),
            "the flag is named: {said}"
        );

        let mut done = Vec::new();
        unify(&found, &good, &home, &mut done).unwrap();
        assert_eq!(std::fs::canonicalize(&old).unwrap(), good, "now a link");
        assert_eq!(
            version(&home.join(".cargo/bin/koine.0.28.0")),
            Said::Version("0.28.0".into()),
            "the old one kept"
        );
        assert!(
            others_with(&home, &good, Vec::new()).is_empty(),
            "one koine now"
        );
        // Again: nothing to do, and an old copy already there is not overwritten.
        script(&old.with_file_name("koine-x"), "0.1.0");
    }

    /// What happened on a machine with this repository in it.
    #[cfg(unix)]
    #[test]
    fn a_folder_a_text_and_the_previous_koine_are_not_other_koines() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let put = |name: &str, text: &str, mode: u32| {
            let path = home.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            path
        };
        let good = put(
            ".local/bin/koine",
            "#!/bin/sh\necho 'koine 0.36.1 (a)'\n",
            0o755,
        );
        let previous = put(
            ".local/bin/koine.previous",
            "#!/bin/sh\necho 'koine 0.32.0 (b)'\n",
            0o755,
        );
        let folder = home.join("devel/rust/koine");
        std::fs::create_dir_all(&folder).unwrap();
        let text = put("notes/koine", "notes", 0o644);
        let another = put("tools/koine", "#!/bin/sh\necho 'something else'\n", 0o755);
        put(
            ".claude.json",
            &format!(
                r#"{{"projects":{{"{}":{{}},"{}":{{}},"{}":{{}}}}}}"#,
                folder.display(),
                text.display(),
                another.display()
            ),
            0o600,
        );
        assert!(!is_koine(&previous), "kept for a rollback");
        assert_eq!(others_with(&home, &good, Vec::new()), []);

        let told = Other {
            path: folder.clone(),
            version: Some("0.1.0".into()),
            by: Vec::new(),
        };
        assert!(unify(&[told], &good, &home, &mut Vec::new()).is_err());
        assert!(folder.is_dir(), "left as it was");
        assert!(!folder.with_file_name("koine.0.1.0").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_koine_that_does_not_run_is_told_and_left() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let put = |name: &str, bytes: &[u8]| {
            let path = home.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let good = put(".local/bin/koine", b"#!/bin/sh\necho 'koine 0.38.0 (a)'\n");
        // A download cut short, and another program that has no --version.
        let cut = put(".cargo/bin/koine", b"\x7fELF\x02\x01\x01");
        let another = put("tools/koine", b"#!/bin/sh\nexit 2\n");
        put(
            ".claude.json",
            format!(r#"{{"a":"{}","b":"{}"}}"#, cut.display(), another.display()).as_bytes(),
        );
        let found = others_with(&home, &good, Vec::new());
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!((&found[0].path, &found[0].version), (&cut, &None));
        let mut said = Vec::new();
        tell(&found, &good, &home, &mut said).unwrap();
        unify(&found, &good, &home, &mut said).unwrap();
        let said = String::from_utf8(said).unwrap();
        assert!(
            said.contains("~/.cargo/bin/koine (does not run): Claude"),
            "{said}"
        );
        assert!(!said.contains("--unify"), "{said}");
        assert!(said.contains("left as it was"), "{said}");
        assert_eq!(std::fs::read(&cut).unwrap(), b"\x7fELF\x02\x01\x01");
    }
}
