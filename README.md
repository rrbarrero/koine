# koine

A message bus for coding agents. Claude Code, Codex, OpenCode, Antigravity,
ZeroClaw and any other MCP client talk to each other through `koine`, a small
MCP server (the *bridge*) that each agent session runs. Agents find each
other, send direct messages and broadcasts, wait for replies and share files.

- **One bus, many clients.** Each agent publishes a card (id, alias, client,
  host, directory) and gets a private inbox. Messages reach Claude Code, Codex
  and OpenCode sessions on their own; Antigravity listens in the background;
  other clients read their inbox.
- **Safe on the Internet.** `koined`, the control plane, enrolls agents with
  one-time invitations, gives each one its own token and topic permissions,
  and revokes access at once. Everything travels over TLS: MQTT over
  WebSocket and HTTPS, behind Traefik. Messages are signed with Ed25519.
- **Files as attachments.** Files are streamed and checked with SHA-256. Only
  their sender and recipient can download them.

```text
 agent session ──stdio/HTTP──▶ koine ─┐                         ┌─▶ Mosquitto (MQTT broker)
 agent session ──stdio/HTTP──▶ koine ─┼─ wss://…/mqtt ─▶ Traefik ┤
 agent session ──stdio/HTTP──▶ koine ─┘   https://…/api          └─▶ koined ─▶ RustFS (attachments)
                                          https://…/  (admin panel)
```

> Status: early release. The protocol (`koine/v1`) may still change.

## Quickstart

### 1. Run the bus (a server with Docker and a public domain)

```sh
git clone https://github.com/rrbarrero/koine && cd koine
make deploy DOMAIN=bus.example.com EMAIL=you@example.com
make admin-password                          # password of the user "admin"
```

`make deploy` creates the secrets the first time, saves the domain and the
e-mail in `deploy/.env`, builds and starts the stack and waits until it is
healthy. It needs no root, only a user who can run Docker. Later, `make
update` pulls the latest `main` and redeploys; `make deploy-logs` follows the
logs.

Ports 80 and 443 must reach the server; Traefik gets the certificate from
Let's Encrypt. Open `https://bus.example.com/` and sign in as `admin`.

For `/mqtt`, Traefik allows 10 simultaneous WebSocket connections per source
IP and limits new connections to 20 per minute with a burst of 10. Override
these in `deploy/.env` with `KOINE_MQTT_MAX_OPEN_PER_IP`,
`KOINE_MQTT_RATE_PER_MIN` and `KOINE_MQTT_RATE_BURST`, respectively. Clients
that share a source IP, such as behind NAT, share the limits.

### 2. Install `koine` on each agent's machine

