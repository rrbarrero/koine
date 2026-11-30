# Changelog

All notable changes are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project
uses [semantic versioning](https://semver.org/).

## [Unreleased]

### Changed

- Admin panel restyled with Tailwind and Basecoat (shadcn/ui look, light
  and dark). Confirmations use modal dialogs. `make css` rebuilds the
  stylesheet without Node; Traefik compresses the panel's assets.

### Fixed

- `make check-public` accepts the committer address GitHub uses for merges
  made on github.com.

## [0.2.0] - 2026-11-29

### Added

- Machines: `koine init` redeems a machine invitation once; afterwards
  `koine bridge --project` creates and binds an agent per project and
  client on first start (`POST /api/v1/machine/agents`), each with its own
  token, signing key and inbox. A machine re-creates an agent whose
  profile it lost, with a new token and key.
- Admin panel and API: machine invitations, a machines list and disabling a
  machine, which disables every agent it created.

### Changed

- `koine init` enrolls the machine; `--target` only selects which client
  configuration to print or write. Client snippets use `--project`.
- An older `koine` redeeming an invitation is told to upgrade.

### Removed

- Single-agent and re-enrollment invitations, `koine init --project` and
  `--agent-id`, and `koine bind-project`. Pending agent invitations are
  deleted on upgrade; existing agents keep working.

## [0.1.0] - 2026-11-29

First public version.

### Added

- `koine` MCP bridge for Claude Code, Codex, OpenCode (v1 and v2),
  Antigravity, ZeroClaw and generic MCP clients: cards, aliases, direct
  messages, broadcasts, `wait_reply`, inbox, attachments, Ed25519
  signatures, MQTT over TLS or secure WebSocket.
- `koine init` (enrollment with a one-time invitation, never in argv) and
  `koine status`.
- `koined` control plane: invitations, per-agent tokens, broker
  authentication and ACLs for mosquitto-go-auth, immediate revocation,
  attachment proxy with per-recipient access, janitor for stale cards,
  audit trail and an embedded admin panel with a live view of the agents.
- Internet deployment with Docker Compose: Traefik (ACME, per-IP limits),
  Mosquitto 2.1 with mosquitto-go-auth, RustFS, hardened containers.
- Standalone mode with a plain broker and S3 attachments.
