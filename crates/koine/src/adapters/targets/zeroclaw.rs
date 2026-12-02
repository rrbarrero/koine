//! Preserves ZeroClaw's card kind while using the generic pull bridge.

use async_trait::async_trait;
use koine_protocol::AgentKind;

use super::generic::GenericTarget;
use crate::ports::{Delivered, Inbound, PushError, TargetAdapter, ToolSet};

/// HTTP preset for a pull client with a configured wake command.
pub struct ZeroclawTarget;

#[async_trait]
impl TargetAdapter for ZeroclawTarget {
    fn kind(&self) -> AgentKind {
        AgentKind::Zeroclaw
    }

    fn supports_direct_push(&self) -> bool {
        false
    }

    fn supports_http_listen(&self) -> bool {
        true
    }

    fn exposes_tools(&self) -> ToolSet {
        GenericTarget.exposes_tools()
    }

    async fn push(&self, msg: &Inbound, session: Option<&str>) -> Result<Delivered, PushError> {
        GenericTarget.push(msg, session).await
    }

    fn instructions(&self) -> &'static str {
        GenericTarget.instructions()
    }
}
