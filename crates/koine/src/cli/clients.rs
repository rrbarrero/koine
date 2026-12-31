//! Client configuration: the snippet `koine init`
//! prints for each client and, for clients configured by a file, writing it
//! (`--write-config`). The admin panel shows the same snippets
//! (`crates/koined/web/app.js`, `clientConfig`).

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde_json::{Value, json};

use crate::adapters::profiles::write_private;
use crate::config::Target;

pub mod opencode;

/// MCP server name used in every client.
pub const SERVER: &str = "koine";

/// Loopback port of the shared HTTP bridge for ZeroClaw.
pub const ZEROCLAW_PORT: u16 = 18765;

/// Tools Antigravity loads eagerly (`wait_message` runs in background).
const ANTIGRAVITY_TOOLS: [&str; 9] = [
    "list_agents",
    "list_groups",
    "send",
    "reply",
    "broadcast",
    "inbox",
    "wait_reply",
    "fetch_attachment",
    "session_status",
];

/// Hook that reminds Antigravity to start listening on its first turn.
const ANTIGRAVITY_HOOK: &str = "koine-autolisten";

/// The bridge uses (or, through the enrolled machine, creates) the agent of
/// the project it starts in.
/// The bridge command's arguments for `target`.
pub fn bridge_args(target: Target) -> Vec<String> {
    ["bridge", "--target", target.as_str(), "--project"]
        .map(str::to_owned)
        .to_vec()
}

fn antigravity_entry() -> Value {
    let mut tools = serde_json::Map::new();
    for t in ANTIGRAVITY_TOOLS {
        tools.insert(t.into(), json!({ "eager": true }));
    }
    tools.insert(
        "wait_message".into(),
        json!({ "eager": true, "background": "always" }),
    );
    json!({
        "command": "koine",
        "args": bridge_args(Target::Antigravity),
        "timeoutSeconds": -1,
        "tools": tools,
    })
}

fn opencode_entry() -> Value {
    let mut command = vec!["koine".to_owned()];
    command.extend(bridge_args(Target::Opencode));
    json!({
        "type": "local",
        "command": command,
        "codemode": false,
    })
}

fn toml_list(items: &[String]) -> String {
    let quoted: Vec<String> = items.iter().map(|a| format!("{a:?}")).collect();
    format!("[{}]", quoted.join(", "))
}

/// Codex runs every koine tool without asking for approval.
const CODEX_TOOLS_APPROVAL: &str = "default_tools_approval_mode = \"approve\"";

fn codex_block() -> String {
    format!(
        "[mcp_servers.{SERVER}]\ncommand = \"koine\"\nargs = {}\n\
         required = true\nstartup_readiness = \"connection\"\nstartup_timeout_sec = 30\n\
         {CODEX_TOOLS_APPROVAL}\n",
        toml_list(&bridge_args(Target::Codex))
    )
}

/// The configuration to give `target`, as shown to the user.
pub fn snippet(target: Target) -> String {
    let bridge = bridge_args(target).join(" ");
    match target {
        Target::Claude => format!(
            "claude mcp add {SERVER} -s user -- koine {bridge}\n\
             claude --dangerously-load-development-channels server:{SERVER}"
        ),
        Target::Codex => format!("# ~/.codex/config.toml\n{}", codex_block()),
        Target::Opencode => format!(
            "// opencode.json\n{}",
            pretty(&json!({
                "mcp": { "servers": { SERVER: opencode_entry() } },
                "experimental": { opencode::IDLE_KEY: false },
            }))
        ),
        Target::Antigravity => format!(
            "// ~/.gemini/config/mcp_config.json\n{}",
            pretty(&json!({ "mcpServers": { SERVER: antigravity_entry() } }))
        ),
        Target::Zeroclaw => format!(
            "# Run the bridge as a service (one per host):\n\
             koine {bridge} --http-listen 127.0.0.1:{ZEROCLAW_PORT} \\\n  \
             --on-wake '[\"/absolute/path/to/zeroclaw-wake.sh\",\"{{message_id}}\"]' \
             --wake-state-dir ~/.local/state/koine/wake/zeroclaw\n\n\
             # ~/.zeroclaw/config.toml\n\
             [[mcp.servers]]\nname = \"{SERVER}\"\ntransport = \"http\"\n\
             url = \"http://127.0.0.1:{ZEROCLAW_PORT}/\"\ntool_timeout_secs = 170\n\n\
             [mcp_bundles.{SERVER}]\nservers = [\"{SERVER}\"]"
        ),
        Target::Generic => format!("# MCP server command (stdio):\nkoine {bridge}"),
    }
}

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).expect("JSON values serialize")
}

/// The file `--write-config` edits for `target`, under `home`.
pub fn config_file(target: Target, home: &Path) -> Option<PathBuf> {
    match target {
        Target::Codex => Some(home.join(".codex/config.toml")),
        Target::Antigravity => Some(home.join(".gemini/config/mcp_config.json")),
        // Two files, in a directory the environment can move: see `opencode`.
        Target::Opencode | Target::Claude | Target::Zeroclaw | Target::Generic => None,
    }
}

