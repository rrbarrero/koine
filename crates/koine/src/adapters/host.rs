//! The name of this machine.

use std::path::Path;
use std::process::Command;

/// Where Linux keeps the name; no other system has it.
const KERNEL_NAME: &str = "/proc/sys/kernel/hostname";

/// Short name of this machine: what `hostname -s` says or, on a system
/// without that command (SteamOS), what the kernel does.
pub fn hostname() -> String {
    let mut command = Command::new("hostname");
    command.arg("-s");
    detect(command, Path::new(KERNEL_NAME))
}

fn detect(mut command: Command, kernel_name: &Path) -> String {
    let said = command
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .and_then(|name| filled(&name));
    said.or_else(|| {
        let name = std::fs::read_to_string(kernel_name).ok()?;
        filled(name.trim().split('.').next()?)
    })
    .unwrap_or_else(|| "unknown".into())
}

fn filled(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn missing() -> Command {
        Command::new("/nonexistent/hostname")
    }

    fn sh(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    /// The name with `command` and a kernel that says `kernel`.
    fn name(command: Command, kernel: &str) -> String {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hostname");
        std::fs::write(&file, kernel).unwrap();
        detect(command, &file)
    }

    #[test]
    fn what_the_command_says_comes_first() {
        assert_eq!(name(sh("echo mac"), "other\n"), "mac");
    }

    #[test]
    fn without_the_command_the_kernel_says_it() {
        assert_eq!(name(missing(), "steamdeck\n"), "steamdeck");
        assert_eq!(name(sh("echo '  '"), "steamdeck\n"), "steamdeck");
    }

    #[test]
    fn a_command_that_fails_is_not_believed() {
        assert_eq!(name(sh("echo usage; exit 1"), "steamdeck\n"), "steamdeck");
    }

    #[test]
    fn the_kernels_name_loses_its_domain() {
        assert_eq!(name(missing(), "deck.lan.example.com\n"), "deck");
    }

    #[test]
    fn with_nothing_to_go_by_it_is_unknown() {
        for blank in ["", " \n", ".example.com\n"] {
            assert_eq!(name(missing(), blank), "unknown", "{blank:?}");
        }
        let nowhere = Path::new("/nonexistent/kernel/hostname");
        assert_eq!(detect(missing(), nowhere), "unknown");
    }
}
