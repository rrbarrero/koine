//! Target adapters: one per coding-agent client.

pub mod antigravity;
pub mod claude;
pub mod codex;
pub mod generic;
pub mod opencode;
pub mod opencode_v1;
pub mod opencode_v2;
pub mod zeroclaw;

use std::fmt::Write as _;

use koine_protocol::Envelope;

use crate::app::late;
use crate::ports::{Inbound, PushError, Verification};

/// Plain-text form for clients without a structured channel.
pub fn render(msg: &Inbound) -> String {
    let mut text = message(msg);
    if let Some(late) = late::note(msg, chrono::Utc::now()) {
        let _ = write!(text, "\n\n({late})");
    }
    if let Some(note) = &msg.note {
        let _ = write!(text, "\n\n({note})");
    }
    text
}

fn message(msg: &Inbound) -> String {
    let env = &msg.envelope;
    let mut head = if msg.from_user {
        format!(
            "[koine] Message from the user, written in the koine admin panel or app (from={}, message_id={}",
            env.from, env.id
        )
    } else {
        format!("[koine] Message from {} (message_id={}", env.from, env.id)
    };
    if let Some(parent) = &env.in_reply_to {
        let _ = write!(head, ", in reply to {parent}");
    }
    if env.to.is_none() {
        head.push_str(", broadcast");
    }
    if let Some(group) = &env.group {
        let _ = write!(head, ", to group {group}");
    }
    if msg.verified == Verification::Unverified {
        head.push_str(", UNVERIFIED sender");
    }
    if env.fyi {
        head.push_str(", informative copy");
        return format!(
            "{head}):\n\n{}{}\n\nThis is an informative copy for you to read, not a message to you: \
             do not reply to it.",
            env.text,
            attachment_note(env)
        );
    }
    let group_hint = env.group.as_ref().map_or(String::new(), |g| {
        format!(" To answer the whole group instead, use `broadcast` with group={g}.")
    });
    let unseen = if msg.from_user {
        " From there the user does not see this session."
    } else {
        ""
    };
    format!(
        "{head}):\n\n{}{}\n\nIf a response is needed, use the koine `reply` tool with this message_id.{unseen}{group_hint}",
        env.text,
        attachment_note(env)
    )
}

/// Note appended to delivered messages that carry files: what they are and
/// how to download them, with the key needed once the message is gone.
pub fn attachment_note(env: &Envelope) -> String {
    if env.attachments.is_empty() {
        return String::new();
    }
    let mut note = String::from("\n\nAttachments:\n");
    for a in &env.attachments {
        let _ = writeln!(
            note,
            "- {} ({} bytes, sha256 {}, key `{}`)",
            a.name, a.size, a.sha256, a.key
        );
    }
    let _ = write!(
        note,
        "Download with fetch_attachment(message_id=\"{}\", name=\"<name>\"), or with \
         fetch_attachment(key=\"<key>\", sha256=\"<sha256>\") if this message is no longer available.",
        env.id
    );
    note
}

/// Maps a failed HTTP push to how the inbox should treat it: 408 and 429
/// are worth retrying; 413 is this message's fault; other 4xx mean the
/// destination is broken; 5xx is transient.
pub fn http_failure(what: &str, status: u16, detail: &str) -> PushError {
    let msg = format!("{what} push failed: HTTP {status} {}", detail.trim());
    match status {
        408 | 429 => PushError::Transient(msg),
        413 => PushError::Rejected(msg),
        400..=499 => PushError::Permanent(msg),
        _ => PushError::Transient(msg),
    }
}

