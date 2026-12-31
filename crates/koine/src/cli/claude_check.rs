//! Whether the hook for Claude Code's prompts will do anything here. By
//! design it says nothing when koine is missing or old, so whoever installs it
//! is told: which koine it finds, and the open sessions whose koine does not
//! take prompts yet.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

use crate::adapters::processes::{self, Named};

/// What `koine` in the PATH is, for the hook.
#[derive(Debug, PartialEq, Eq)]
enum Found {
    Nothing,
    /// It knows the hook.
    Good(PathBuf, String),
    /// It does not: older, or broken.
    Bad(PathBuf, String),
}

fn run(koine: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new(koine)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn runs_here(file: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(file).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    file.is_file()
}

fn found(path: Option<&OsStr>) -> Found {
    let mut dirs = path.into_iter().flat_map(std::env::split_paths);
    let Some(koine) = dirs.find_map(|d| Some(d.join("koine")).filter(|f| runs_here(f))) else {
        return Found::Nothing;
    };
    let version = run(&koine, &["--version"])
        .and_then(|v| v.split_whitespace().nth(1).map(str::to_owned))
        .unwrap_or_else(|| "(it does not say its version)".into());
    // Asked to the program itself: it is what counts.
    if run(&koine, &["hook", "claude", "--help"]).is_some() {
        Found::Good(koine, version)
    } else {
        Found::Bad(koine, version)
    }
}

/// Says which koine the hook will run, and what to do if it would do nothing.
pub fn tell_koine(out: &mut dyn Write) -> std::io::Result<()> {
    let this =
        std::env::current_exe().map_or_else(|_| "this one".into(), |p| p.display().to_string());
    match found(std::env::var_os("PATH").as_deref()) {
        Found::Good(koine, version) => {
            writeln!(out, "The hook will run {} {version}.", koine.display())
        }
        Found::Bad(koine, version) => writeln!(
            out,
            "WARNING: the hook will run {} {version}, which does not know it, and would do \
             nothing, in silence. Update that one, or put the folder of {this} before it in the PATH \
             that Claude Code starts with.",
            koine.display()
        ),
        Found::Nothing => writeln!(
            out,
            "WARNING: there is no `koine` in the PATH, so the hook would do nothing, in silence. \
             Put the folder of {this} in the PATH that Claude Code starts with."
        ),
    }
}

/// The Claude Code processes with a koine that takes no prompts, and the
/// program it is.
fn without_prompts(
    all: &[Named],
    is_session: impl Fn(u32) -> bool,
    takes_prompts: impl Fn(u32) -> bool,
) -> BTreeMap<u32, String> {
    all.iter()
        .filter(|p| matches!(p.name.as_str(), "koine" | "agent-bridge"))
        .filter(|p| is_session(p.parent) && !takes_prompts(p.parent))
        .map(|p| (p.parent, p.name.clone()))
        .collect()
}

/// Says which open sessions have a koine that takes no prompts yet.
pub fn tell_sessions(config: &Path, out: &mut dyn Write) -> std::io::Result<()> {
    let file = |pid: u32| config.join(format!("sessions/{pid}.json"));
    let (Some(state), Some(all)) = (
        crate::adapters::quota::default_state_dir(),
        processes::named(),
    ) else {
        return Ok(());
    };
    let old = without_prompts(
        &all,
        |pid| file(pid).is_file(),
        |pid| {
            state
                .join(format!("approvals/claude/{pid}/approvals.sock"))
                .exists()
        },
    );
    if old.is_empty() {
        return Ok(());
    }
    writeln!(
        out,
        "\nThese open sessions have a koine that does not take prompts, most likely an older one. \
         They stay as they are until you reconnect it there (`/mcp`) or start them again:"
    )?;
    for (pid, program) in &old {
        let session = std::fs::read(file(*pid)).ok();
        let session: Value = session
            .and_then(|s| serde_json::from_slice(&s).ok())
            .unwrap_or_default();
        let text = |key: &str| session[key].as_str().unwrap_or("?").to_owned();
        writeln!(
            out,
            "  {} in {} ({program}, process {pid})",
            text("name"),
            text("cwd")
        )?;
    }
    writeln!(
        out,
        "If one is here again after that, its settings name another program: `claude mcp get \
         koine` says which."
    )
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn the_first_koine_in_the_path_is_asked_whether_it_knows_the_hook() {
        let dir = tempfile::tempdir().unwrap();
        let koine = |name: &str, script: &str| {
            let file = dir.path().join(name).join("koine");
            std::fs::create_dir(dir.path().join(name)).unwrap();
            std::fs::write(&file, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            file
        };
        let old = r#"[ "$1" = --version ] && echo "koine 0.28.0 (abc)" && exit; exit 2"#;
        let (old, new) = (
            koine("old", old),
            koine("new", r#"echo "koine 0.36.0 (abc)""#),
        );
        let broken = koine("broken", "kill -9 $$");
        std::fs::create_dir(dir.path().join("empty")).unwrap();
        let of = |names: &[&str]| {
            let dirs = names.iter().map(|n| dir.path().join(n));
            found(Some(&std::env::join_paths(dirs).unwrap()))
        };
        assert_eq!(
            of(&["empty", "new", "old"]),
            Found::Good(new, "0.36.0".into())
        );
        assert_eq!(of(&["old", "new"]), Found::Bad(old, "0.28.0".into()));
        assert!(matches!(of(&["broken"]), Found::Bad(file, _) if file == broken));
        assert_eq!(of(&["empty"]), Found::Nothing);
        assert_eq!(found(None), Found::Nothing);
    }

    #[test]
    fn only_claude_sessions_whose_koine_takes_no_prompts_are_told() {
        let p = |pid, parent, name: &str| Named {
            pid,
            parent,
            name: name.into(),
        };
        let all = [
            p(10, 1, "claude"),
            p(11, 10, "koine"),
            p(20, 1, "claude"),
            p(21, 20, "agent-bridge"),
            p(22, 20, "node"),
            p(30, 1, "claude"),
            p(31, 30, "node"),
            p(40, 1, "agy"),
            p(41, 40, "koine"),
        ];
        let old = without_prompts(&all, |pid| pid < 40, |pid| pid == 10);
        assert_eq!(old, BTreeMap::from([(20, "agent-bridge".to_owned())]));
    }
}
