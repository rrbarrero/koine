//! Reads Antigravity's native `settings.json` policy so `koine hook antigravity`
//! answers `allow` for tool calls Antigravity already handles locally (`allow`,
//! `deny`, or an explicit auto-proceed sandbox/edit mode).
//!
//! `allow` delegates back to Antigravity's own policy engine; this module never
//! emits `auto_approve` or `deny` decisions on its own.

use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use koine_protocol::confirmation::{self, Why};
use serde::Deserialize;

use super::HookInput;

const MAX_SETTINGS_BYTES: u64 = 256 * 1024;
const GLOBAL_SETTINGS_REL: &str = ".gemini/antigravity-cli/settings.json";
const WORKSPACE_SETTINGS_REL: &str = ".agents/settings.json";

const READ_TOOLS: &[&str] = &[
    "read_file",
    "view_file",
    "view_file_outline",
    "view_code_item",
];

const WRITE_TOOLS: &[&str] = &[
    "write_file",
    "edit_file",
    "write_to_file",
    "replace_file_content",
    "multi_replace_file_content",
    "sed_file",
    "notebook_edit",
];

const PATH_ARG_KEYS: &[&str] = &[
    "TargetFile",
    "FilePath",
    "NotebookPath",
    "Path",
    "AbsolutePath",
    "file_path",
    "path",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LocalDecision {
    /// Antigravity handles this call locally (`allow`, `deny`, or an explicit
    /// auto-proceed mode). The hook answers `allow`.
    DeferToAntigravity,
    /// Antigravity would prompt the user (`ask`, or no matching local allow).
    /// Forward to the Koine panel when remote management is enabled.
    AskPanel,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSettings {
    #[serde(default)]
    permissions: RawPermissions,
    #[serde(default)]
    tool_permission: Option<String>,
    #[serde(default)]
    agent_mode: Option<String>,
    #[serde(default)]
    enable_terminal_sandbox: Option<bool>,
    #[serde(default)]
    sandbox: Option<serde_json::Value>,
    #[serde(default, alias = "sandbox_override")]
    sandbox_override: Option<serde_json::Value>,
    #[serde(default, alias = "secure_mode_enabled")]
    secure_mode_enabled: Option<bool>,
    #[serde(default)]
    trusted_workspaces: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
struct RawPermissions {
    #[serde(default)]
    allow: Vec<String>,
    #[serde(default)]
    ask: Vec<String>,
    #[serde(default)]
    deny: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ToolPermission {
    ProceedInSandbox,
    AlwaysProceed,
    Auto,
    RequestReview,
    Strict,
    #[default]
    Unknown,
}

impl ToolPermission {
    fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "proceed-in-sandbox" => Self::ProceedInSandbox,
            "always-proceed" => Self::AlwaysProceed,
            "auto" => Self::Auto,
            "request-review" => Self::RequestReview,
            "strict" => Self::Strict,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum AgentMode {
    Auto,
    AcceptEdits,
    #[default]
    Other,
}

impl AgentMode {
    fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Self::Auto,
            "accept-edits" => Self::AcceptEdits,
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Rule {
    Command {
        raw: String,
        tokens: Vec<String>,
        allow_prefix: bool,
    },
    /// Unevaluable `command(...)` in `deny` (e.g. `command(*)`, `command(regex:...)`):
    /// defer `run_command` to Antigravity so the panel never bypasses a native deny.
    AnyCommand,
    Mcp {
        tool_name: String,
    },
    /// Unevaluable `mcp(...)` in `deny` (e.g. `mcp(*)`, `mcp(server/*)`).
    AnyMcp,
    ReadFile(String),
    /// Unevaluable `read_file(...)` in `deny` (e.g. `read_file(*)`, `read_file(/)`, globs).
    AnyReadFile,
    WriteFile(String),
    /// Unevaluable `write_file(...)` in `deny` (e.g. `write_file(*)`, `write_file(/)`, globs).
    AnyWriteFile,
}

#[derive(Debug, Default)]
pub(super) struct AntigravityPolicy {
    deny: Vec<Rule>,
    ask: Vec<Rule>,
    allow: Vec<Rule>,
    tool_permission: ToolPermission,
    agent_mode: AgentMode,
    sandbox_enabled: bool,
    secure_mode: bool,
    home: Option<PathBuf>,
}

pub(super) fn global_settings_path(home: &Path) -> PathBuf {
    home.join(GLOBAL_SETTINGS_REL)
}

impl AntigravityPolicy {
    pub(super) fn load(
        global_settings: Option<&Path>,
        project_root: Option<&Path>,
        workspace_paths: &[String],
        home: Option<&Path>,
    ) -> Self {
        let global = global_settings.and_then(read_settings).unwrap_or_default();
        let workspace_dir =
            trusted_workspace_dir(&global.trusted_workspaces, project_root, workspace_paths);
        let workspace = workspace_dir
            .as_deref()
            .map(|dir| dir.join(WORKSPACE_SETTINGS_REL))
            .and_then(|path| read_settings(&path));

        let mut policy = Self {
            sandbox_enabled: true,
            home: home.map(Path::to_path_buf),
            ..Self::default()
        };
        policy.apply(&global, false);
        if let Some(ws) = workspace.as_ref() {
            policy.apply(ws, true);
        }
        policy
    }

    fn apply(&mut self, raw: &RawSettings, is_workspace: bool) {
        self.deny.extend(
            raw.permissions
                .deny
                .iter()
                .filter_map(|r| parse_deny_rule(r)),
        );
        self.ask
            .extend(raw.permissions.ask.iter().filter_map(|r| parse_rule(r)));
        self.allow
            .extend(raw.permissions.allow.iter().filter_map(|r| parse_rule(r)));

        if let Some(mode) = raw.tool_permission.as_deref() {
            let parsed = ToolPermission::parse(mode);
            if parsed != ToolPermission::Unknown || !is_workspace {
                self.tool_permission = parsed;
            }
        }
        if let Some(mode) = raw.agent_mode.as_deref() {
            self.agent_mode = AgentMode::parse(mode);
        }
        if let Some(enabled) = parse_sandbox_enabled(raw) {
            self.sandbox_enabled = enabled;
        }
        if let Some(secure) = raw.secure_mode_enabled {
            // A workspace file cannot turn off global secure mode.
            if !is_workspace || secure {
                self.secure_mode = secure;
            }
        }
    }

    pub(super) fn evaluate(&self, input: &HookInput) -> LocalDecision {
        let tool = input.tool_call.name.as_str();
        let args = &input.tool_call.args;
        let cwd = effective_cwd(input);

        // Precedence: deny > ask > allow > effective mode.
        if self.matches_any(&self.deny, tool, args, cwd) {
            return LocalDecision::DeferToAntigravity;
        }
        if self.matches_any(&self.ask, tool, args, cwd) {
            return LocalDecision::AskPanel;
        }
        if self.matches_all_allow(tool, args, cwd) {
            return LocalDecision::DeferToAntigravity;
        }

        if self.secure_mode {
            return LocalDecision::AskPanel;
        }

        if tool == "run_command" {
            let bypass_sandbox = match args.get("BypassSandbox") {
                None => false,
                Some(serde_json::Value::Bool(b)) => *b,
                Some(_) => true,
            };
            if self.mode_auto_approves_command(bypass_sandbox) {
                return LocalDecision::DeferToAntigravity;
            }
        } else if is_write_tool(tool)
            && self.mode_auto_approves_workspace_writes()
            && self.all_targets_in_workspace(args, cwd, &input.workspace_paths)
        {
            return LocalDecision::DeferToAntigravity;
        }

        LocalDecision::AskPanel
    }

    /// Why Antigravity would ask about a call it does not decide alone.
    pub(super) fn why(&self, input: &HookInput) -> Why {
        let tool = input.tool_call.name.as_str();
        let args = &input.tool_call.args;
        let cwd = effective_cwd(input);
        if self.matches_any(&self.ask, tool, args, cwd) {
            return Why::AskRule;
        }
        if tool != "run_command" {
            return Why::NoRule;
        }
        if !matches!(
            args.get("BypassSandbox"),
            None | Some(serde_json::Value::Bool(false))
        ) {
            return Why::OutsideSandbox;
        }
        let command = args.get("CommandLine").and_then(|v| v.as_str());
        let parts = command.map(confirmation::parts).unwrap_or_default();
        let covered = |part: &Vec<String>| {
            let alone = part.join(" ");
            self.allow.iter().any(|r| matches_command_rule(r, &alone))
        };
        if !parts.is_empty() && parts.iter().all(covered) {
            Why::BrokenByForm
        } else {
            Why::NoRule
        }
    }

    fn mode_auto_approves_command(&self, bypass_sandbox: bool) -> bool {
        if bypass_sandbox {
            return self.tool_permission == ToolPermission::AlwaysProceed;
        }
        if !self.sandbox_enabled {
            return self.tool_permission == ToolPermission::AlwaysProceed;
        }
        matches!(
            self.tool_permission,
            ToolPermission::ProceedInSandbox | ToolPermission::AlwaysProceed | ToolPermission::Auto
        ) || (self.tool_permission == ToolPermission::Unknown && self.agent_mode == AgentMode::Auto)
    }

    fn mode_auto_approves_workspace_writes(&self) -> bool {
        matches!(
            self.tool_permission,
            ToolPermission::AlwaysProceed | ToolPermission::Auto
        ) || (matches!(self.agent_mode, AgentMode::Auto | AgentMode::AcceptEdits)
            && !matches!(
                self.tool_permission,
                ToolPermission::RequestReview | ToolPermission::Strict
            ))
    }

    fn matches_any(
        &self,
        rules: &[Rule],
        tool: &str,
        args: &serde_json::Value,
        cwd: &Path,
    ) -> bool {
        if tool == "run_command" {
            if rules.iter().any(|r| matches!(r, Rule::AnyCommand)) {
                return true;
            }
            let Some(cmd) = args.get("CommandLine").and_then(|v| v.as_str()) else {
                return false;
            };
            return rules.iter().any(|r| matches_command_rule(r, cmd));
        }
        if tool.starts_with("mcp_") {
            return rules.iter().any(|r| match r {
                Rule::AnyMcp => true,
                Rule::Mcp { tool_name } => tool_name == tool,
                _ => false,
            });
        }
        if is_read_tool(tool) {
            if rules.iter().any(|r| matches!(r, Rule::AnyReadFile)) {
                return true;
            }
            let Some(targets) = extract_target_paths(args) else {
                return false;
            };
            return targets.iter().any(|target| {
                let Some(target_canon) = canonicalize_target(target, cwd) else {
                    return false;
                };
                rules.iter().any(|r| match r {
                    Rule::ReadFile(pat) => self.path_matches_rule(&target_canon, pat, cwd),
                    _ => false,
                })
            });
        }
        if is_write_tool(tool) {
            if rules.iter().any(|r| matches!(r, Rule::AnyWriteFile)) {
                return true;
            }
            let Some(targets) = extract_target_paths(args) else {
                return false;
            };
            return targets.iter().any(|target| {
                let Some(target_canon) = canonicalize_target(target, cwd) else {
                    return false;
                };
                rules.iter().any(|r| match r {
                    Rule::WriteFile(pat) => self.path_matches_rule(&target_canon, pat, cwd),
                    _ => false,
                })
            });
        }
        false
    }

    fn matches_all_allow(&self, tool: &str, args: &serde_json::Value, cwd: &Path) -> bool {
        if tool == "run_command" {
            let Some(cmd) = args.get("CommandLine").and_then(|v| v.as_str()) else {
                return false;
            };
            return self.allow.iter().any(|r| matches_command_rule(r, cmd));
        }
        if tool.starts_with("mcp_") {
            return self
                .allow
                .iter()
                .any(|r| matches!(r, Rule::Mcp { tool_name } if tool_name == tool));
        }
        if is_read_tool(tool) {
            let Some(targets) = extract_target_paths(args) else {
                return false;
            };
            return targets.iter().all(|target| {
                let Some(target_canon) = canonicalize_target(target, cwd) else {
                    return false;
                };
                self.allow.iter().any(|r| match r {
                    Rule::ReadFile(pat) => self.path_matches_rule(&target_canon, pat, cwd),
                    _ => false,
                })
            });
        }
        if is_write_tool(tool) {
            let Some(targets) = extract_target_paths(args) else {
                return false;
            };
            return targets.iter().all(|target| {
                let Some(target_canon) = canonicalize_target(target, cwd) else {
                    return false;
                };
                self.allow.iter().any(|r| match r {
                    Rule::WriteFile(pat) => self.path_matches_rule(&target_canon, pat, cwd),
                    _ => false,
                })
            });
        }
        false
    }

    fn path_matches_rule(&self, target_canon: &Path, pattern: &str, cwd: &Path) -> bool {
        let Some(rule_canon) = canonicalize_rule_path(pattern, cwd, self.home.as_deref()) else {
            return false;
        };
        if rule_canon == Path::new("/") {
            return false;
        }
        target_canon.starts_with(&rule_canon)
    }

    fn all_targets_in_workspace(
        &self,
        args: &serde_json::Value,
        cwd: &Path,
        workspace_paths: &[String],
    ) -> bool {
        if workspace_paths.is_empty() {
            return false;
        }
        let workspaces: Vec<PathBuf> = workspace_paths
            .iter()
            .filter_map(|p| std::fs::canonicalize(p).ok())
            .filter(|p| p != Path::new("/"))
            .collect();
        if workspaces.is_empty() {
            return false;
        }
        let Some(targets) = extract_target_paths(args) else {
            return false;
        };
        targets.iter().all(|target| {
            let Some(target_canon) = canonicalize_target(target, cwd) else {
                return false;
            };
            workspaces
                .iter()
                .any(|ws| target_canon.starts_with(ws) && !targets_dot_agents(&target_canon, ws))
        })
    }
}

fn read_settings(path: &Path) -> Option<RawSettings> {
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_SETTINGS_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_SETTINGS_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

fn trusted_workspace_dir(
    trusted: &[String],
    project_root: Option<&Path>,
    workspace_paths: &[String],
) -> Option<PathBuf> {
    if trusted.is_empty() {
        return None;
    }
    let trusted_canon: Vec<PathBuf> = trusted
        .iter()
        .filter_map(|p| std::fs::canonicalize(p).ok())
        .collect();
    if trusted_canon.is_empty() {
        return None;
    }
    let candidates = project_root
        .into_iter()
        .chain(workspace_paths.iter().map(Path::new));
    for candidate in candidates {
        if let Ok(canon) = std::fs::canonicalize(candidate)
            && trusted_canon.iter().any(|t| canon.starts_with(t))
        {
            return Some(canon);
        }
    }
    None
}

fn parse_sandbox_enabled(raw: &RawSettings) -> Option<bool> {
    if let Some(value) = raw.sandbox_override.as_ref().and_then(parse_sandbox_value) {
        return Some(value);
    }
    if let Some(enabled) = raw.enable_terminal_sandbox {
        return Some(enabled);
    }
    raw.sandbox.as_ref().and_then(parse_sandbox_value)
}

fn parse_sandbox_value(value: &serde_json::Value) -> Option<bool> {
    match value {
        serde_json::Value::Bool(b) => Some(*b),
        serde_json::Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "on" | "enabled" | "sandbox" => Some(true),
            "false" | "off" | "disabled" | "none" => Some(false),
            _ => None,
        },
        serde_json::Value::Object(map) => map.get("enabled").and_then(|v| v.as_bool()),
        _ => None,
    }
}

fn parse_deny_rule(raw: &str) -> Option<Rule> {
    if let Some(rule) = parse_rule(raw) {
        return Some(rule);
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
        return None;
    }
    let (kind, rest) = trimmed.split_once('(')?;
    let inner = rest.strip_suffix(')')?.trim();
    if inner.is_empty() {
        return None;
    }
    match kind.trim() {
        "command" => Some(Rule::AnyCommand),
        "mcp" => Some(Rule::AnyMcp),
        "read_file" => Some(Rule::AnyReadFile),
        "write_file" => Some(Rule::AnyWriteFile),
        _ => None,
    }
}

fn parse_rule(raw: &str) -> Option<Rule> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
        return None;
    }
    let (kind, rest) = trimmed.split_once('(')?;
    let inner = rest.strip_suffix(')')?.trim();
    if inner.is_empty() {
        return None;
    }
    match kind.trim() {
        "command" => {
            if inner == "*" || inner.starts_with("regex:") {
                return None;
            }
            let tokens: Vec<String> = inner.split_whitespace().map(str::to_owned).collect();
            if tokens.is_empty() {
                return None;
            }
            let allow_prefix = !has_shell_metacharacters(inner);
            Some(Rule::Command {
                raw: inner.to_owned(),
                tokens,
                allow_prefix,
            })
        }
        "mcp" => {
            let (server, tool) = inner.split_once('/')?;
            if server.is_empty()
                || tool.is_empty()
                || tool.contains('/')
                || server.contains('*')
                || tool.contains('*')
                || server.chars().any(char::is_whitespace)
                || tool.chars().any(char::is_whitespace)
            {
                return None;
            }
            Some(Rule::Mcp {
                tool_name: format!("mcp_{server}_{tool}"),
            })
        }
        "read_file" => valid_path_rule(inner).then(|| Rule::ReadFile(inner.to_owned())),
        "write_file" => valid_path_rule(inner).then(|| Rule::WriteFile(inner.to_owned())),
        // `unsandboxed(...)` and any other unrecognized rule are ignored.
        _ => None,
    }
}

fn valid_path_rule(inner: &str) -> bool {
    !inner.is_empty()
        && inner != "*"
        && inner != "/"
        && !inner.contains('*')
        && !inner.contains('?')
}

fn has_shell_metacharacters(cmd: &str) -> bool {
    cmd.chars().any(|c| {
        matches!(
            c,
            ';' | '|' | '&' | '\n' | '\r' | '`' | '$' | '<' | '>' | '{' | '}'
        )
    })
}

fn matches_command_rule(rule: &Rule, command_line: &str) -> bool {
    let Rule::Command {
        raw,
        tokens,
        allow_prefix,
    } = rule
    else {
        return false;
    };
    let cmd = command_line.trim();
    if cmd.is_empty() {
        return false;
    }
    if cmd == raw {
        return true;
    }
    if !*allow_prefix || has_shell_metacharacters(cmd) {
        return false;
    }
    let cmd_tokens: Vec<&str> = cmd.split_whitespace().collect();
    cmd_tokens.len() >= tokens.len()
        && cmd_tokens
            .iter()
            .zip(tokens.iter())
            .all(|(actual, expected)| *actual == expected)
}

fn effective_cwd(input: &HookInput) -> &Path {
    input
        .tool_call
        .args
        .get("Cwd")
        .and_then(|v| v.as_str())
        .map(Path::new)
        .unwrap_or_else(|| Path::new(&input.cwd))
}

fn is_read_tool(tool: &str) -> bool {
    READ_TOOLS.contains(&tool)
}

fn is_write_tool(tool: &str) -> bool {
    WRITE_TOOLS.contains(&tool)
}

fn extract_target_paths(args: &serde_json::Value) -> Option<Vec<&str>> {
    let mut paths = Vec::new();
    for key in PATH_ARG_KEYS {
        if let Some(val) = args.get(*key) {
            let s = val.as_str()?;
            if s.is_empty() {
                return None;
            }
            paths.push(s);
        }
    }
    if let Some(val) = args.get("TargetFiles") {
        let arr = val.as_array()?;
        for item in arr {
            let s = item.as_str()?;
            if s.is_empty() {
                return None;
            }
            paths.push(s);
        }
    }
    (!paths.is_empty()).then_some(paths)
}

fn canonicalize_rule_path(pattern: &str, cwd: &Path, home: Option<&Path>) -> Option<PathBuf> {
    let expanded = if pattern == "~" {
        home?.to_path_buf()
    } else if let Some(rest) = pattern.strip_prefix("~/") {
        home?.join(rest)
    } else {
        let path = Path::new(pattern);
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            cwd.join(path)
        }
    };
    canonicalize_existing_or_new(&expanded)
}

fn canonicalize_target(raw: &str, cwd: &Path) -> Option<PathBuf> {
    let path = Path::new(raw);
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };
    canonicalize_existing_or_new(&abs)
}

/// Resolves symlinks and `..` for both existing paths and not-yet-created files.
/// Fails closed (`None`) on dangling symlinks or `..` inside non-existent segments.
fn canonicalize_existing_or_new(abs: &Path) -> Option<PathBuf> {
    if let Ok(canon) = std::fs::canonicalize(abs) {
        return Some(canon);
    }
    // If the path exists as a dangling symlink, do not guess its target.
    if std::fs::symlink_metadata(abs).is_ok() {
        return None;
    }

    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = abs;
    loop {
        let name = cur.file_name()?.to_os_string();
        let parent = cur.parent()?;
        tail.push(name);
        if let Ok(canon_parent) = std::fs::canonicalize(parent) {
            // Ensure none of the original components after `parent` contained `..`.
            if let Ok(rel) = abs.strip_prefix(parent)
                && rel.components().any(|c| matches!(c, Component::ParentDir))
            {
                return None;
            }
            let mut resolved = canon_parent;
            for part in tail.into_iter().rev() {
                resolved.push(part);
            }
            return Some(resolved);
        }
        // Dangling symlink along the ancestry: fail closed.
        if std::fs::symlink_metadata(parent).is_ok() {
            return None;
        }
        cur = parent;
    }
}

fn targets_dot_agents(target_canon: &Path, workspace_canon: &Path) -> bool {
    target_canon
        .strip_prefix(workspace_canon)
        .ok()
        .and_then(|rel| rel.components().next())
        .is_some_and(|first| matches!(first, Component::Normal(s) if s == ".agents"))
}