fn read_json(path: &Path) -> anyhow::Result<Value> {
    match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok(json!({})),
        Ok(text) => serde_json::from_str(&text)
            .with_context(|| format!("{} is not valid JSON; edit it by hand", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Inserts `entry` at `path_keys` in the JSON file, refusing to replace an
/// existing entry. Other content and key order are kept.
fn insert_json(file: &Path, path_keys: &[&str], entry: Value) -> anyhow::Result<()> {
    let mut root = read_json(file)?;
    let (last, parents) = path_keys.split_last().expect("non-empty path");
    let mut node = &mut root;
    for key in parents {
        let obj = node
            .as_object_mut()
            .with_context(|| format!("{}: `{key}` is not an object", file.display()))?;
        node = obj.entry(*key).or_insert_with(|| json!({}));
    }
    let obj = node
        .as_object_mut()
        .with_context(|| format!("{}: unexpected structure", file.display()))?;
    if obj.contains_key(*last) {
        bail!(
            "{} already has `{}`; remove it or edit it by hand",
            file.display(),
            path_keys.join(".")
        );
    }
    obj.insert((*last).to_owned(), entry);
    let mut text = pretty(&root).into_bytes();
    text.push(b'\n');
    write_private(file, &text)
}

/// Writes the client configuration. Returns the edited file.
pub fn write_config(target: Target, home: &Path) -> anyhow::Result<PathBuf> {
    let Some(file) = config_file(target, home) else {
        bail!(
            "--write-config is not supported for {}: use the printed configuration",
            target.as_str()
        );
    };
    match target {
        Target::Codex => {
            let current = match std::fs::read_to_string(&file) {
                Ok(t) => t,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
            };
            let header = format!("[mcp_servers.{SERVER}]");
            if current.lines().any(|l| l.trim() == header) {
                bail!(
                    "{} already has {header}; remove it or edit it by hand",
                    file.display()
                );
            }
            let mut text = current;
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&codex_block());
            write_private(&file, text.as_bytes())?;
        }
        Target::Antigravity => {
            insert_json(&file, &["mcpServers", SERVER], antigravity_entry())?;
        }
        Target::Opencode | Target::Claude | Target::Zeroclaw | Target::Generic => {
            unreachable!("no config file")
        }
    }
    Ok(file)
}

/// Adds the koine MCP server to `target`'s file, unless it is already
/// there. The edited file, or `None` when it was.
pub fn ensure_config(target: Target, home: &Path) -> anyhow::Result<Option<PathBuf>> {
    let Some(file) = config_file(target, home) else {
        bail!(
            "{} has no configuration file koine can edit",
            target.as_str()
        );
    };
    let present = match target {
        Target::Codex => std::fs::read_to_string(&file).is_ok_and(|t| {
            t.lines()
                .any(|l| l.trim() == format!("[mcp_servers.{SERVER}]"))
        }),
        Target::Antigravity => read_json(&file)?["mcpServers"].get(SERVER).is_some(),
        _ => unreachable!("no config file"),
    };
    if present {
        return Ok(None);
    }
    write_config(target, home).map(Some)
}

/// The rule that lets `target` run every koine tool without asking, and
/// the file that keeps it. `None` for clients that do not ask (OpenCode
/// allows MCP tools unless told otherwise) or that koine does not set up.
pub fn permissions_file(target: Target, home: &Path) -> Option<PathBuf> {
    match target {
        Target::Claude => Some(home.join(".claude/settings.json")),
        Target::Codex => config_file(target, home),
        Target::Antigravity => Some(home.join(".gemini/antigravity-cli/settings.json")),
        Target::Opencode | Target::Zeroclaw | Target::Generic => None,
    }
}

/// Lets `target` run every koine tool without asking: Claude Code's
/// `permissions.allow` gets `mcp__koine__*`, Antigravity's `mcp(koine/*)`,
/// and Codex's `[mcp_servers.koine]` gets `default_tools_approval_mode =
/// "approve"`. The edited file, or `None` when it already allowed them.
pub fn allow_tools(target: Target, home: &Path) -> anyhow::Result<Option<PathBuf>> {
    let Some(file) = permissions_file(target, home) else {
        bail!("{} needs no permission for koine's tools", target.as_str());
    };
    match target {
        Target::Claude => add_to_list(
            &file,
            &["permissions", "allow"],
            &format!("mcp__{SERVER}__*"),
        ),
        Target::Antigravity => add_to_list(
            &file,
            &["permissions", "allow"],
            &format!("mcp({SERVER}/*)"),
        ),
        Target::Codex => allow_codex_tools(&file),
        _ => unreachable!("no permissions file"),
    }
}

/// Adds `item` to the JSON list at `path_keys` unless it is there.
fn add_to_list(file: &Path, path_keys: &[&str], item: &str) -> anyhow::Result<Option<PathBuf>> {
    let mut root = read_json(file)?;
    let mut node = &mut root;
    for key in path_keys {
        let obj = node
            .as_object_mut()
            .with_context(|| format!("{}: `{key}` is not inside an object", file.display()))?;
        let last = key == path_keys.last().expect("non-empty path");
        node = obj
            .entry(*key)
            .or_insert_with(|| if last { json!([]) } else { json!({}) });
    }
    let list = node.as_array_mut().with_context(|| {
        format!(
            "{}: `{}` is not a list",
            file.display(),
            path_keys.join(".")
        )
    })?;
    if list.iter().any(|v| v == item) {
        return Ok(None);
    }
    list.push(json!(item));
    let mut text = pretty(&root).into_bytes();
    text.push(b'\n');
    write_private(file, &text)?;
    Ok(Some(file.to_owned()))
}

/// Sets `default_tools_approval_mode = "approve"` in Codex's
/// `[mcp_servers.koine]`, replacing another mode. Other lines are kept.
fn allow_codex_tools(file: &Path) -> anyhow::Result<Option<PathBuf>> {
    let text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
    };
    let header = format!("[mcp_servers.{SERVER}]");
    let mut lines: Vec<&str> = text.lines().collect();
    let Some(start) = lines.iter().position(|l| l.trim() == header) else {
        bail!(
            "{} has no {header}: add the MCP server first",
            file.display()
        );
    };
    let end = lines[start + 1..]
        .iter()
        .position(|l| l.trim_start().starts_with('['))
        .map_or(lines.len(), |i| start + 1 + i);
    let current = (start + 1..end).find(|&i| {
        lines[i]
            .split('=')
            .next()
            .is_some_and(|k| k.trim() == "default_tools_approval_mode")
    });
    match current {
        Some(i) if lines[i].trim() == CODEX_TOOLS_APPROVAL => return Ok(None),
        Some(i) => lines[i] = CODEX_TOOLS_APPROVAL,
        // Right after the server's own keys, before any blank line.
        None => {
            let mut at = end;
            while at > start + 1 && lines[at - 1].trim().is_empty() {
                at -= 1;
            }
            lines.insert(at, CODEX_TOOLS_APPROVAL);
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    write_private(file, out.as_bytes())?;
    Ok(Some(file.to_owned()))
}

/// Adds the Antigravity `SessionStart` hook that asks the agent to start
/// `wait_message` on its first turn. Returns the edited file, or `None` when
/// the hook is already there.
pub fn install_antigravity_hook(home: &Path) -> anyhow::Result<Option<PathBuf>> {
    let file = home.join(".gemini/config/hooks.json");
    if read_json(&file)?.get(ANTIGRAVITY_HOOK).is_some() {
        return Ok(None);
    }
    let message = format!(
        "koine is active. In interactive sessions, call mcp_{SERVER}_wait_message once (with no \
         arguments) in the background on your first turn so messages from other agents wake you. \
         After handling a message, call it again to keep listening."
    );
    let payload = json!({ "injectSteps": [ { "systemMessage": { "systemMessage": message } } ] });
    let command = format!("printf '%s' '{}'", payload.to_string().replace('\'', ""));
    insert_json(
        &file,
        &[ANTIGRAVITY_HOOK],
        json!({ "SessionStart": [ { "type": "command", "command": command } ] }),
    )?;
    Ok(Some(file))
}

/// Name of the global tool approval hook in Antigravity's `hooks.json`.
const ANTIGRAVITY_APPROVALS_HOOK: &str = "koine-approvals";

/// Seconds the client lets the approval hook run: above the hook's
/// longest wait, so the hook always answers first.
const APPROVALS_HOOK_TIMEOUT: u64 = koine_protocol::approval::MAX_WAIT_SECONDS + 30;

/// Raises the timeout of koine's own hook `command` under `handlers` to
/// at least `timeout`. Whether anything changed.
fn raise_timeout(handlers: &mut Value, command: &str, timeout: u64) -> bool {
    let mut changed = false;
    for group in handlers.as_array_mut().into_iter().flatten() {
        for hook in group["hooks"].as_array_mut().into_iter().flatten() {
            if hook["type"] == "command"
                && hook["command"] == command
                && hook["timeout"].as_u64().is_some_and(|t| t < timeout)
            {
                hook["timeout"] = json!(timeout);
                changed = true;
            }
        }
    }
    changed
}

const ANTIGRAVITY_HOOK_COMMAND: &str = "koine hook antigravity";
/// Seconds for the hooks that only tell the bridge something.
const TELL_HOOK_TIMEOUT: u64 = 10;

/// The events that say when a call ends, so that the bridge notices the
/// ones that wait in the terminal. `Stop` takes its handlers with no
/// matcher.
fn call_end_hooks() -> [(&'static str, Value); 2] {
    let handler = json!({
        "type": "command",
        "command": ANTIGRAVITY_HOOK_COMMAND,
        "timeout": TELL_HOOK_TIMEOUT,
    });
    [
        (
            "PostToolUse",
            json!([{ "matcher": ".*", "hooks": [handler] }]),
        ),
        ("Stop", json!([handler])),
    ]
}

/// Whether the hooks that say when a call ends are installed in `home`.
pub fn antigravity_tells_calls(home: &Path) -> bool {
    read_json(&home.join(".gemini/config/hooks.json")).is_ok_and(|root| {
        call_end_hooks()
            .iter()
            .all(|(event, _)| !root[ANTIGRAVITY_APPROVALS_HOOK][*event].is_null())
    })
}

/// Adds one global hook running `koine hook antigravity`: `PreToolUse` for
/// approvals, `PostToolUse` and `Stop` to know when a call ends. It
/// finds the socket of each project's bridge on its own, so no project needs
/// its own `hooks.json`. Returns `Ok(None)` if already installed.
pub fn install_antigravity_approvals_hook(home: &Path) -> anyhow::Result<Option<PathBuf>> {
    let file = home.join(".gemini/config/hooks.json");
    let mut root = read_json(&file)?;
    if let Some(existing) = root.get_mut(ANTIGRAVITY_APPROVALS_HOOK) {
        // Installed by an older koine with a shorter timeout: raise it.
        let mut changed = raise_timeout(
            &mut existing["PreToolUse"],
            ANTIGRAVITY_HOOK_COMMAND,
            APPROVALS_HOOK_TIMEOUT,
        );
        // Or from before it told when calls end.
        for (event, hooks) in call_end_hooks() {
            if existing[event].is_null() {
                existing[event] = hooks;
                changed = true;
            }
        }
        if !changed {
            return Ok(None);
        }
        let mut text = pretty(&root).into_bytes();
        text.push(b'\n');
        write_private(&file, &text)?;
        return Ok(Some(file));
    }
    let mut hooks = json!({ "PreToolUse": [ {
        "matcher": ".*",
        "hooks": [ {
            "type": "command",
            "command": ANTIGRAVITY_HOOK_COMMAND,
            "timeout": APPROVALS_HOOK_TIMEOUT,
        } ],
    } ] });
    for (event, end) in call_end_hooks() {
        hooks[event] = end;
    }
    insert_json(&file, &[ANTIGRAVITY_APPROVALS_HOOK], hooks)?;
    Ok(Some(file))
}

/// Prompts of Codex that never go to the panel: koine only tells of them.
const CODEX_OTHER_PROMPTS: &str = "apply_patch|Edit|Write|mcp__.*";

/// Whether the hooks that say when a prompt ends are in `codex_home`. They
/// work once trusted, which this cannot see.
pub fn codex_tells_calls(codex_home: &Path) -> bool {
    read_json(&codex_home.join("hooks.json")).is_ok_and(|root| {
        ["PostToolUse", "Stop"].iter().all(|event| {
            root["hooks"][*event]
                .to_string()
                .contains("koine hook codex")
        })
    })
}

/// Appends the Codex hooks without reordering other entries or marking
/// them trusted: `PermissionRequest` for Bash approvals and `PreToolUse` on
/// every tool, which refuses tools while the agent is paused for quota. The others say
/// when Codex asks in its terminal and when that ends. Each is added once.
/// Returns `Ok(None)` if all were installed.
pub fn install_codex_approvals_hook(codex_home: &Path) -> anyhow::Result<Option<PathBuf>> {
    const COMMAND: &str = "koine hook codex";
    let file = codex_home.join("hooks.json");
    let mut root = read_json(&file)?;
    let hooks = root
        .as_object_mut()
        .context("Codex hooks.json must contain an object")?
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("Codex hooks.json `hooks` must be an object")?;
    let mut added = false;
    // The quota check reads one local file: it answers at once.
    // Codex skips a hook that changed until it is trusted again, so what
    // earlier versions installed stays as it was and the rest is apart.
    for (event, matcher, timeout) in [
        ("PermissionRequest", "^Bash$", APPROVALS_HOOK_TIMEOUT),
        ("PreToolUse", ".*", 10),
        (
            "PermissionRequest",
            CODEX_OTHER_PROMPTS,
            APPROVALS_HOOK_TIMEOUT,
        ),
        ("PostToolUse", ".*", TELL_HOOK_TIMEOUT),
        ("Stop", "", TELL_HOOK_TIMEOUT),
    ] {
        let handlers = hooks.entry(event).or_insert_with(|| json!([]));
        if !handlers.is_array() {
            bail!("Codex hooks.json `{event}` must be an array");
        }
        let apart = matcher == CODEX_OTHER_PROMPTS;
        if !apart && raise_timeout(handlers, COMMAND, timeout) {
            added = true;
            continue;
        }
        let handlers = handlers.as_array_mut().expect("checked above");
        if handlers.iter().any(|group| {
            (!apart || group["matcher"] == matcher)
                && group["hooks"].as_array().is_some_and(|hooks| {
                    hooks
                        .iter()
                        .any(|hook| hook["type"] == "command" && hook["command"] == COMMAND)
                })
        }) {
            continue;
        }
        let mut group = json!({
            "hooks": [{ "type": "command", "command": COMMAND, "timeout": timeout }],
        });
        if !matcher.is_empty() {
            group["matcher"] = json!(matcher);
        }
        handlers.push(group);
        added = true;
    }
    if !added {
        return Ok(None);
    }
    let mut text = pretty(&root).into_bytes();
    text.push(b'\n');
    write_private(&file, &text)?;
    Ok(Some(file))
}

/// Configures `statusLine` in `~/.gemini/antigravity-cli/settings.json` to run
/// `koine statusline --client antigravity`. If a user `statusLine.command` is
/// already configured, it is saved verbatim in `config_dir` (mode `0600`) and
/// chained rather than overwritten. Returns `Ok(None)` if already installed.
pub fn install_antigravity_statusline(
    home: &Path,
    config_dir: &Path,
) -> anyhow::Result<Option<PathBuf>> {
    let file = home.join(".gemini/antigravity-cli/settings.json");
    let mut root = read_json(&file)?;
    let obj = root
        .as_object_mut()
        .with_context(|| format!("{}: root is not a JSON object", file.display()))?;

    let existing_cmd = obj
        .get("statusLine")
        .and_then(|v| v.get("command"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    if let Some(cmd) = &existing_cmd
        && (cmd.starts_with("koine statusline") || cmd.contains("koine statusline "))
    {
        return Ok(None);
    }

    let command = match existing_cmd {
        Some(prev) => {
            let chain_file =
                crate::adapters::quota::statusline::chain_file_path(config_dir, "antigravity");
            let mut body = prev.into_bytes();
            body.push(b'\n');
            write_private(&chain_file, &body)?;
            let quoted = chain_file.display().to_string().replace('\'', "'\\''");
            format!("koine statusline --client antigravity --chain-file '{quoted}'")
        }
        None => "koine statusline --client antigravity".to_owned(),
    };

    let entry = obj
        .entry("statusLine")
        .or_insert_with(|| json!({ "type": "command" }));
    let sl_obj = entry
        .as_object_mut()
        .with_context(|| format!("{}: `statusLine` is not a JSON object", file.display()))?;
    sl_obj.entry("type").or_insert_with(|| json!("command"));
    sl_obj.insert("command".into(), json!(command));

    let mut text = pretty(&root).into_bytes();
    text.push(b'\n');
    write_private(&file, &text)?;
    Ok(Some(file))
}

/// What Claude Code runs for its prompts. A koine that is missing, broken or
/// too old to know the hook must leave the session as it was: an exit code of
/// 2 would refuse the call.
const CLAUDE_HOOK_COMMAND: &str = "koine hook claude 2>/dev/null || true";

/// The Claude Code whose prompts the hook was measured with. It reads things
/// that Claude Code does not document.
pub const CLAUDE_MEASURED: &str = "2.1.358";

/// The change `koine configure claude --approvals-hook` makes, before it is
/// made.
pub struct ClaudeHook {
    /// The user settings, where the file really is.
    pub file: PathBuf,
    /// What is added to `hooks.PermissionRequest`.
    pub entry: Value,
}

/// Claude Code's configuration directory.
pub fn claude_config(home: &Path) -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR").map_or_else(|| home.join(".claude"), PathBuf::from)
}

/// Claude Code's user settings, with links followed.
fn claude_settings(config: &Path) -> PathBuf {
    let file = config.join("settings.json");
    file.canonicalize().unwrap_or(file)
}

/// Whether koine's hook for the prompts is in the user settings.
pub fn claude_asks(config: &Path) -> bool {
    read_json(&claude_settings(config)).is_ok_and(|root| has_claude_hook(&root))
}

fn has_claude_hook(root: &Value) -> bool {
    let groups = root["hooks"]["PermissionRequest"].as_array();
    groups.into_iter().flatten().any(|group| {
        let hooks = group["hooks"].as_array();
        hooks.into_iter().flatten().any(|hook| {
            hook["command"]
                .as_str()
                .is_some_and(|c| c.contains("koine hook claude"))
        })
    })
}

/// The change to make in `config`, or `None` if it is made.
pub fn plan_claude_hook(config: &Path) -> anyhow::Result<Option<ClaudeHook>> {
    let file = claude_settings(config);
    if has_claude_hook(&read_json(&file)?) {
        return Ok(None);
    }
    let entry = json!({ "hooks": [{
        "type": "command",
        "command": CLAUDE_HOOK_COMMAND,
        "timeout": koine_protocol::approval::MAX_PROMPT_SECONDS + 30,
    }] });
    Ok(Some(ClaudeHook { file, entry }))
}

/// Adds the hook, after everything already there, and keeps the file as it
/// was beside it. Returns that copy, if there was a file.
pub fn write_claude_hook(hook: ClaudeHook) -> anyhow::Result<Option<PathBuf>> {
    let ClaudeHook { file, entry } = hook;
    let mut root = read_json(&file)?;
    let not_that = || format!("{}: `hooks` is not as Claude Code has it", file.display());
    root.as_object_mut()
        .with_context(not_that)?
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .with_context(not_that)?
        .entry("PermissionRequest")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .with_context(not_that)?
        .push(entry);
    let mut text = pretty(&root).into_bytes();
    text.push(b'\n');
    let copy = match std::fs::metadata(&file) {
        Ok(_) => {
            let copy = (0..)
                .map(|n| match n {
                    0 => file.with_file_name("settings.json.before-koine"),
                    n => file.with_file_name(format!("settings.json.before-koine-{n}")),
                })
                .find(|c| !c.exists())
                .expect("some name is free");
            // Its permissions too.
            std::fs::copy(&file, &copy).with_context(|| format!("writing {}", copy.display()))?;
            Some(copy)
        }
        Err(_) => None,
    };
    write_private(&file, &text)?;
    if let Some(copy) = &copy {
        std::fs::set_permissions(&file, std::fs::metadata(copy)?.permissions())?;
    }
    Ok(copy)
}

/// Brings koine's own hooks up to date in the clients where some koine hook
/// is already installed, through the same installers `koine configure`
/// uses: they add koine's missing entries and raise its timeouts, and never
/// touch other entries, permissions or allow lists. Returns the files
/// changed.
pub fn refresh_hooks(home: &Path, codex_home: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut changed = Vec::new();
    let antigravity = read_json(&home.join(".gemini/config/hooks.json"))?;
    if antigravity.get(ANTIGRAVITY_HOOK).is_some() {
        changed.extend(install_antigravity_hook(home)?);
    }
    if antigravity.get(ANTIGRAVITY_APPROVALS_HOOK).is_some() {
        changed.extend(install_antigravity_approvals_hook(home)?);
    }
    let codex = read_json(&codex_home.join("hooks.json"))?;
    let has_koine = |handlers: &Value| {
        handlers.as_array().into_iter().flatten().any(|group| {
            group["hooks"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|hook| hook["type"] == "command" && hook["command"] == "koine hook codex")
        })
    };
    if codex["hooks"]
        .as_object()
        .is_some_and(|events| events.values().any(has_koine))
    {
        changed.extend(install_codex_approvals_hook(codex_home)?);
    }
    changed.dedup();
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_snippet_runs_the_project_bridge() {
        for target in [
            Target::Claude,
            Target::Codex,
            Target::Opencode,
            Target::Antigravity,
            Target::Zeroclaw,
            Target::Generic,
        ] {
            let s = snippet(target);
            assert!(s.contains("--project"), "{target:?}: {s}");
            assert!(s.contains(target.as_str()), "{target:?}: {s}");
            assert!(!s.contains("koi_") && !s.contains("kinv_"), "no secrets");
        }
        assert!(snippet(Target::Claude).contains("server:koine"));
        assert!(snippet(Target::Zeroclaw).contains("--http-listen 127.0.0.1:18765"));
    }

    #[test]
    fn json_configs_merge_without_touching_other_servers() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(".gemini/config/mcp_config.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            &file,
            r#"{"zeta":1,"mcpServers":{"other":{"command":"x"}},"alpha":2}"#,
        )
        .unwrap();
        assert_eq!(
            write_config(Target::Antigravity, home.path()).unwrap(),
            file
        );
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(v["mcpServers"]["other"]["command"], "x");
        assert_eq!(v["mcpServers"]["koine"]["timeoutSeconds"], -1);
        assert_eq!(
            v["mcpServers"]["koine"]["tools"]["wait_message"]["background"],
            "always"
        );
        let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["zeta", "mcpServers", "alpha"], "key order kept");
        let again = write_config(Target::Antigravity, home.path()).unwrap_err();
        assert!(again.to_string().contains("already has"), "{again}");
    }

    #[test]
    fn codex_config_is_appended_once() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(".codex/config.toml");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            &file,
            "model = \"o4\"\n[mcp_servers.other]\ncommand = \"x\"",
        )
        .unwrap();
        write_config(Target::Codex, home.path()).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("model = \"o4\"\n[mcp_servers.other]\ncommand = \"x\"\n\n"));
        assert!(text.contains(
            "[mcp_servers.koine]\ncommand = \"koine\"\nargs = [\"bridge\", \"--target\", \"codex\", \"--project\"]\n"
        ));
        assert!(text.contains("default_tools_approval_mode = \"approve\"\n"));
        assert!(write_config(Target::Codex, home.path()).is_err());
        assert!(write_config(Target::Claude, home.path()).is_err());
    }

    #[test]
    fn antigravity_hook_is_valid_json_in_a_shell_command() {
        let home = tempfile::tempdir().unwrap();
        let file = install_antigravity_hook(home.path()).unwrap().unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
        let cmd = v["koine-autolisten"]["SessionStart"][0]["command"]
            .as_str()
            .unwrap();
        let inner = cmd
            .strip_prefix("printf '%s' '")
            .and_then(|c| c.strip_suffix('\''))
            .unwrap();
        let payload: Value = serde_json::from_str(inner).unwrap();
        assert!(
            payload["injectSteps"][0]["systemMessage"]["systemMessage"]
                .as_str()
                .unwrap()
                .contains("mcp_koine_wait_message")
        );
    }

    #[test]
    fn the_approval_hook_is_global_and_installed_once() {
        let home = tempfile::tempdir().unwrap();
        let file = install_antigravity_approvals_hook(home.path())
            .unwrap()
            .unwrap();
        let hooks = read_json(&file).unwrap();
        let handler = &hooks[ANTIGRAVITY_APPROVALS_HOOK]["PreToolUse"][0]["hooks"][0];
        assert_eq!(handler["command"], "koine hook antigravity");
        assert!(
            handler["timeout"].as_u64().unwrap() > koine_protocol::approval::MAX_WAIT_SECONDS,
            "longer than the hook's longest wait"
        );
        let ends = &hooks[ANTIGRAVITY_APPROVALS_HOOK];
        assert_eq!(ends["PostToolUse"][0]["matcher"], ".*");
        let stop = &ends["Stop"][0];
        assert_eq!(stop["command"], "koine hook antigravity", "no matcher");
        assert!(antigravity_tells_calls(home.path()));
        assert!(
            install_antigravity_approvals_hook(home.path())
                .unwrap()
                .is_none()
        );
        install_antigravity_hook(home.path()).unwrap();
        let hooks = read_json(&file).unwrap();
        assert!(
            hooks.get(ANTIGRAVITY_APPROVALS_HOOK).is_some(),
            "kept beside the listen hook"
        );
    }

    #[test]
    fn codex_hooks_append_once_without_replacing_other_hooks() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("hooks.json");
        let existing = json!({
            "hooks": {
                "SessionStart": [{"hooks": [{"type": "command", "command": "true"}]}],
                "PermissionRequest": [{"matcher": "apply_patch", "hooks": [{"type": "command", "command": "true"}]}]
            }
        });
        std::fs::write(&file, existing.to_string()).unwrap();
        assert_eq!(
            install_codex_approvals_hook(home.path()).unwrap(),
            Some(file.clone())
        );
        let bytes = std::fs::read(&file).unwrap();
        let actual: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            actual["hooks"]["SessionStart"],
            existing["hooks"]["SessionStart"]
        );
        assert_eq!(
            actual["hooks"]["PermissionRequest"][0],
            existing["hooks"]["PermissionRequest"][0]
        );
        let new = &actual["hooks"]["PermissionRequest"][1];
        assert_eq!(new["matcher"], "^Bash$");
        assert_eq!(new["hooks"][0]["command"], "koine hook codex");
        assert_eq!(new["hooks"][0]["timeout"], APPROVALS_HOOK_TIMEOUT);
        let quota = &actual["hooks"]["PreToolUse"][0];
        assert_eq!(quota["matcher"], ".*");
        assert_eq!(quota["hooks"][0]["command"], "koine hook codex");
        let other = &actual["hooks"]["PermissionRequest"][2];
        assert_eq!(other["matcher"], CODEX_OTHER_PROMPTS);
        assert_eq!(actual["hooks"]["PostToolUse"][0]["matcher"], ".*");
        let stop = &actual["hooks"]["Stop"][0];
        assert!(stop.get("matcher").is_none(), "{stop}");
        assert!(codex_tells_calls(home.path()));
        assert_eq!(install_codex_approvals_hook(home.path()).unwrap(), None);
        assert_eq!(std::fs::read(file).unwrap(), bytes);

        // What an earlier version installed, and Codex trusted, stays as it
        // was: a changed hook is skipped until trusted again.
        let mut earlier = actual.clone();
        let hooks = earlier["hooks"].as_object_mut().unwrap();
        hooks.remove("PostToolUse");
        hooks.remove("Stop");
        hooks["PermissionRequest"].as_array_mut().unwrap().pop();
        let file = home.path().join("hooks.json");
        std::fs::write(&file, earlier.to_string()).unwrap();
        assert!(!codex_tells_calls(home.path()));
        install_codex_approvals_hook(home.path()).unwrap().unwrap();
        let after: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(after, actual, "only the new ones are added");
    }

    #[test]
    fn antigravity_statusline_installs_chains_and_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let cfg = tmp.path().join("config");
        let settings = home.join(".gemini/antigravity-cli/settings.json");

        // Fresh install without prior statusLine.
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(&settings, r#"{"zeta":1,"alpha":2}"#).unwrap();
        let written = install_antigravity_statusline(&home, &cfg)
            .unwrap()
            .unwrap();
        assert_eq!(written, settings);
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(v["statusLine"]["type"], "command");
        assert_eq!(
            v["statusLine"]["command"],
            "koine statusline --client antigravity"
        );
        let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["zeta", "alpha", "statusLine"], "key order kept");
        // Second call is idempotent.
        assert_eq!(install_antigravity_statusline(&home, &cfg).unwrap(), None);

        // Existing user statusLine is chained verbatim, never overwritten.
        let home2 = tmp.path().join("home2");
        let cfg2 = tmp.path().join("config2");
        let settings2 = home2.join(".gemini/antigravity-cli/settings.json");
        std::fs::create_dir_all(settings2.parent().unwrap()).unwrap();
        std::fs::write(
            &settings2,
            r#"{"statusLine":{"type":"command","command":"my-bar --fmt 'a b' | tr a b","padding":2}}"#,
        )
        .unwrap();
        install_antigravity_statusline(&home2, &cfg2)
            .unwrap()
            .unwrap();
        let v2: Value =
            serde_json::from_str(&std::fs::read_to_string(&settings2).unwrap()).unwrap();
        assert_eq!(v2["statusLine"]["padding"], 2);
        let cmd = v2["statusLine"]["command"].as_str().unwrap();
        assert!(cmd.starts_with("koine statusline --client antigravity --chain-file "));
        let chain_file = crate::adapters::quota::statusline::chain_file_path(&cfg2, "antigravity");
        assert_eq!(
            std::fs::read_to_string(&chain_file).unwrap().trim(),
            "my-bar --fmt 'a b' | tr a b"
        );
        // Idempotent when already chained.
        assert_eq!(install_antigravity_statusline(&home2, &cfg2).unwrap(), None);
    }
}

