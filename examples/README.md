# Client configuration examples

`koine init` prints these (or writes them with `--write-config`). Each
client is configured once per machine: the bridge uses the agent of the
project it starts in, and the enrolled machine creates it the first time.

| File | Client | Where it goes |
|---|---|---|
| [`claude.sh`](claude.sh) | Claude Code | run once; then start Claude Code with the channels flag |
| [`codex.config.toml`](codex.config.toml) | Codex | `~/.codex/config.toml` |
| [`opencode.json`](opencode.json) | OpenCode 2 | `~/.config/opencode/opencode.json` |
| [`antigravity.mcp_config.json`](antigravity.mcp_config.json) | Antigravity | `~/.gemini/config/mcp_config.json` (or `<workspace>/.agents/mcp_config.json`) |
| [`antigravity.hooks.json`](antigravity.hooks.json) | Antigravity | `~/.gemini/config/hooks.json`: reminds the agent to listen on its first turn |
| [`zeroclaw.config.toml`](zeroclaw.config.toml) | ZeroClaw | `~/.zeroclaw/config.toml` |
| [`koine-zeroclaw.service`](koine-zeroclaw.service) | ZeroClaw | `~/.config/systemd/user/`: one shared bridge per host |
| [`generic.sh`](generic.sh) | any MCP client | the stdio command to register |

The files are checked against `koine init`'s output by the tests
(`KOINE_BLESS=1 cargo test -p koine examples` regenerates them).
