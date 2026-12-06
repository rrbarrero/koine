//! `koine statusline`: reads a client's statusLine JSON from stdin, writes the
//! filtered quota snapshot to `<state>/quota/<client>.json` (silently ignoring
//! any error), and transparently chains any existing user statusLine command.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use chrono::{DateTime, Utc};
use koine_protocol::AgentQuota;

use super::antigravity;
use super::file::write_quota_if_changed;
use super::{default_state_dir, quota_file};
use crate::adapters::secrets::check_private;
use crate::config::{StatuslineArgs, StatuslineClient};

/// Maximum stdin size parsed for quota extraction (256 KiB). Larger payloads
/// are still forwarded intact to any chained command.
const MAX_PARSE_BYTES: usize = 256 * 1024;

/// Runs `koine statusline` against real process stdio. Returns the exit code
/// to use (`0` unless a chained command returned a different status).
pub fn run(args: &StatuslineArgs) -> i32 {
    let state_dir = args.state_dir.clone().or_else(default_state_dir);
    let chain = resolve_chain(args.chain.as_deref(), args.chain_file.as_deref());
    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    run_with_io(
        args.client,
        state_dir.as_deref(),
        chain.as_deref(),
        args.quiet,
        &mut stdin,
        &mut stdout,
        Utc::now(),
    )
}

fn resolve_chain(chain: Option<&str>, chain_file: Option<&Path>) -> Option<String> {
    if let Some(cmd) = chain.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(cmd.to_owned());
    }
    let path = chain_file?;
    // Refuse world-readable or symlinked chain files so another user cannot inject commands.
    if path.symlink_metadata().ok()?.file_type().is_symlink() {
        return None;
    }
    check_private(path).ok()?;
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

/// Core implementation accepting injected `stdin`, `stdout` and clock for unit tests.
pub fn run_with_io(
    client: StatuslineClient,
    state_dir: Option<&Path>,
    chain: Option<&str>,
    quiet: bool,
    stdin: &mut dyn Read,
    stdout: &mut dyn Write,
    now: DateTime<Utc>,
) -> i32 {
    let mut head = Vec::new();
    let _ = stdin
        .take((MAX_PARSE_BYTES + 1) as u64)
        .read_to_end(&mut head);
    let truncated = head.len() > MAX_PARSE_BYTES;

    let captured = if !truncated {
        capture_quota(client, state_dir, &head, now)
    } else {
        None
    };

    if let Some(cmd) = chain {
        return run_chained(cmd, &head, truncated.then_some(stdin));
    }

    // Without a chained command, Antigravity hides its native bottom bar when
    // stdout is empty; render a compact summary from the sanitized quota.
    if !quiet && let Some(line) = captured.as_ref().and_then(format_compact_line) {
        let _ = writeln!(stdout, "{line}");
    }
    0
}

fn capture_quota(
    client: StatuslineClient,
    state_dir: Option<&Path>,
    payload: &[u8],
    now: DateTime<Utc>,
) -> Option<AgentQuota> {
    let (name, quota) = match client {
        StatuslineClient::Antigravity => {
            ("antigravity", antigravity::parse_statusline(payload, now))
        }
    };
    if let (Some(quota), Some(dir)) = (&quota, state_dir) {
        let path = quota_file(dir, name);
        let _ = write_quota_if_changed(&path, quota);
    }
    quota
}

fn format_compact_line(quota: &AgentQuota) -> Option<String> {
    if quota.windows.is_empty() {
        return None;
    }
    let parts: Vec<String> = quota
        .windows
        .iter()
        .map(|w| {
            let name = w.label.as_deref().unwrap_or(&w.id);
            let pct = (w.remaining * 100.0).round() as u32;
            format!("{name} {pct}%")
        })
        .collect();
    Some(parts.join(" · "))
}

fn run_chained(cmd: &str, head: &[u8], rest: Option<&mut dyn Read>) -> i32 {
    let mut command = shell_command(cmd);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let Ok(mut child) = command.spawn() else {
        return 0;
    };
    if let Some(mut child_stdin) = child.stdin.take() {
        let _ = child_stdin.write_all(head);
        if let Some(extra) = rest {
            let _ = io::copy(extra, &mut child_stdin);
        }
    }
    child.wait().ok().and_then(|s| s.code()).unwrap_or(0)
}

