//! Embeds the git commit koine is built from, so `--version` and the
//! agent card say which build is running. Outside a git checkout (or without
//! git) the commit is "unknown".
//!
//! `-dirty` means that a file which goes into the binary differs from the
//! commit: this crate's directory, or the workspace manifest and lockfile.
//! Changes elsewhere in the repo (docs, deploy scripts) do not count.

use std::path::{Path, PathBuf};
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8(out.stdout).ok()?.trim().to_owned())
}

fn main() {
    let crate_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let Some(top) = git(&["rev-parse", "--show-toplevel"]).map(PathBuf::from) else {
        println!("cargo:rerun-if-changed=build.rs");
        println!("cargo:rustc-env=KOINE_COMMIT=unknown");
        return;
    };

    // The inputs that decide `-dirty`. Watching them reruns this script on
    // any edit, staged or not, so the mark never goes stale.
    let mut inputs = vec![crate_dir.clone()];
    for name in ["Cargo.toml", "Cargo.lock"] {
        let path = top.join(name);
        if path.exists() && !path.starts_with(&crate_dir) {
            inputs.push(path);
        }
    }
    for path in &inputs {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    // And HEAD moving (checkout, commit, pull) changes the commit itself.
    for dir in [
        git(&["rev-parse", "--absolute-git-dir"]),
        git(&["rev-parse", "--path-format=absolute", "--git-common-dir"]),
    ]
    .into_iter()
    .flatten()
    {
        for name in ["HEAD", "index", "packed-refs", "refs"] {
            let path = Path::new(&dir).join(name);
            if path.exists() {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }

    let commit = match git(&["rev-parse", "--short=12", "HEAD"]) {
        Some(sha) if !sha.is_empty() => {
            let mut args = vec![
                "status".to_owned(),
                "--porcelain".to_owned(),
                "--untracked-files=normal".to_owned(),
                "--".to_owned(),
            ];
            args.extend(inputs.iter().map(|p| p.display().to_string()));
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let dirty = git(&args).is_some_and(|s| !s.is_empty());
            if dirty { format!("{sha}-dirty") } else { sha }
        }
        _ => "unknown".to_owned(),
    };
    println!("cargo:rustc-env=KOINE_COMMIT={commit}");
}
