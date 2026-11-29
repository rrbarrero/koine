#!/bin/sh
# Creates the attachments bucket and its 7-day expiry rule in RustFS.
# Idempotent. koined deletes expired attachments itself; this rule is the
# backstop for objects whose record is already gone.
set -eu
: "${RC_ENDPOINT:?}" "${RC_ACCESS:?}" "${RC_SECRET:?}" "${S3_BUCKET:?}"
EXPIRY_DAYS="${EXPIRY_DAYS:-7}"

for _ in $(seq 1 30); do
  if rc alias set koine "$RC_ENDPOINT" "$RC_ACCESS" "$RC_SECRET" >/dev/null 2>&1 \
     && rc bucket list koine >/dev/null 2>&1; then
    break
  fi
  sleep 1
done
rc bucket list koine >/dev/null

rc bucket create "koine/$S3_BUCKET" -p >/dev/null 2>&1 || true
rc bucket list koine | grep -q "$S3_BUCKET"
if ! rc bucket lifecycle rule list "koine/$S3_BUCKET" 2>/dev/null | grep -qi "expir"; then
  rc bucket lifecycle rule add "koine/$S3_BUCKET" --expiry-days "$EXPIRY_DAYS"
fi
echo "bucket $S3_BUCKET ready (expiry ${EXPIRY_DAYS}d)"