#[cfg(unix)]
fn shell_command(cmd: &str) -> Command {
    let mut c = Command::new("/bin/sh");
    c.arg("-c").arg(cmd);
    c
}

#[cfg(windows)]
fn shell_command(cmd: &str) -> Command {
    let mut c = Command::new("cmd");
    c.arg("/C").arg(cmd);
    c
}

/// Path where `koine init` stores a user's wrapped statusLine command for `client`.
pub fn chain_file_path(config_dir: &Path, client: &str) -> PathBuf {
    config_dir.join("statusline").join(format!("{client}.cmd"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::profiles::write_private;
    use crate::adapters::quota::file::read_quota_file;

    fn sample_payload() -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "email": "bob@example.com",
            "cwd": "/work/private-repo",
            "conversation_id": "conv-abc-999",
            "plan_tier": "Google AI Pro",
            "quota": {
                "gemini-5h": {
                    "remaining_fraction": 0.65,
                    "reset_time": "2026-12-06T15:00:00Z",
                    "reset_in_seconds": 16200
                },
                "gemini-weekly": {
                    "remaining_fraction": 1.0,
                    "reset_time": "1970-01-01T00:00:00Z",
                    "reset_in_seconds": 0
                }
            }
        }))
        .unwrap()
    }

    #[test]
    fn captures_sanitized_quota_without_pii_and_never_fails_on_bad_input() {
        let tmp = tempfile::tempdir().unwrap();
        let now: DateTime<Utc> = "2026-12-06T10:30:00Z".parse().unwrap();

        let payload = sample_payload();
        let mut out = Vec::new();
        let code = run_with_io(
            StatuslineClient::Antigravity,
            Some(tmp.path()),
            None,
            false,
            &mut payload.as_slice(),
            &mut out,
            now,
        );
        assert_eq!(code, 0);
        let line = String::from_utf8(out).unwrap();
        assert_eq!(line.trim(), "Gemini 5h 65% · Gemini 7d 100%");

        let path = quota_file(tmp.path(), "antigravity");
        let raw_file = std::fs::read_to_string(&path).unwrap();
        for pii in ["bob@example.com", "private-repo", "conv-abc-999"] {
            assert!(!raw_file.contains(pii), "PII `{pii}` leaked: {raw_file}");
        }
        let parsed = read_quota_file(&path).unwrap().unwrap();
        assert_eq!(parsed.windows.len(), 2);
        assert_eq!(parsed.windows[0].remaining, 0.65);
        assert_eq!(parsed.windows[1].resets_at, None);

        // Quiet mode suppresses stdout while still writing quota.
        let mut quiet_out = Vec::new();
        assert_eq!(
            run_with_io(
                StatuslineClient::Antigravity,
                Some(tmp.path()),
                None,
                true,
                &mut payload.as_slice(),
                &mut quiet_out,
                now,
            ),
            0
        );
        assert!(quiet_out.is_empty());

        // Broken JSON fails silently with exit 0 and empty output.
        let mut bad = &b"{broken"[..];
        let mut bad_out = Vec::new();
        assert_eq!(
            run_with_io(
                StatuslineClient::Antigravity,
                Some(tmp.path()),
                None,
                false,
                &mut bad,
                &mut bad_out,
                now
            ),
            0
        );
        assert!(bad_out.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn chains_existing_command_with_exact_stdin_and_exit_code() {
        let tmp = tempfile::tempdir().unwrap();
        let captured_stdin = tmp.path().join("seen.json");
        let now: DateTime<Utc> = "2026-12-06T10:30:00Z".parse().unwrap();
        let payload = sample_payload();

        let cmd = format!("cat > '{}' && exit 7", captured_stdin.display());
        let chain_file = chain_file_path(tmp.path(), "antigravity");
        write_private(&chain_file, cmd.as_bytes()).unwrap();
        let resolved = resolve_chain(None, Some(&chain_file)).unwrap();

        let mut out = Vec::new();
        let code = run_with_io(
            StatuslineClient::Antigravity,
            Some(tmp.path()),
            Some(&resolved),
            false,
            &mut payload.as_slice(),
            &mut out,
            now,
        );
        assert_eq!(code, 7);
        assert!(
            out.is_empty(),
            "chained mode leaves stdout to the chained command"
        );
        assert_eq!(std::fs::read(&captured_stdin).unwrap(), payload);
        assert!(quota_file(tmp.path(), "antigravity").exists());
    }
}
