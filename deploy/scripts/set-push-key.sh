#!/bin/sh
# Installs the JSON key of the Google service account that sends
# notifications (Firebase Cloud Messaging) as deploy/secrets/fcm_key,
# readable only by koined's user (UID 65532). Then: make deploy.
#
#   deploy/scripts/set-push-key.sh key.json
#
# Run from the repository root. Needs no root: like init-secrets.sh, a
# throwaway container sets the ownership.
set -eu
key="${1:?usage: set-push-key.sh <service account key.json>}"
dir="deploy/secrets"
helper="${KOINE_HELPER_IMAGE:-alpine:3.20}"

[ -f deploy/docker-compose.yml ] || { echo "run it from the repository root" >&2; exit 1; }
[ -f "$key" ] || { echo "no such file: $key" >&2; exit 1; }
if ! grep -q '"private_key"' "$key" || ! grep -q '"service_account"' "$key"; then
  echo "$key is not the JSON key of a service account" >&2
  exit 1
fi

umask 077
mkdir -p "$dir"
# The key goes in through stdin: it never shows in a command line.
docker run --rm -i --network none -v "$PWD/$dir:/s" "$helper" \
  sh -c 'umask 077 && cat > /s/fcm_key.new && chown 65532:65532 /s/fcm_key.new && mv /s/fcm_key.new /s/fcm_key' < "$key"
echo "key installed; run make deploy, then delete $key"
