#!/usr/bin/env bash
set -euo pipefail

# Compose bind mounts are resolved by the host daemon. Run from the same
# workspace path the daemon sees, using the host loopback for the E2E client.
workspace=$(docker inspect --format '{{json .Mounts}}' "$HOSTNAME" |
  jq -er --arg path "$GITHUB_WORKSPACE" '
    map(select(.Destination as $mount | $path == $mount or ($path | startswith($mount + "/"))))
    | max_by(.Destination | length)
    | .Destination as $mount
    | .Source + ($path | ltrimstr($mount))
  ')
image=$(docker inspect --format '{{.Image}}' "$HOSTNAME")

docker run --rm --network host \
  --mount "type=bind,source=$workspace,target=$workspace" \
  --mount type=bind,source=/var/run/docker.sock,target=/var/run/docker.sock \
  --workdir "$workspace/source" \
  --env "CARGO_HOME=$workspace/.cargo" \
  --env "RUSTUP_HOME=$workspace/.rustup" \
  --env CARGO_TERM_COLOR \
  --env KOINE_E2E_CLEANUP \
  "$image" bash -euo pipefail -c '
    export PATH="$CARGO_HOME/bin:$PATH"
    trap "make dev-down" EXIT
    if ! make test-e2e DEV_BUILD_NETWORK=host; then
      make dev-logs
      exit 1
    fi
  '
