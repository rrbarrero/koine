#!/bin/sh
# Whether CI's check and e2e jobs must run: prints code=false only when
# every file changed from BASE to HEAD (since their merge base, so a push
# of several commits is judged whole) is under android/ or docs/, or a
# Markdown file. Nothing outside android/ reads those, and no code or test
# reads a .md. Any doubt (no BASE, a new branch, a commit not fetched, an
# empty diff) prints code=true. The hygiene job always runs.
#
#   sh scripts/ci-changes.sh BASE HEAD >> "$GITHUB_OUTPUT"
set -u
base=${1:-}
head=${2:-}

run_all() {
  echo "code=true"
  exit 0
}

case $base in
  '' | *[!0]*) ;;
  *) run_all ;; # all zeros: a new branch
esac
[ -n "$base" ] && [ -n "$head" ] || run_all
git cat-file -e "$base^{commit}" 2>/dev/null || run_all
git cat-file -e "$head^{commit}" 2>/dev/null || run_all
files=$(git diff --name-only --no-renames "$base...$head" 2>/dev/null) || run_all
[ -n "$files" ] || run_all
printf '%s\n' "$files" | while IFS= read -r file; do
  case $file in
    android/* | docs/* | *.md) ;;
    *) exit 1 ;;
  esac
done || run_all
echo "code=false"