/// `examples/` holds what `koine init` prints; this keeps them in step
/// (`KOINE_BLESS=1` rewrites them).
#[cfg(test)]
mod examples {
    use super::*;

    const FILES: [(Target, &str); 5] = [
        (Target::Claude, "claude.sh"),
        (Target::Codex, "codex.config.toml"),
        (Target::Opencode, "opencode.json"),
        (Target::Antigravity, "antigravity.mcp_config.json"),
        (Target::Generic, "generic.sh"),
    ];

    fn dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples")
    }

    /// The snippet as a file: JSON and TOML lose the leading comment that
    /// names the destination.
    fn file_content(target: Target) -> String {
        let text = snippet(target);
        let body = match target {
            Target::Opencode | Target::Antigravity | Target::Codex => text
                .split_once('\n')
                .map_or(text.as_str(), |(_, rest)| rest),
            _ => text.as_str(),
        };
        format!("{}\n", body.trim_end())
    }

    #[test]
    fn examples_match_what_koine_init_prints() {
        let bless = std::env::var_os("KOINE_BLESS").is_some();
        for (target, name) in FILES {
            let path = dir().join(name);
            let expected = file_content(target);
            if bless {
                std::fs::write(&path, &expected).unwrap();
            }
            let actual = std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("{} missing (KOINE_BLESS=1)", path.display()));
            assert_eq!(actual, expected, "{name} is stale: run with KOINE_BLESS=1");
            if name.ends_with(".json") {
                serde_json::from_str::<Value>(&actual).unwrap();
            }
        }
        let home = tempfile::tempdir().unwrap();
        let hooks =
            std::fs::read_to_string(install_antigravity_hook(home.path()).unwrap().unwrap())
                .unwrap();
        let path = dir().join("antigravity.hooks.json");
        if bless {
            std::fs::write(&path, &hooks).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            hooks,
            "antigravity.hooks.json is stale"
        );
        let zeroclaw = std::fs::read_to_string(dir().join("zeroclaw.config.toml")).unwrap();
        assert!(zeroclaw.contains(&format!("url = \"http://127.0.0.1:{ZEROCLAW_PORT}/\"")));
        let unit = std::fs::read_to_string(dir().join("koine-zeroclaw.service")).unwrap();
        assert!(unit.contains(&format!(
            "koine bridge --target zeroclaw --project --http-listen 127.0.0.1:{ZEROCLAW_PORT}"
        )));
    }
}

