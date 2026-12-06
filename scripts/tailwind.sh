#!/bin/sh
# Builds the admin panel's stylesheet with the standalone Tailwind CLI
# (no Node). The binary is downloaded once into .tools/ and checked
# against the hashes pinned below.
#   scripts/tailwind.sh            write crates/koined/web/app.css
#   scripts/tailwind.sh --check    fail if app.css is out of date
set -eu
cd "$(git rev-parse --show-toplevel)"

version=4.3.5
case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) asset=tailwindcss-linux-x64 sum=e47695cee3f0d90623a91f3939b08bdee610eb5ad99340adff9d4145b284d6cc ;;
  Linux-aarch64 | Linux-arm64) asset=tailwindcss-linux-arm64 sum=ffcd0d21dbd7c605dc12743ff0c0b47debc963c86b399674084c1c8f2c96ecad ;;
  Darwin-arm64) asset=tailwindcss-macos-arm64 sum=f3f4f5d1727e2b693b8f1c9a1492b5dd87008c86ea286bee1589cb458e6235fc ;;
  Darwin-x86_64) asset=tailwindcss-macos-x64 sum=a63702686a3ed048b3135d84a73be49ea9d47f880c9b20e54b3ef60934ad8cdf ;;
  *) echo "no Tailwind binary for $(uname -s) $(uname -m)" >&2; exit 1 ;;
esac

bin=".tools/tailwindcss-$version"
if [ ! -x "$bin" ]; then
  mkdir -p .tools
  curl -fsSL -o "$bin.part" "https://github.com/tailwindlabs/tailwindcss/releases/download/v$version/$asset"
  if command -v sha256sum >/dev/null; then got=$(sha256sum "$bin.part" | cut -d' ' -f1)
  else got=$(shasum -a 256 "$bin.part" | cut -d' ' -f1); fi
  if [ "$got" != "$sum" ]; then rm -f "$bin.part"; echo "checksum mismatch for $asset" >&2; exit 1; fi
  chmod +x "$bin.part"
  mv "$bin.part" "$bin"
fi

web=crates/koined/web
# Tailwind 4.3.5 on Linux x86_64 now and then drops a few declarations
# (measured: 2 of 15 builds of the same input differed, each in a different
# place). Write only a stylesheet that two builds in a row agree on, and
# accept app.css if any of a few builds matches it.
tries=5
build() {
  "$bin" -i "$web/src/app.css" -o "$1" --minify 2>/dev/null
}
prev=$(mktemp)
cur=$(mktemp)
trap 'rm -f "$prev" "$cur"' EXIT
if [ "${1:-}" = --check ]; then
  i=0
  while [ "$i" -lt "$tries" ]; do
    build "$cur"
    if cmp -s "$cur" "$web/app.css"; then
      echo "app.css is up to date"
      exit 0
    fi
    i=$((i + 1))
  done
  echo "$web/app.css is out of date: run make css" >&2
  exit 1
fi
build "$prev"
i=0
while [ "$i" -lt "$tries" ]; do
  build "$cur"
  if cmp -s "$prev" "$cur"; then
    cp "$cur" "$web/app.css"
    exit 0
  fi
  cp "$cur" "$prev"
  i=$((i + 1))
done
echo "Tailwind gave a different stylesheet on every build; try again" >&2
exit 1
