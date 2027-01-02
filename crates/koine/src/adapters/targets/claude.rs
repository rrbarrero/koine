//! Claude Code: pushes each message as a `notifications/claude/channel`
//! notification and keeps a copy for `inbox`, because the server cannot tell
//! whether channels are enabled in the session.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use koine_protocol::AgentKind;
use rmcp::model::{CustomNotification, ServerNotification};
use rmcp::service::{Peer, RoleServer};
use serde_json::json;

use super::attachment_note;
use crate::app::late;
use crate::ports::{Delivered, Inbound, PushError, TargetAdapter, ToolSet, Verification};

/// Slot filled with the MCP peer once the handshake is done.
pub type PeerSlot = Arc<OnceLock<Peer<RoleServer>>>;

/// Claude Code target.
#[derive(Default)]
pub struct ClaudeTarget {
    peer: PeerSlot,
}

impl ClaudeTarget {
    /// Target with an empty peer slot.
    pub fn new() -> Self {
        Self::default()
    }

    /// Slot to fill with the MCP peer after the handshake.
    pub fn peer_slot(&self) -> PeerSlot {
        self.peer.clone()
    }
}

/// Parameters of the channel notification for `msg`.
pub fn channel_params(msg: &Inbound) -> serde_json::Value {
    let env = &msg.envelope;
    let mut meta = json!({ "from": env.from, "message_id": env.id });
    if let Some(parent) = &env.in_reply_to {
        meta["in_reply_to"] = json!(parent);
    }
    if env.to.is_none() {
        meta["broadcast"] = json!("true");
    }
    if let Some(group) = &env.group {
        meta["group"] = json!(group);
    }
    if msg.verified == Verification::Unverified {
        meta["unverified"] = json!("true");
    }
    if msg.from_user {
        meta["from_user"] = json!("true");
    }
    let mut content = format!("{}{}", env.text, attachment_note(env));
    if env.fyi {
        meta["fyi"] = json!("true");
        content.push_str(
            "\n\n(Informative copy for you to read, not a message to you: do not reply to it.)",
        );
    } else if msg.from_user {
        content.push_str(
            "\n\n(Written in the koine panel or app, from where the user does not see this session: if \
             it needs an answer, send it with reply.)",
        );
    }
    if let Some(late) = late::note(msg, chrono::Utc::now()) {
        content.push_str(&format!("\n\n({late})"));
    }
    if let Some(note) = &msg.note {
        content.push_str(&format!("\n\n({note})"));
    }
    json!({ "content": content, "meta": meta })
}

#[async_trait]
impl TargetAdapter for ClaudeTarget {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn supports_direct_push(&self) -> bool {
        true
    }

    fn keeps_inbox_copy(&self) -> bool {
        true
    }

    fn uses_wait_command(&self) -> bool {
        true
    }

    fn exposes_tools(&self) -> ToolSet {
        ToolSet::default()
    }

    async fn push(&self, msg: &Inbound, _session: Option<&str>) -> Result<Delivered, PushError> {
        let peer = self
            .peer
            .get()
            .ok_or_else(|| PushError::Transient("MCP session not initialized yet".into()))?;
        peer.send_notification(ServerNotification::CustomNotification(
            CustomNotification::new("notifications/claude/channel", Some(channel_params(msg))),
        ))
        .await
        .map_err(|e| PushError::Transient(format!("channel notification failed: {e}")))?;
        Ok(Delivered::default())
    }

    fn instructions(&self) -> &'static str {
        "Incoming messages arrive as <channel source=\"koine\" from=\"...\" message_id=\"...\">. \
         Answer with reply(message_id, text). If channels are disabled (org policy or missing \
         --dangerously-load-development-channels flag) nothing is shown: call inbox to read messages."
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::inbound;

    #[test]
    fn channel_meta_carries_routing() {
        let mut msg = inbound("m1", "alice", Some("p0"));
        msg.envelope.to = None;
        let params = channel_params(&msg);
        assert_eq!(params["meta"]["from"], "alice");
        assert_eq!(params["meta"]["message_id"], "m1");
        assert_eq!(params["meta"]["in_reply_to"], "p0");
        assert_eq!(params["meta"]["broadcast"], "true");
        assert!(params["meta"].get("unverified").is_none());
        assert_eq!(params["content"], "hi");
    }

    #[test]
    fn an_informative_copy_is_marked() {
        let mut msg = inbound("m1", "alice", None);
        msg.envelope.fyi = true;
        let params = channel_params(&msg);
        assert_eq!(params["meta"]["fyi"], "true");
        assert!(params["content"].as_str().unwrap().contains("do not reply"));
    }

    #[test]
    fn a_message_from_the_user_says_where_the_answer_goes() {
        let mut msg = inbound("m1", "operator", None);
        msg.from_user = true;
        let content = |msg: &Inbound| channel_params(msg)["content"].as_str().unwrap().to_owned();
        assert!(content(&msg).starts_with("hi\n\n(Written in the koine panel or app"));
        msg.envelope.fyi = true;
        assert!(!content(&msg).contains("send it with reply"));
    }

    #[tokio::test]
    async fn push_before_handshake_is_transient() {
        let t = ClaudeTarget::new();
        let err = t.push(&inbound("m1", "a", None), None).await.unwrap_err();
        assert!(matches!(err, PushError::Transient(_)));
        assert!(t.keeps_inbox_copy() && t.supports_direct_push());
    }
}
