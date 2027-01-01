#!/bin/sh
# A koined of this tree on 127.0.0.1 with an invented week in it, for the
# panel's checks against the real API (check.mjs):
#
#   sh scripts/panel-week/start.sh DIR [--clear-days-ago N]
#
# DIR is wiped. Public port 18180, internal 18181; admin / week-admin-password
# with the dev second factor. KOINED_BIN picks the binary (default: a
# release build of this tree). Stop it with: kill "$(cat DIR/pid)".
set -eu
dir=${1:?usage: start.sh DIR [--clear-days-ago N]}
shift
here=$(cd "$(dirname "$0")" && pwd)
bin=${KOINED_BIN:-$here/../../${CARGO_TARGET_DIR:-target}/release/koined}
[ -x "$bin" ] || { echo "no koined at $bin: cargo build --release -p koined" >&2; exit 1; }
rm -rf "$dir"
mkdir -p "$dir"
umask 077
for f in internal s3a s3s; do echo x >"$dir/$f"; done
echo week-admin-password >"$dir/admin"
echo JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP >"$dir/totp"
run() {
	KOINED_DB="$dir/koined.db" KOINED_PUBLIC_LISTEN=127.0.0.1:18180 KOINED_INTERNAL_LISTEN=127.0.0.1:18181 \
		KOINED_PUBLIC_BROKER_URL=mqtts://bus.example.com:8883 KOINED_PUBLIC_API_URL=http://localhost:18190 \
		KOINED_BROKER_HOST=127.0.0.1 KOINED_BROKER_PORT=1 KOINED_INTERNAL_PASSWORD_FILE="$dir/internal" \
		KOINED_S3_ENDPOINT=${KOINED_S3:-http://127.0.0.1:1} KOINED_S3_ACCESS_KEY_FILE="$dir/s3a" KOINED_S3_SECRET_KEY_FILE="$dir/s3s" \
		KOINED_ADMIN_PASSWORD_FILE="$dir/admin" KOINED_ADMIN_TOTP_SECRET_FILE="$dir/totp" KOINED_CONFIRMATIONS=full \
		"$bin" >>"$dir/log" 2>&1 &
	echo $! >"$dir/pid"
	i=0
	while [ "$i" -lt 60 ]; do
		if curl -fsS -m 1 http://127.0.0.1:18181/healthz >/dev/null 2>&1; then return 0; fi
		sleep 0.5
		i=$((i + 1))
	done
	cat "$dir/log" >&2
	exit 1
}
# Once to make the tables, then the week, then for good.
run
kill "$(cat "$dir/pid")"
sleep 1
python3 "$here/seed.py" "$dir/koined.db" "$@"
run
echo "koined on 127.0.0.1:18180, pid $(cat "$dir/pid")"