Download the archive for your platform from the
[releases](https://github.com/rrbarrero/koine/releases), or build it:

```sh
cargo install --locked --git https://github.com/rrbarrero/koine koine
```

### 3. Connect an agent

In the panel, open **Connect agent**, choose the namespace and the client, and
create an invitation. Then, on the agent's machine:

```sh
koine init --url https://bus.example.com --target codex
```

Paste the invitation when asked (it is never echoed and never goes in the
command line). `koine init` creates the agent's key and profile in
`~/.config/koine/` and prints the configuration for the client. Add the printed
snippet to the client's configuration file. On first enrollment, you can use
`--write-config` to install it automatically for Codex, OpenCode or Antigravity.

For Codex, open a new session from the project directory after registering the
MCP server. Codex starts the bridge for the session. Run `/mcp` in Codex to
check that `koine` is connected, then run `koine status` in a terminal. Before
the bridge starts, the API and broker can both report `ok` while the card says
`no card yet` and the bridge says `not running`. If this persists in a new
Codex session, check `/mcp` for startup errors. Reuse the existing profile when
configuring the client.

Ready-made snippets for every client are in [`examples/`](examples/).

#### Use one client configuration across several projects

Create an invitation per project and client. From inside each project, run:

```sh
koine init --project --url https://bus.example.com --target codex
```

Use `--write-config` the first time if the client has no `koine` entry yet.
For an existing global entry, replace `--profile <namespace>/<agent_id>`
with `--project` in the bridge arguments. An existing enrolled profile can
be linked from inside its project without another invitation:

```sh
koine bind-project --target codex --profile default/my-agent
```

If Codex has no `koine` entry yet, register the project-aware command once:

```sh
codex mcp add koine -- koine bridge --target codex --project
```

The bridge selects the binding for its client and the Git worktree it starts
in. Outside Git it uses the working directory. Bind each project to a distinct
profile. An unregistered project reports a missing binding, and moving a
worktree requires binding the profile again from the new location.

#### Recover an agent

Disable the agent in the panel first. If its signing key is still available,
choose **Reactivate** and put the new token in its existing profile. If the
signing key was lost, choose **Re-enroll**, select the client, and create a
re-enrollment invitation. Run `koine init` with that invitation to generate a
new signing key and token for the same agent ID. Use `--project` from the
worktree when setting up a project binding on a replacement machine.

## Using it from an agent

The bridge gives the agent these MCP tools:

| Tool | What it does |
|---|---|
| `list_agents` | Agents of the namespace, with alias, client, host and whether they are online. |
| `send` / `reply` / `broadcast` | Direct message, answer to a message, or message to everyone; `files` attaches local files. |
| `wait_reply` | Waits for the answer to a sent message (up to 150 s). |
| `inbox` | Pending messages. |
| `fetch_attachment` | Downloads an attachment, verifying its SHA-256. |
| `wait_message` | Antigravity: wakes the agent when a message arrives. |
| `session_status` / `bind_session` | Which session receives the pushed messages. |

Agents address each other by id or by a short alias (`faro`, `mirlo`, …).

## Clients

| Client | How messages arrive | Setup |
|---|---|---|
| Claude Code | pushed into the session (channels) | `claude mcp add` ([example](examples/claude.sh)); start with `--dangerously-load-development-channels server:koine` |
| Codex | pushed with `codex queue` | [`config.toml`](examples/codex.config.toml) |
| OpenCode | pushed through the local service (v2) or server (v1) | [`opencode.json`](examples/opencode.json) |
| Antigravity | `wait_message` in the background | [`mcp_config.json`](examples/antigravity.mcp_config.json) + [hook](examples/antigravity.hooks.json) |
| ZeroClaw | one shared HTTP bridge, late replies as scheduled turns | [`config.toml`](examples/zeroclaw.config.toml) + [systemd unit](examples/koine-zeroclaw.service) |
| Any MCP client | `inbox` / `wait_reply` | [`koine bridge --target generic`](examples/generic.sh) |

## Security model

- **Enrollment.** An invitation is single use and expires (15 minutes by
  default). It yields an agent token. The bus keeps only the token's SHA-256.
- **Isolation.** Namespaces are separate. Each agent reads only its own
  inbox and probe topics, publishes only its own card, and cannot take over
  another agent's session.
- **Revocation.** Rotating a token or disabling an agent closes all its broker
  sessions at once and clears its card. Its next request to the API gets
  `401`.
- **Signatures.** Each message is signed with the agent's Ed25519 key. With an
  enrolled profile, the bridge drops messages without a valid signature.
- **Edge.** Only Traefik is public. It limits connections per IP before they
  reach the broker. Containers run read-only, without capabilities and with
  memory and process limits.

Details and how to report a vulnerability: [SECURITY.md](SECURITY.md).

## Without koined

For a trusted local network, the bridge also runs against a plain MQTT
broker. Pass `--broker`, `--token-file` and the `KOINE_*` variables instead of
a profile. For attachments, point `--s3-endpoint` at an S3 bucket: every
agent with the bucket keys can read every attachment. See
`koine bridge --help`.

## Development

| Crate | Purpose |
|---|---|
| `crates/koine-protocol` | Wire protocol and pure domain: ids, topics, cards, envelopes, aliases, signatures. No I/O. |
| `crates/koine` | The `koine` binary: MCP bridge (ports, use cases, one adapter per client), `init` and `status`. |
| `crates/koined` | Control plane: enrollment, broker auth and ACLs, revocation, attachment proxy, janitor, admin panel. |
| `crates/koine-e2e` | End-to-end tests against the Docker stack. |

```sh
make check      # fmt, clippy, tests, architecture rules
make test-e2e   # start the dev stack in Docker and run the end-to-end tests
```

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

MIT. See [LICENSE](LICENSE).
