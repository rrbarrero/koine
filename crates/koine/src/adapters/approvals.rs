//! Antigravity's private hook socket and the bridge's signed approval client.

use std::fs::{File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use chrono::{DateTime, Utc};
use koine_protocol::approval::{
    ApprovalDecision, ApprovalManagement, ApprovalMessage, ApprovalRequest, MAX_CWD,
    MAX_IDENTIFIER, MAX_SUMMARY, MAX_WAIT_SECONDS, SignedApproval,
};
use koine_protocol::{AgentId, MessageId, OPERATOR_ID, SigningKey};
use serde::{Deserialize, Serialize};
use sha2::Digest;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Mutex, Semaphore};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Instant, sleep, timeout};

use super::secrets::Secret;
use crate::ports::BusPort;

const SOCKET: &str = "approvals.sock";
const MAX_HOOK_BYTES: u64 = 1024 * 1024;
const MAX_SOCKET_BYTES: u64 = 64 * 1024;
const LOCAL_IO_TIMEOUT: Duration = Duration::from_secs(2);
const MANAGEMENT_TTL: Duration = Duration::from_secs(5);
const DECISION_INTERVAL: Duration = Duration::from_secs(1);
const MAX_WAITING: usize = 32;

/// Commands, edits and input to running commands: in the Antigravity IDE
/// and App (`write_to_file`, `replace_file_content`…) and in the CLI
/// (`write_file`, `edit_file`).
const DEFAULT_TOOLS: &[&str] = &[
    "run_command",
    "write_file",
    "edit_file",
    "write_to_file",
    "replace_file_content",
    "multi_replace_file_content",
    "sed_file",
    "notebook_edit",
    "notebook_execution",
    "send_command_input",
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HookInput {
    hook_event_name: String,
    conversation_id: String,
    cwd: String,
    tool_call: ToolCall,
}

#[derive(Deserialize)]
struct ToolCall {
    name: String,
    args: serde_json::Value,
}

#[derive(Debug, Serialize, Deserialize)]
struct LocalRequest {
    tool: String,
    conversation: String,
    summary: String,
    truncated: bool,
    cwd: String,
    wait_seconds: u64,
}

/// Koine's own MCP tools: reviewing them would block the session on
/// itself (the decision travels through the same bridge).
const OWN_TOOLS_PREFIX: &str = "mcp_koine_";

/// Whether `tool` goes to the panel: the default tools, the `tools` given,
/// or every tool with `*`; never Koine's own tools or an `exclude`d one.
fn reviews(tools: &[String], exclude: &[String], tool: &str) -> bool {
    if tool.starts_with(OWN_TOOLS_PREFIX) || exclude.iter().any(|t| t == tool) {
        return false;
    }
    if tools.is_empty() {
        DEFAULT_TOOLS.contains(&tool)
    } else {
        tools.iter().any(|t| t == "*" || t == tool)
    }
}

/// The approval directory of the project at `root`: one per project, with a
/// short name so the socket path stays within the Unix limit.
pub fn project_dir(state_dir: &Path, root: &Path) -> PathBuf {
    let hash = sha2::Sha256::digest(root.as_os_str().as_encoded_bytes());
    state_dir.join("approvals").join(&hex::encode(hash)[..16])
}

/// Creates `dir` (and missing parents) with mode 0700.
pub fn create_dir(dir: &Path) -> anyhow::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("creating {}", dir.display()))?;
    std::fs::set_permissions(dir, Permissions::from_mode(0o700))?;
    Ok(())
}

