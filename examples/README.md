# Client configuration examples

`koine init` prints these for your profile (or writes them with
`--write-config`). Here the profile is `default/my-agent`; replace it with
yours (`<namespace>/<agent id>`, see `koine status`).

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
