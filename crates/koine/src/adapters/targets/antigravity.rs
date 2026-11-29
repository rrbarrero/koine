//! Antigravity (CLI, App, IDE): no push; the agent keeps a background
//! `wait_message` call armed and is woken when it returns.

use async_trait::async_trait;
use koine_protocol::AgentKind;
use serde_json::{Map, Value};

use super::meta_str;
use crate::ports::{Delivered, Inbound, PushError, TargetAdapter, ToolSet};

/// `_meta` key carrying the Antigravity conversation id.
pub const CONVERSATION_META: &str = "antigravity.google/conversation_id";

/// Antigravity target.
#[derive(Debug, Default, Clone, Copy)]
pub struct AntigravityTarget;

#[async_trait]
impl TargetAdapter for AntigravityTarget {
    fn kind(&self) -> AgentKind {
        AgentKind::Antigravity
    }

    fn supports_direct_push(&self) -> bool {
        false
    }

    fn exposes_tools(&self) -> ToolSet {
        ToolSet {
            wait_message: true,
            ..ToolSet::default()
        }
    }

    fn caller_session(&self, meta: &Map<String, Value>, _hint: Option<&str>) -> Option<String> {
        meta_str(meta, CONVERSATION_META)
    }

    async fn push(&self, _msg: &Inbound, _session: Option<&str>) -> Result<Delivered, PushError> {
        Err(PushError::Permanent(
            "target has no direct push; use wait_message or inbox".into(),
        ))
    }

    fn instructions(&self) -> &'static str {
        "Incoming messages arrive through a background `wait_message` task (configured with \
         `background: \"always\"` and `timeoutSeconds: -1` in mcp_config.json). Call `wait_message` \
         once with no timeout to start listening in the background, then continue your work or \
         finish your turn: Antigravity wakes you when a message arrives. After handling received \
         messages (and calling `reply` if needed), call `wait_message` again to keep listening. \
         Do not sleep or poll `inbox` in a loop. Without background mode, use `wait_reply` after \
         `send` or check `inbox`."
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn reads_the_conversation_id() {
        let t = AntigravityTarget;
        let mut meta = Map::new();
        meta.insert(CONVERSATION_META.into(), json!(" conv-1 "));
        assert_eq!(t.caller_session(&meta, None).as_deref(), Some("conv-1"));
        meta.insert(CONVERSATION_META.into(), json!("  "));
        assert!(t.caller_session(&meta, None).is_none());
        assert!(t.caller_session(&Map::new(), Some("hint")).is_none());
    }
}