impl LocalRequest {
    fn from_hook(
        input: HookInput,
        tools: &[String],
        exclude: &[String],
        wait_seconds: u64,
    ) -> Option<Self> {
        let tool = input.tool_call.name;
        if input.hook_event_name != "PreToolUse" || !reviews(tools, exclude, &tool) {
            return None;
        }
        let args = &input.tool_call.args;
        let cwd = args
            .get("Cwd")
            .and_then(|v| v.as_str())
            .unwrap_or(&input.cwd);
        // Keep the command or paths for review without sending the contents
        // of a file edit by default.
        let details = if tool == "run_command" {
            args.get("CommandLine")
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        } else {
            let paths = [
                "TargetFile",
                "FilePath",
                "NotebookPath",
                "Path",
                "TargetFiles",
                "file_path",
                "path",
            ];
            let paths = paths
                .iter()
                .filter_map(|k| args.get(k).map(|v| (*k, v)))
                .collect::<std::collections::BTreeMap<_, _>>();
            (!paths.is_empty()).then(|| serde_json::to_string(&paths).expect("JSON paths"))
        }
        .unwrap_or_else(|| args.to_string());
        let truncated = details.len() > MAX_SUMMARY || cwd.len() > MAX_CWD;
        let req = Self {
            tool,
            conversation: input.conversation_id,
            summary: details[..details.floor_char_boundary(MAX_SUMMARY)].to_owned(),
            truncated,
            cwd: cwd[..cwd.floor_char_boundary(MAX_CWD)].to_owned(),
            wait_seconds,
        };
        req.valid().then_some(req)
    }