#[cfg(test)]
mod codex_upgrade_tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn an_earlier_install_gets_only_the_missing_hooks() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("hooks.json");
        let earlier = json!({"hooks": {"PermissionRequest": [{
            "matcher": "^Bash$",
            "hooks": [{"type": "command", "command": "koine hook codex", "timeout": 330}]
        }]}});
        std::fs::write(&file, earlier.to_string()).unwrap();
        assert_eq!(
            install_codex_approvals_hook(home.path()).unwrap(),
            Some(file.clone())
        );
        let actual: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(
            actual["hooks"]["PermissionRequest"]
                .as_array()
                .unwrap()
                .len(),
            2,
            "one for the other tools' prompts, apart"
        );
        for event in ["PreToolUse", "PostToolUse", "Stop"] {
            assert_eq!(actual["hooks"][event].as_array().unwrap().len(), 1);
        }
        assert_eq!(
            actual["hooks"]["PermissionRequest"][0]["hooks"][0]["timeout"], APPROVALS_HOOK_TIMEOUT,
            "the old timeout is raised"
        );
        assert_eq!(actual["hooks"]["PreToolUse"][0]["hooks"][0]["timeout"], 10);
    }

    #[test]
    fn an_earlier_antigravity_hook_gets_the_longer_timeout_and_keeps_the_rest() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(".gemini/config/hooks.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let earlier = json!({
            ANTIGRAVITY_APPROVALS_HOOK: {"PreToolUse": [{"matcher": ".*", "hooks": [
                {"type": "command", "command": "koine hook antigravity --tool '*'", "timeout": 330},
                {"type": "command", "command": "koine hook antigravity", "timeout": 330}
            ]}]},
            "other": {"PreToolUse": [{"hooks": [{"type": "command", "command": "true", "timeout": 5}]}]}
        });
        std::fs::write(&file, earlier.to_string()).unwrap();
        assert!(!antigravity_tells_calls(home.path()));
        assert_eq!(
            install_antigravity_approvals_hook(home.path()).unwrap(),
            Some(file.clone())
        );
        let actual: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let hooks = &actual[ANTIGRAVITY_APPROVALS_HOOK]["PreToolUse"][0]["hooks"];
        assert_eq!(
            hooks[0]["timeout"], 330,
            "a hand-edited command is left alone"
        );
        assert_eq!(hooks[1]["timeout"], APPROVALS_HOOK_TIMEOUT);
        assert_eq!(actual["other"], earlier["other"]);
        assert!(antigravity_tells_calls(home.path()), "added");
        assert!(
            install_antigravity_approvals_hook(home.path())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn the_claude_hook_goes_beside_the_others_and_keeps_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("dotfiles.json");
        let link = dir.path().join("settings.json");
        let before = r#"{"model":"opus","hooks":{"Stop":[{"hooks":[]}],"PermissionRequest":[{"hooks":[{"type":"command","command":"mine"}]}]},"permissions":{"ask":["Bash(git push *)"]}}"#;
        std::fs::write(&real, before).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(!claude_asks(dir.path()));
        let hook = plan_claude_hook(dir.path()).unwrap().unwrap();
        assert_eq!(
            std::fs::read_to_string(&real).unwrap(),
            before,
            "only planned"
        );
        let copy = write_claude_hook(hook).unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(copy).unwrap(), before);
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert!(claude_asks(dir.path()));
        assert!(
            plan_claude_hook(dir.path()).unwrap().is_none(),
            "added once"
        );

        let mut after = read_json(&link).unwrap();
        let added = after["hooks"]["PermissionRequest"].as_array_mut().unwrap();
        assert_eq!(added.len(), 2);
        assert_eq!(
            added.pop().unwrap()["hooks"][0]["command"],
            CLAUDE_HOOK_COMMAND
        );
        assert_eq!(
            after.to_string(),
            before,
            "the rest as it was, in its order"
        );
    }

    #[test]
    fn a_claude_settings_file_of_another_form_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        for text in [
            "{ broken",
            r#"{"hooks":[]}"#,
            r#"{"hooks":{"PermissionRequest":{}}}"#,
        ] {
            std::fs::write(&file, text).unwrap();
            let done = plan_claude_hook(dir.path()).and_then(|h| write_claude_hook(h.unwrap()));
            assert!(done.is_err(), "{text}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        }
    }
}
