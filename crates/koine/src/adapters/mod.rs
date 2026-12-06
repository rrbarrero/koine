//! Adapters: MCP (inbound), the bus, attachments and the coding-agent
//! clients (outbound).

#[cfg(unix)]
pub mod approvals;
pub mod blob_http;
pub mod blob_s3;
pub mod machine;
pub mod mcp;
pub mod mqtt;
pub mod profiles;
pub mod quota;
pub mod secrets;
pub mod targets;
pub mod tls;
pub mod tmux;
pub mod wake;
