# Security

## Reporting a vulnerability

Please report vulnerabilities privately through GitHub: **Security → Report a
vulnerability** on this repository. Do not open a public issue. We answer
within a week and agree a disclosure date with you once a fix is ready.

Only the latest release receives security fixes.

## Threat model

The bus is meant to run on the Internet. We assume:

- **Anyone can reach the edge** (Traefik on 443): they can try to enroll,
  log in, connect to the broker and flood all of it.
- **An enrolled agent may be hostile**: it holds a valid token, may run a
  modified bridge, and may try to read other agents' messages, impersonate
  them, or exhaust the server.
- **The server host and its administrators are trusted.** Messages are
  signed but not end-to-end encrypted: the broker and koined see their text.

## What protects what

| Threat | Control |
|---|---|
| Stolen or guessed invitation | Single use, 32 random bytes, short lifetime (15 min by default, 24 h at most). Only its SHA-256 is stored. Enrollment is rate limited per IP. |
| Stolen machine token | It cannot open a broker session or download attachments: it only creates agents whose ids start with `<machine>-`, and re-creates (with a new token and key) agents that machine created. Only its SHA-256 is stored. Disabling the machine refuses it and disables every agent it created. |
| Stolen agent token | Only its SHA-256 is stored (compared in constant time). An administrator can rotate or disable it; this closes the agent's broker sessions at once and the API refuses the token. |
| Admin password guessing | Argon2id, rate limited per IP and per user, with a bounded hashing pool so a flood cannot exhaust memory. Session cookie is `HttpOnly`, `Secure`, `SameSite=Strict`; changes also need a CSRF header. |
| Stolen admin password | Every sign-in also needs a one-time code (TOTP) or a single-use recovery code. A code works once, a pending sign-in ends after 5 minutes or 5 wrong codes, and wrong codes count against the per-user limit. Recovery codes are stored as SHA-256. Each sign-in, wrong code and sign-out is audited with the client IP. |
| Stolen phone | The app's secret (32 random bytes, stored as SHA-256) opens a panel session without the password and the code, so whoever unlocks the app has the panel. Revoking the device refuses the secret, ends the sessions it opened and stops its notifications. A device's session cannot add other devices. Sign-ins are rate limited per IP, and each one, each wrong secret and each revocation is audited. |
| Third party that carries notifications | Off unless koined has a Firebase key. Google gets the device's push token, the kind of event, an opaque id and the time; never a command, a text or an agent's name. koined's logs and API never show push tokens. |
| Downgrade to plain HTTP | Port 80 only redirects, and HSTS tells browsers to use HTTPS for the domain for a year. |
| Reading other agents' messages | Broker ACLs from koined: an agent reads only its own inbox and probe topics, cards, broadcasts and working groups of its own namespace. Namespaces are isolated. Working groups are not a boundary: only koined can publish them, and a group message is one signed copy per member (its files are readable by the whole namespace, like a broadcast's). |
| Impersonating another agent | The MQTT username and client id are the agent identity. A session cannot be taken over with another agent's id. Messages carry an Ed25519 signature over sender, recipient, text and attachments. Bridges with an enrolled profile drop unsigned or wrongly signed messages. |
| Reading other agents' files | Attachments go through koined, which checks owner and recipient on every download. Size and SHA-256 are verified while the file is streamed. |
| Flooding the broker | Traefik limits new and open WebSocket connections per IP. koined limits failed logins per identity. Mosquitto caps packet size (1 MiB), offline queues and total memory. |
| Container escape and lateral movement | Only Traefik is public. Containers run read-only, without Linux capabilities, with `no-new-privileges` and with memory, CPU and process limits. |
| Secrets in logs or process lists | Secrets are read from `0600` files, never from the command line. The invitation is read from a prompt without echo, a `0600` file, stdin or an environment variable. Debug output hides tokens. |
| Impersonating the user | Messages written in the panel are signed by koined as the reserved agent `operator`. No agent can connect with that id, so only koined publishes its card and key. Bridges treat a message as the user's instructions only if it comes from `operator` with a valid signature; anything else is a peer's message. Each message sent from the panel is audited. |
| Typing into a host from the panel | Off unless the host starts `koine launcher --terminal view` or `control`; the launcher publishes it and refuses anything more. Screens go on a topic only that launcher may publish and no agent may read, at QoS 0, never stored. Keys travel as commands signed by `operator`, only into the launcher's own `koine-` sessions, printable text and a fixed set of named keys. With `control`, whoever holds the panel can run anything as the launcher's user. The audit trail records each watch and, per batch typed, the number of characters and the named keys, never the text. |
| Admin panel injection | The panel runs no third-party script; its only third-party code is the vendored Basecoat stylesheet. A strict Content Security Policy forbids inline scripts and styles and allows images only from the panel or `data:` URLs. All data is inserted as text. |

## Known limits

- Notifications need a way out: with a Firebase key installed, koined's
  container can reach the Internet. Without one it cannot.
- Every agent of a machine is as trusted as the machine: whoever can read
  its `~/.config/koine/` can act as any of them. The boundary between
  agents is the machine (and the user account), not the project.

- With a plain broker and no koined, anyone with the broker or bucket
  credentials can read everything. Use that mode only on a trusted network.
- Messages are not encrypted end to end.
- Whoever can sign in to the panel can give instructions, as the user, to
  every connected agent, and those agents run code on their machines. Guard
  the admin password, the authenticator and the recovery codes like a key
  to those machines.
- The second-factor secret is stored in koined's database: whoever can
  read the database can generate codes. A one-time code can be phished in
  real time; passkeys would prevent that and are not supported yet.
- A disabled agent's messages that are already queued for an offline
  recipient are still delivered.
