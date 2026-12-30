//! Adapters: MCP (inbound), the bus, attachments and the coding-agent
//! clients (outbound).

pub mod alias_file;
pub mod approval_client;
#[cfg(unix)]
pub mod approvals;
pub mod blob_http;
pub mod blob_s3;
pub mod git;
pub mod host;
pub mod logs;
pub mod machine;
pub mod mcp;
pub mod mqtt;
pub mod opencode_approvals;
pub mod opencode_conversations;
#[cfg(unix)]
pub mod own_pane;
#[cfg(unix)]
pub mod processes;
pub mod profiles;
pub mod quota;
pub mod quota_reserve;
pub mod role_file;
pub mod secrets;
pub mod targets;
pub mod tasks_http;
pub mod telemetry_http;
pub mod tls;
pub mod tmux;
pub mod unread_file;
pub mod wait_presence;
pub mod waiting_http;
pub mod wake;
