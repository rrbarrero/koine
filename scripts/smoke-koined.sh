#!/bin/sh
# Starts a koined binary with a minimal config and fails unless it answers
# /healthz on its internal port. Attachments are on, so koined builds its
# S3 client at start (nothing listens on the endpoint: the client is only
# built, never used). No broker: koined keeps retrying it and still serves.
#
#   sh scripts/smoke-koined.sh target/release/koined
set -eu

bin=${1:?usage: smoke-koined.sh <koined binary>}
port=${SMOKE_KOINED_PORT:-18181}
wait_secs=${SMOKE_KOINED_WAIT:-30}

dir=$(mktemp -d)
pid=
# shellcheck disable=SC2329 # called by the trap below
cleanup() {
	if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || true; fi
	rm -rf "$dir"
}
trap cleanup EXIT INT TERM

umask 077
for f in internal-password s3-access-key s3-secret-key; do
	echo smoke >"$dir/$f"
done

KOINED_DB="$dir/koined.db" \
	KOINED_PUBLIC_LISTEN="127.0.0.1:$((port - 1))" \
	KOINED_INTERNAL_LISTEN="127.0.0.1:$port" \
	KOINED_PUBLIC_BROKER_URL=mqtts://bus.example.com:8883 \
	KOINED_PUBLIC_API_URL=https://bus.example.com \
	KOINED_BROKER_HOST=127.0.0.1 \
	KOINED_BROKER_PORT=1 \
	KOINED_INTERNAL_PASSWORD_FILE="$dir/internal-password" \
	KOINED_S3_ENDPOINT=http://127.0.0.1:1 \
	KOINED_S3_ACCESS_KEY_FILE="$dir/s3-access-key" \
	KOINED_S3_SECRET_KEY_FILE="$dir/s3-secret-key" \
	"$bin" >"$dir/log" 2>&1 &
pid=$!

i=0
while [ "$i" -lt "$wait_secs" ]; do
	if ! kill -0 "$pid" 2>/dev/null; then
		echo "koined exited during start:" >&2
		cat "$dir/log" >&2
		exit 1
	fi
	if curl -fsS -m 2 "http://127.0.0.1:$port/healthz" >/dev/null 2>&1; then
		echo "koined is healthy: $bin"
		exit 0
	fi
	sleep 1
	i=$((i + 1))
done

echo "koined did not answer /healthz within ${wait_secs}s:" >&2
cat "$dir/log" >&2
exit 1
