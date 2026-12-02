//! Executes the configured wake command without a shell.

use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, bail};
use async_trait::async_trait;
use koine_protocol::MessageId;
use tokio::process::Command;

use crate::ports::WakeTrigger;

const MESSAGE_ID: &str = "{message_id}";
const TIMEOUT: Duration = Duration::from_secs(30);

/// An executable and its arguments, with one whole argument reserved for the ID.
pub struct CommandTrigger {
    argv: Vec<String>,
}

impl CommandTrigger {
    /// Parses `--on-wake` as a JSON argv array.
    pub fn parse(json: &str) -> anyhow::Result<Self> {
        let argv: Vec<String> =
            serde_json::from_str(json).context("--on-wake expects a JSON argv array")?;
        let Some((program, args)) = argv.split_first() else {
            bail!("--on-wake needs an executable and a {MESSAGE_ID} argument");
        };
        if program.trim().is_empty()
            || program.contains(MESSAGE_ID)
            || args.iter().filter(|arg| arg.as_str() == MESSAGE_ID).count() != 1
            || args
                .iter()
                .any(|arg| arg.contains(MESSAGE_ID) && arg != MESSAGE_ID)
            || argv.iter().any(|arg| arg.contains('\0'))
        {
            bail!("--on-wake needs one standalone {MESSAGE_ID} argument after the executable");
        }
        Ok(Self { argv })
    }
}

#[async_trait]
impl WakeTrigger for CommandTrigger {
    async fn dispatch(&self, id: &MessageId) -> anyhow::Result<()> {
        let mut command = Command::new(&self.argv[0]);
        command
            .args(
                self.argv[1..]
                    .iter()
                    .map(|arg| if arg == MESSAGE_ID { id.as_str() } else { arg }),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = command
            .spawn()
            .context("could not start --on-wake command")?;
        let status = match tokio::time::timeout(TIMEOUT, child.wait()).await {
            Ok(status) => status.context("could not wait for --on-wake command")?,
            Err(_) => {
                let _ = child.kill().await;
                bail!("--on-wake command timed out");
            }
        };
        if !status.success() {
            bail!("--on-wake command exited with {status}");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_a_shell_string_or_partial_placeholder() {
        for arg in [
            r#""wake {message_id}""#,
            r#"["wake","--id={message_id}"]"#,
            r#"["wake"]"#,
            r#"["wake","{message_id}","{message_id}"]"#,
        ] {
            assert!(CommandTrigger::parse(arg).is_err(), "{arg}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn invokes_the_executable_with_only_the_id() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("test wake");
        std::fs::write(
            &script,
            "#!/bin/sh\n[ \"$#\" -eq 1 ] || exit 1\nprintf '%s' \"$1\" > \"$0.result\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        let argv = serde_json::json!([script, MESSAGE_ID]).to_string();
        let command = CommandTrigger::parse(&argv).unwrap();
        command
            .dispatch(&MessageId::parse("one-signed-id").unwrap())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("test wake.result")).unwrap(),
            "one-signed-id"
        );
    }
}
