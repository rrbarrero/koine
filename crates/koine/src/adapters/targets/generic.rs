//! Any MCP client without push: the agent pulls with `wait_reply`,
//! `wait_message` and `inbox`.

use async_trait::async_trait;
use koine_protocol::AgentKind;

use crate::ports::{Delivered, Inbound, PushError, TargetAdapter, ToolSet};

/// Generic target.
#[derive(Debug, Default, Clone, Copy)]
pub struct GenericTarget;

#[async_trait]
impl TargetAdapter for GenericTarget {
    fn kind(&self) -> AgentKind {
        AgentKind::Generic
    }

    fn supports_direct_push(&self) -> bool {
        false
    }

    fn supports_http_listen(&self) -> bool {
        true
    }

    fn uses_wait_command(&self) -> bool {
        true
    }

    fn exposes_tools(&self) -> ToolSet {
        ToolSet {
            wait_message: true,
            ..ToolSet::default()
        }
    }

    async fn push(&self, _msg: &Inbound, _session: Option<&str>) -> Result<Delivered, PushError> {
        Err(PushError::Permanent(
            "target has no direct push; use wait_message or inbox".into(),
        ))
    }

    fn instructions(&self) -> &'static str {
        "Incoming messages are not pushed. After send, use wait_reply for a quick response; \
         a timed-out request can be checked later with inbox. Use wait_message to block until \
         the next message arrives."
    }
}
