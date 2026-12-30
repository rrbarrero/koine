# Contributing

Thanks for helping. Issues and pull requests are welcome; for larger changes,
open an issue first so we can agree on the approach.

## Setup

- Rust stable (edition 2024).
- Docker with Compose v2 for the end-to-end tests.

```sh
make check      # fmt, clippy (warnings are errors), tests, architecture rules
make test-e2e   # dev stack in Docker + end-to-end tests (needs ports 18443 free)
make dev-down   # stop the dev stack
make css        # rebuild the admin panel's stylesheet
```

A second stack can run beside the first one: `KOINE_E2E_PROJECT` (compose
project, default `koine-dev`), `KOINE_E2E_PORT` (default 18443) and
`KOINE_E2E_SUBNET` (three octets, default `10.247.30`) move it, for
`make dev-up`, `make test-e2e` and `make dev-down` alike; the e2e suites read
the same variables when they are built. `scripts/koine-check` uses them.

The admin panel (`crates/koined/web/`) is plain HTML and JavaScript styled
with Tailwind and [Basecoat](https://basecoatui.com) (shadcn/ui components
without React). `make css` builds `app.css` from `web/src/app.css` with the
standalone Tailwind CLI, downloaded once into `.tools/`; no Node is needed.
Commit the generated `app.css`: koined embeds it, and CI checks it is up to
date.

Every pull request must pass `make check`. CI also runs the end-to-end
tests, `cargo audit`, `shellcheck` and `make check-public`, which fails if
the repository or the commit metadata contain e-mail addresses or home
directories. Commit with a no-reply address.

## Architecture rules

The code follows a hexagonal layout:

- `koine-protocol` and `crates/koined/src/domain/` are pure. They do no I/O
  and do not depend on tokio, rmcp, rumqttc, reqwest, axum or SQLite.
  `make check-deps` enforces this.
- Use cases (`app/`) depend only on the domain and on the traits in
  `ports.rs`. Adapters implement those traits. `main.rs` only wires them.
- Identifiers are value objects validated when they are built
  (`Namespace`, `AgentId`, `AttachmentKey`…); avoid passing raw strings.
- Every new behavior comes with tests. Use cases are tested with doubles
  for clock, randomness and broker, and with SQLite in memory.

## Adding a client (`TargetAdapter`)

1. Add `crates/koine/src/adapters/targets/<client>.rs` implementing
   `TargetAdapter` (`crates/koine/src/ports.rs`): its `kind`, whether it
   receives pushed messages, which extra tools it exposes and how `push`
   delivers a message.
2. Add a `Target` value in `crates/koine/src/config.rs` and build the adapter
   in `targets::build`.
3. Add its configuration snippet to `crates/koine/src/cli/clients.rs`, and
   mirror it in `clientConfig` in `crates/koined/web/app.js` (the panel's
   wizard). Regenerate `examples/` with
   `KOINE_BLESS=1 cargo test -p koine examples`.
4. If you change an MCP tool, update its `description` and the `///` docs
   of its arguments: that is what the models read.

## Commit style

Short imperative subject with a scope (`feat(koined): …`, `fix(koine): …`)
and a body that says why.
