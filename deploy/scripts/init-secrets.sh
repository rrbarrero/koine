#!/bin/sh
# Generates the production secrets once: random values in deploy/secrets,
# readable only by koined's user (UID 65532), and the RustFS keys in
# deploy/.env. Run from the repository root. No root needed: the ownership
# is set from a throwaway container, so any user who can run Docker can do it
# (rootless Docker included).
set -eu
dir="deploy/secrets"
env_file="deploy/.env"
helper="${KOINE_HELPER_IMAGE:-alpine:3.20}"
umask 077
mkdir -p "$dir"
touch "$env_file"
gen() { head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n'; }
get_env() { sed -n "s/^$1=//p" "$env_file" | tail -n 1; }

# The RustFS keys live in deploy/.env (readable by us) and are copied into
# the secret files koined reads.
access="$(get_env RUSTFS_ACCESS_KEY)"
secret="$(get_env RUSTFS_SECRET_KEY)"
[ -n "$access" ] || { access="koine$(gen | cut -c1-12)"; printf 'RUSTFS_ACCESS_KEY=%s\n' "$access" >> "$env_file"; }
[ -n "$secret" ] || { secret="$(gen)"; printf 'RUSTFS_SECRET_KEY=%s\n' "$secret" >> "$env_file"; }
chmod 600 "$env_file"

created=""
for name in internal_password admin_password s3_access s3_secret; do
  [ -e "$dir/$name" ] && continue
  case "$name" in
    s3_access) printf %s "$access" > "$dir/$name" ;;
    s3_secret) printf %s "$secret" > "$dir/$name" ;;
    *) gen > "$dir/$name" ;;
  esac
  created="$created $name"
done

if [ -n "$created" ]; then
  if [ "$(id -u)" -eq 0 ]; then
    chown 65532:65532 "$dir"/* && chmod 600 "$dir"/*
  else
    docker run --rm --network none -v "$PWD/$dir:/s" "$helper" \
      sh -c 'chown 65532:65532 /s/* && chmod 600 /s/*'
  fi
  echo "created secrets:$created"
fi
