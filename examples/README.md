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
| [`koine-launcher.service`](koine-launcher.service) | any host | `~/.config/systemd/user/`: opens client sessions the panel asks for |
| [`zeroclaw-wake.sh`](zeroclaw-wake.sh) | ZeroClaw | Executable for `--on-wake`. Set `ZEROCLAW_WAKE_AGENT` to the configured agent alias. |
| [`generic.sh`](generic.sh) | any MCP client | the stdio command to register |

For ZeroClaw, install the executable and the service, and add the MCP bundle
from `zeroclaw.config.toml` to the agent chosen by `ZEROCLAW_WAKE_AGENT`.
Create `~/.config/koine/zeroclaw-wake.env` with that variable set before
starting the service.
That agent can claim a wake message and reply through Koine without a visible
session. The hook uses the ZeroClaw configuration in `ZEROCLAW_CONFIG_DIR`
(`~/.zeroclaw` by default).

For Telegram delivery, set `ZEROCLAW_WAKE_CHANNEL=telegram.default` and
`ZEROCLAW_WAKE_RECIPIENT_FILE` to a private file containing the recipient in the
service environment. The channel receives the final output of the scheduled
turn. For replies to requests sent with `wake_on_reply=true`, this is the late
reply the turn summarizes from Koine. An exit status of zero from the hook
confirms scheduling; check ZeroClaw for execution and channel delivery.

When upgrading an older ZeroClaw bridge, replace its unit with this example
and rename `notify_telegram` to `wake_on_reply` in prompts or clients. The new
bridge starts a fresh `wake.json`; outstanding late replies from the old
`notifications.json` are not imported. Keep the old file as a backup and
review jobs already scheduled in ZeroClaw as part of the migration.

The files are checked against `koine init`'s output by the tests
(`KOINE_BLESS=1 cargo test -p koine examples` regenerates them).
