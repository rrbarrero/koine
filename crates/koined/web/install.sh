#!/bin/sh
# Installs koine, the bus client, from its GitHub release: the version of
# the bus that serves this script, checked against its sha256.
#
#   curl -fsSL https://bus.example.com/install.sh | sh
#
# KOINE_VERSION picks another release (v0.22.0); KOINE_INSTALL_DIR another
# directory (default ~/.local/bin).
set -eu

repo="https://github.com/rrbarrero/koine"
version="${KOINE_VERSION:-v@VERSION@}"
dir="${KOINE_INSTALL_DIR:-$HOME/.local/bin}"

fail() {
  printf 'koine: %s\n' "$1" >&2
  exit 1
}

os=$(uname -s)
arch=$(uname -m)
case "$os/$arch" in
  Linux/x86_64 | Linux/amd64) target=x86_64-unknown-linux-musl ;;
  Linux/aarch64 | Linux/arm64) target=aarch64-unknown-linux-musl ;;
  Darwin/arm64) target=aarch64-apple-darwin ;;
  *) fail "no ready-made koine for $os $arch. Build it with Rust: cargo install --locked --git $repo koine" ;;
esac

command -v curl >/dev/null || fail "curl is needed"
command -v tar >/dev/null || fail "tar is needed"
if command -v sha256sum >/dev/null; then
  check="sha256sum -c"
elif command -v shasum >/dev/null; then
  check="shasum -a 256 -c"
else
  fail "sha256sum or shasum is needed to check the download"
fi

name="koine-$version-$target"
url="$repo/releases/download/$version/$name.tar.gz"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

printf 'Downloading koine %s for %s\n' "$version" "$target"
curl -fsSL "$url" -o "$tmp/$name.tar.gz" \
  || fail "could not download $url (the release may not have this platform yet). Build it with Rust: cargo install --locked --git $repo --tag $version koine"
curl -fsSL "$url.sha256" -o "$tmp/$name.tar.gz.sha256" || fail "could not download $url.sha256"
(cd "$tmp" && $check "$name.tar.gz.sha256" >/dev/null) || fail "the download does not match its sha256"
tar -xzf "$tmp/$name.tar.gz" -C "$tmp"

mkdir -p "$dir"
cp "$tmp/$name/koine" "$dir/koine.new"
chmod 0755 "$dir/koine.new"
mv -f "$dir/koine.new" "$dir/koine"
printf 'Installed %s\n' "$dir/koine"

case ":$PATH:" in
  *":$dir:"*) ;;
  *) printf 'Add it to your PATH, for example in ~/.profile:\n  export PATH="%s:$PATH"\n' "$dir" ;;
esac