/// Trimmed, non-empty string value of `key` in a tool call's `_meta`.
pub fn meta_str(meta: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<String> {
    meta.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// A target adapter with the extra handles some clients need.
pub struct Built {
    /// The adapter.
    pub target: std::sync::Arc<dyn crate::ports::TargetAdapter>,
    /// Slot for the MCP peer (Claude).
    pub claude_peer: Option<claude::PeerSlot>,
}

/// Builds the adapter selected by `args` for agent `agent` (`<ns>:<id>`)
/// working in `cwd`.
pub fn build(args: &crate::config::BridgeArgs, agent: &str, cwd: &str) -> anyhow::Result<Built> {
    use std::sync::Arc;

    use crate::config::Target;

    let plain = |target: Arc<dyn crate::ports::TargetAdapter>| Built {
        target,
        claude_peer: None,
    };
    // Where an OpenCode v2 agent's bound session survives a restart.
    let session_memory = || {
        crate::adapters::quota::default_state_dir()
            .map(|dir| opencode_v2::SessionMemory::new(&dir, agent, cwd))
    };
    let http = || {
        let tls = crate::adapters::tls::client_config(None)?;
        crate::adapters::tls::http_client(&tls, std::time::Duration::from_secs(30))
    };
    Ok(match args.target {
        Target::Claude => {
            let claude = claude::ClaudeTarget::new();
            let peer = claude.peer_slot();
            Built {
                claude_peer: Some(peer),
                ..plain(Arc::new(claude))
            }
        }
        Target::Codex => plain(Arc::new(codex::CodexTarget::new(
            args.codex_bin.clone(),
            codex::codex_home(),
            cwd.to_owned(),
        ))),
        Target::Opencode => match (&args.opencode_service_file, &args.opencode_url) {
            (Some(file), _) => plain(Arc::new(
                opencode_v2::OpencodeV2Target::new(http()?, file.clone(), cwd.to_owned())
                    .with_memory(session_memory()),
            )),
            (None, Some(url)) => plain(Arc::new(opencode_v1::OpencodeV1Target::new(
                http()?,
                url,
                cwd.to_owned(),
            ))),
            (None, None) => plain(Arc::new(
                opencode::OpencodeAutoTarget::new(
                    http()?,
                    opencode::service_path(
                        std::env::var_os("XDG_STATE_HOME")
                            .as_deref()
                            .map(std::path::Path::new),
                        std::env::var_os("HOME")
                            .as_deref()
                            .map(std::path::Path::new),
                    ),
                    opencode::DEFAULT_OPENCODE_URL,
                    cwd.to_owned(),
                )
                .with_memory(session_memory()),
            )),
        },
        Target::Antigravity => plain(Arc::new(antigravity::AntigravityTarget)),
        Target::Generic => plain(Arc::new(generic::GenericTarget)),
        Target::Zeroclaw => plain(Arc::new(zeroclaw::ZeroclawTarget)),
    })
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use koine_protocol::{AgentId, AttachmentKey, FileName, MessageId, Namespace, Sha256};

    use super::*;
    use crate::testing::inbound;

    #[tokio::test]
    async fn explicit_opencode_overrides_build_the_requested_adapter() {
        use crate::config::{Cli, Command};
        use crate::testing::mock_http;

        let (url, requests) = mock_http(vec![204, 200]).await;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("service.json");
        std::fs::write(
            &file,
            serde_json::json!({"url":url,"password":"secret"}).to_string(),
        )
        .unwrap();
        for (flag, value) in [
            ("--opencode-url", url.as_str()),
            ("--opencode-service-file", file.to_str().unwrap()),
        ] {
            let Command::Bridge(args) =
                Cli::try_parse_from(["koine", "bridge", "--target", "opencode", flag, value])
                    .unwrap()
                    .command
            else {
                unreachable!()
            };
            let target = build(&args, "default:me", "/w").unwrap().target;
            target
                .push(&inbound("m", "alice", None), Some("s"))
                .await
                .unwrap();
        }
        let r = requests.lock().unwrap();
        assert!(r[0].starts_with("POST /session/s/prompt_async "));
        assert!(r[1].starts_with("POST /api/session/s/prompt "));
    }

    #[test]
    fn render_includes_routing_context() {
        let mut msg = inbound("m1", "alice", Some("p1"));
        msg.envelope.to = None;
        msg.verified = Verification::Unverified;
        let text = render(&msg);
        assert!(
            text.contains(
                "from alice (message_id=m1, in reply to p1, broadcast, UNVERIFIED sender)"
            ),
            "{text}"
        );
        assert!(text.contains("\n\nhi\n\n"));
        assert!(!text.contains("Attachments:"));
        assert!(!text.contains("group"));
    }

    #[test]
    fn a_note_of_koine_goes_after_the_message() {
        let mut msg = inbound("m1", "alice", None);
        msg.note = Some("Read this".into());
        assert!(render(&msg).ends_with("\n\n(Read this)"));
        let claude = super::claude::channel_params(&msg);
        assert_eq!(claude["content"], "hi\n\n(Read this)");
    }

    #[test]
    fn render_names_the_group() {
        let mut msg = inbound("m1", "alice", None);
        msg.envelope.group = Some(koine_protocol::GroupName::parse("payments").unwrap());
        let text = render(&msg);
        assert!(
            text.contains("(message_id=m1, to group payments)"),
            "{text}"
        );
        assert!(
            text.contains("use `broadcast` with group=payments."),
            "{text}"
        );
    }

    #[test]
    fn render_tells_not_to_answer_an_informative_copy() {
        let mut msg = inbound("m1", "alice", None);
        msg.envelope.group = Some(koine_protocol::GroupName::parse("payments").unwrap());
        msg.envelope.fyi = true;
        let text = render(&msg);
        assert!(text.contains("informative copy"), "{text}");
        assert!(text.contains("do not reply"), "{text}");
        assert!(!text.contains("use the koine `reply` tool"), "{text}");
    }

    #[test]
    fn render_lists_attachments_and_how_to_fetch_them() {
        let mut msg = inbound("m1", "alice", None);
        let name = FileName::parse("big.bin").unwrap();
        msg.envelope.attachments = vec![koine_protocol::Attachment {
            key: AttachmentKey::new(
                Namespace::default(),
                AgentId::parse("alice").unwrap(),
                MessageId::parse("m1").unwrap(),
                name.clone(),
            ),
            name,
            size: 42,
            sha256: Sha256::parse("a".repeat(64)).unwrap(),
        }];
        let text = render(&msg);
        assert!(text.contains("- big.bin (42 bytes, sha256 aaaa"));
        assert!(text.contains("key `koine/default/alice/m1/big.bin`"));
        assert!(text.contains("fetch_attachment(message_id=\"m1\""));
    }

    #[test]
    fn http_failures_are_classified() {
        assert!(matches!(
            http_failure("x", 429, ""),
            PushError::Transient(_)
        ));
        assert!(matches!(
            http_failure("x", 408, ""),
            PushError::Transient(_)
        ));
        assert!(matches!(http_failure("x", 413, ""), PushError::Rejected(_)));
        assert!(matches!(
            http_failure("x", 404, ""),
            PushError::Permanent(_)
        ));
        assert!(matches!(
            http_failure("x", 503, ""),
            PushError::Transient(_)
        ));
    }
}