    fn valid(&self) -> bool {
        !self.tool.is_empty()
            && self.tool.len() <= MAX_IDENTIFIER
            && !self.conversation.is_empty()
            && self.conversation.len() <= MAX_IDENTIFIER
            && self.summary.len() <= MAX_SUMMARY
            && self.cwd.len() <= MAX_CWD
            && (1..=MAX_WAIT_SECONDS).contains(&self.wait_seconds)
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
enum HookDecision {
    AutoApprove,
    Deny { reason: String },
}

/// Reads one PreToolUse payload. Silence delegates to Antigravity's policy.
/// Without `state_dir`, the socket is the one of the project the payload's
/// `cwd` belongs to, so one global hook serves every project.
pub async fn hook(
    state_dir: Option<&Path>,
    tools: &[String],
    exclude: &[String],
    wait_seconds: u64,
) {
    let input = {
        let stdin = io::stdin().lock().take(MAX_HOOK_BYTES);
        HookInput::deserialize(&mut serde_json::Deserializer::from_reader(stdin)).ok()
    };
    let Some(input) = input else { return };
    let dir = match state_dir {
        Some(dir) => dir.to_owned(),
        None => {
            let Some(state) = crate::adapters::quota::default_state_dir() else {
                return;
            };
            let Ok(root) = crate::adapters::profiles::project_root(Path::new(&input.cwd)) else {
                return;
            };
            project_dir(&state, &root)
        }
    };
    if let Some(req) = LocalRequest::from_hook(input, tools, exclude, wait_seconds)
        && let Some(decision) = ask_socket(&dir, req).await
    {
        let _ = serde_json::to_writer(io::stdout().lock(), &decision);
        let _ = io::stdout().write_all(b"\n");
    }
}

async fn ask_socket(state_dir: &Path, req: LocalRequest) -> Option<HookDecision> {
    let socket = state_dir.join(SOCKET);
    let response = async {
        check_directory(state_dir)?;
        let info = std::fs::symlink_metadata(&socket)?;
        if !info.file_type().is_socket() || info.permissions().mode() & 0o777 != 0o600 {
            bail!("approval socket is not private");
        }
        let mut stream = UnixStream::connect(&socket).await?;
        stream.write_all(&serde_json::to_vec(&req)?).await?;
        stream.shutdown().await?;
        let mut bytes = Vec::new();
        stream
            .take(MAX_SOCKET_BYTES + 1)
            .read_to_end(&mut bytes)
            .await?;
        if bytes.is_empty() || bytes.len() as u64 > MAX_SOCKET_BYTES {
            return Ok(None);
        }
        Ok::<_, anyhow::Error>(serde_json::from_slice(&bytes).ok())
    };
    timeout(Duration::from_secs(req.wait_seconds), response)
        .await
        .ok()?
        .ok()?
}

fn check_directory(dir: &Path) -> anyhow::Result<()> {
    let info = std::fs::symlink_metadata(dir).context("open approval state directory")?;
    if !info.is_dir() || info.permissions().mode() & 0o777 != 0o700 {
        bail!("approval state directory must have mode 0700");
    }
    Ok(())
}

struct LocalSocket {
    listener: UnixListener,
    path: PathBuf,
    _lease: File,
}

impl LocalSocket {
    fn bind(dir: &Path) -> anyhow::Result<Self> {
        check_directory(dir)?;
        let lease = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(dir.join("approvals.lock"))?;
        // A bridge restarted quickly may find the old one still exiting.
        let mut tries = 0;
        while let Err(e) = lease.try_lock() {
            tries += 1;
            if tries >= 25 {
                return Err(
                    anyhow::Error::new(e).context("another bridge owns the approval socket")
                );
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let path = dir.join(SOCKET);
        match std::fs::symlink_metadata(&path) {
            Ok(info) if info.file_type().is_socket() => std::fs::remove_file(&path)?,
            Ok(_) => bail!("approval socket path already exists and is not a socket"),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let socket = Self {
            listener: UnixListener::bind(&path)?,
            path,
            _lease: lease,
        };
        std::fs::set_permissions(&socket.path, Permissions::from_mode(0o600))?;
        Ok(socket)
    }
}

impl Drop for LocalSocket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Approval client using the same enrolled bridge's credentials.
pub struct ApprovalBridge {
    http: reqwest::Client,
    api: reqwest::Url,
    token: Secret,
    signer: SigningKey,
    bus: Arc<dyn BusPort>,
    management: Mutex<Option<(Instant, ApprovalManagement)>>,
}

/// Keeps the private approval socket alive for the lifetime of the bridge.
pub struct ApprovalServer(JoinHandle<()>);

impl Drop for ApprovalServer {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl ApprovalBridge {
    /// Starts serving Antigravity hooks.
    pub fn start(
        http: reqwest::Client,
        api: &str,
        token: Secret,
        signer: SigningKey,
        bus: Arc<dyn BusPort>,
        state_dir: &Path,
    ) -> anyhow::Result<ApprovalServer> {
        let api = reqwest::Url::parse(api)?;
        if api.cannot_be_a_base() {
            bail!("invalid approval API URL");
        }
        let socket = LocalSocket::bind(state_dir)?;
        let bridge = Arc::new(Self {
            http,
            api,
            token,
            signer,
            bus,
            management: Mutex::new(None),
        });
        Ok(ApprovalServer(tokio::spawn(bridge.run(socket))))
    }

    fn request(&self, method: reqwest::Method, segment: Option<&str>) -> reqwest::RequestBuilder {
        let mut url = self.api.clone();
        let mut path = url.path_segments_mut().expect("checked API URL");
        path.pop_if_empty().extend(["api", "v1", "approvals"]);
        if let Some(segment) = segment {
            path.push(segment);
        }
        drop(path);
        self.http
            .request(method, url)
            .bearer_auth(self.token.expose())
    }

    async fn run(self: Arc<Self>, socket: LocalSocket) {
        let mut tasks = JoinSet::new();
        let capacity = Arc::new(Semaphore::new(MAX_WAITING));
        loop {
            tokio::select! {
                accepted = socket.listener.accept() => match accepted {
                    Ok((stream, _)) => {
                        if let Ok(permit) = capacity.clone().try_acquire_owned() {
                            let client = self.clone();
                            tasks.spawn(async move {
                                let _permit = permit;
                                client.handle(stream).await;
                            });
                        }
                    }
                    Err(e) => {
                        tracing::warn!("approval socket stopped: {e}");
                        break;
                    }
                },
                _ = tasks.join_next(), if !tasks.is_empty() => {},
            }
        }
    }

    async fn manages(&self, conversation: &str) -> anyhow::Result<bool> {
        // Keep the lock across refresh so simultaneous hooks share one GET.
        let mut cache = self.management.lock().await;
        if let Some((fetched, policy)) = cache.as_ref()
            && fetched.elapsed() < MANAGEMENT_TTL
        {
            return Ok(policy.manages(conversation));
        }
        let policy: ApprovalManagement = self
            .request(reqwest::Method::GET, Some("management"))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let managed = policy.manages(conversation);
        *cache = Some((Instant::now(), policy));
        Ok(managed)
    }

    async fn handle(&self, mut stream: UnixStream) {
        let mut bytes = Vec::new();
        let mut limited = (&mut stream).take(MAX_SOCKET_BYTES + 1);
        let read = limited.read_to_end(&mut bytes);
        if !matches!(timeout(LOCAL_IO_TIMEOUT, read).await, Ok(Ok(_)))
            || bytes.len() as u64 > MAX_SOCKET_BYTES
        {
            return;
        }
        let Ok(request) = serde_json::from_slice::<LocalRequest>(&bytes) else {
            return;
        };
        if !request.valid() || request.truncated {
            return;
        }
        let wait = Duration::from_secs(request.wait_seconds);
        let expires_at = Utc::now() + chrono::Duration::seconds(request.wait_seconds as i64);
        let result = timeout(wait, self.review(request, expires_at)).await;
        match result {
            Ok(Ok(Some(answer))) => {
                if let Ok(bytes) = serde_json::to_vec(&answer) {
                    let _ = timeout(LOCAL_IO_TIMEOUT, stream.write_all(&bytes)).await;
                }
            }
            Ok(Err(e)) => tracing::debug!("remote tool approval unavailable: {e}"),
            _ => {}
        }
    }

    async fn review(
        &self,
        request: LocalRequest,
        expires_at: DateTime<Utc>,
    ) -> anyhow::Result<Option<HookDecision>> {
        if !self.manages(&request.conversation).await? {
            return Ok(None);
        }
        let operator = AgentId::parse(OPERATOR_ID).expect("reserved operator id");
        let Some(key) = self
            .bus
            .sender_card(&operator, LOCAL_IO_TIMEOUT)
            .await
            .and_then(|c| c.public_key)
        else {
            return Ok(None);
        };
        let id = MessageId::parse(uuid::Uuid::new_v4().simple().to_string())?;
        let agent = self.bus.identity().clone();
        let message = SignedApproval::new(
            ApprovalMessage::Request(ApprovalRequest {
                id: id.clone(),
                agent: agent.clone(),
                conversation: request.conversation,
                tool: request.tool,
                summary: request.summary,
                truncated: request.truncated,
                cwd: request.cwd,
                expires_at,
            }),
            &self.signer,
        );
        let response = self
            .request(reqwest::Method::POST, None)
            .json(&message)
            .send()
            .await?;
        if response.error_for_status()?.status() != reqwest::StatusCode::ACCEPTED {
            return Ok(None);
        }
        loop {
            let response = self
                .request(reqwest::Method::GET, Some(id.as_str()))
                .send()
                .await?
                .error_for_status()?;
            if response.status() == reqwest::StatusCode::NO_CONTENT {
                sleep(DECISION_INTERVAL).await;
                continue;
            }
            let signed: SignedApproval = response.json().await?;
            signed.verify(&key)?;
            let ApprovalMessage::Decision(ApprovalDecision {
                id: reviewed,
                agent: recipient,
                approved,
                reason,
            }) = signed.message
            else {
                bail!("expected a signed tool approval decision")
            };
            if reviewed != id || recipient != agent {
                bail!("operator decision does not match the waiting request");
            }
            return Ok(Some(if approved {
                HookDecision::AutoApprove
            } else {
                HookDecision::Deny {
                    reason: reason.unwrap_or_else(|| "Denied by the Koine operator".into()),
                }
            }));
        }
    }
}

#[cfg(test)]
mod tests;
