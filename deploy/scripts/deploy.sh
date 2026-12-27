#!/bin/sh
# Deploys (or redeploys) the production stack on this server: secrets once,
# domain and ACME e-mail in deploy/.env, then build and start everything and
# wait until it is healthy. Safe to run again: it keeps existing secrets.
# Needs no root: only a user who can run Docker.
#
#   deploy/scripts/deploy.sh [--domain bus.example.com] [--email you@example.com]
#
# Run from the repository root.
set -eu

usage() {
  echo "usage: $0 [--domain DOMAIN] [--email EMAIL]" >&2
  exit 2
}

domain=""
email=""
while [ $# -gt 0 ]; do
  case "$1" in
    --domain) [ $# -ge 2 ] || usage; domain="$2"; shift 2 ;;
    --email) [ $# -ge 2 ] || usage; email="$2"; shift 2 ;;
    *) usage ;;
  esac
done

[ -f deploy/docker-compose.yml ] || { echo "run it from the repository root" >&2; exit 1; }

case "$domain" in
  *[!A-Za-z0-9.-]*) echo "invalid domain: $domain" >&2; exit 1 ;;
esac
case "$email" in
  *[[:space:]]*|*\|*) echo "invalid e-mail: $email" >&2; exit 1 ;;
esac

command -v docker >/dev/null || { echo "docker is not installed" >&2; exit 1; }
docker info >/dev/null 2>&1 || {
  echo "cannot talk to Docker: start it, or add your user to the docker group (then log in again)" >&2
  exit 1
}
docker compose version >/dev/null 2>&1 || { echo "the docker compose plugin is missing" >&2; exit 1; }

sh deploy/scripts/init-secrets.sh

env_file="deploy/.env"
# Sets KEY=VALUE in deploy/.env, replacing an existing line.
set_env() {
  tmp="$env_file.tmp"
  (umask 077; grep -v "^$1=" "$env_file" > "$tmp" || true)
  printf '%s=%s\n' "$1" "$2" >> "$tmp"
  mv "$tmp" "$env_file"
}
get_env() { sed -n "s/^$1=//p" "$env_file" | tail -n 1; }

[ -z "$domain" ] || set_env KOINE_DOMAIN "$domain"
[ -z "$email" ] || set_env ACME_EMAIL "$email"
domain="$(get_env KOINE_DOMAIN)"
[ -n "$domain" ] || { echo "no domain yet: pass --domain bus.example.com (or DOMAIN=... with make)" >&2; exit 1; }
[ -n "$(get_env ACME_EMAIL)" ] || echo "warning: no ACME e-mail; Let's Encrypt will not warn you before a certificate expires" >&2

set -- -f deploy/docker-compose.yml
# Notifications to devices, once their key is installed (make push-key).
[ ! -e deploy/secrets/fcm_key ] || set -- "$@" -f deploy/docker-compose.push.yml
docker compose "$@" --env-file "$env_file" up -d --build --wait --remove-orphans

echo
echo "koine is up: https://$domain/"
echo "Sign in as admin; the password: make admin-password"
