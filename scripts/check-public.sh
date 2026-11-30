#!/bin/sh
# Fails if tracked files or commit metadata carry private data: e-mail
# addresses or home directories. Private host names and addresses are
# listed (one extended regex per line) in .private-patterns, which is
# git-ignored so the list itself is never published.
set -eu
cd "$(git rev-parse --show-toplevel)"

status=0
report() {
  printf '%s\n' "$1" >&2
  status=1
}

# Allowed e-mail domains: placeholders, GitHub no-reply and bot addresses
# (noreply@github.com commits merges made on github.com).
allowed_mail='@(([A-Za-z0-9-]+\.)*example\.(com|org|net)|users\.noreply\.github\.com|noreply\.github\.com|anthropic\.com)$|^noreply@github\.com$'
files=$(git ls-files | grep -v '^scripts/check-public\.sh$' | grep -v '^Cargo\.lock$' | grep -v '^deploy/\.dev-certs/')

check() {
  pattern="$1"
  what="$2"
  hits=$(printf '%s\n' "$files" | xargs grep -nIE -- "$pattern" 2>/dev/null || true)
  if [ -n "$hits" ]; then
    report "$what:"
    report "$hits"
  fi
}

mails=$(printf '%s\n' "$files" | xargs grep -nIoE '[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}' 2>/dev/null \
  | grep -vE "$allowed_mail" || true)
if [ -n "$mails" ]; then
  report "e-mail addresses:"
  report "$mails"
fi
check '/home/[a-z][a-z0-9_-]*/|/Users/[A-Za-z][A-Za-z0-9._-]*/' "home directories"

if [ -f .private-patterns ]; then
  while IFS= read -r pattern; do
    [ -n "$pattern" ] || continue
    check "$pattern" "private pattern"
  done < .private-patterns
fi

# Optional revisions select the histories whose commit metadata we check.
commit_emails=$(git log --format='%ae%n%ce' "$@" --)
authors=$(printf '%s\n' "$commit_emails" | sort -u | grep -vE "$allowed_mail" || true)
if [ -n "$authors" ]; then
  report "commit author or committer e-mails outside the allowed domains:"
  report "$authors"
fi

[ "$status" -eq 0 ] && echo "public check OK"
exit "$status"
