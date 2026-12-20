#!/bin/sh
# Installs promptpad on macOS and Linux, as both `promptpad` and the short name `pp`.
#   curl -fsSL https://snyype.github.io/promptpad/install.sh | sh
# Installs to ~/.promptpad/bin (override with PP_INSTALL_DIR) and adds it to your PATH.
set -eu

REPO="snyype/promptpad"
DIR="${PP_INSTALL_DIR:-$HOME/.promptpad/bin}"

fail() { echo "promptpad install: $*" >&2; exit 1; }

os=$(uname -s)
arch=$(uname -m)
case "$os" in
  Linux) os_t="unknown-linux-musl" ;;
  Darwin) os_t="apple-darwin" ;;
  MINGW* | MSYS* | CYGWIN*)
    fail "on Windows, run this in PowerShell instead:  irm https://snyype.github.io/promptpad/install.ps1 | iex" ;;
  *) fail "there is no prebuilt promptpad for $os. Build it with: cargo install --git https://github.com/$REPO" ;;
esac
case "$arch" in
  x86_64 | amd64) arch_t="x86_64" ;;
  arm64 | aarch64) arch_t="aarch64" ;;
  *) fail "there is no prebuilt promptpad for $arch. Build it with: cargo install --git https://github.com/$REPO" ;;
esac

asset="pp-${arch_t}-${os_t}.tar.gz"
url="https://github.com/$REPO/releases/latest/download/$asset"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

fetch() {
  if command -v curl >/dev/null 2>&1; then curl -fsSL "$1" -o "$2"
  elif command -v wget >/dev/null 2>&1; then wget -qO "$2" "$1"
  else fail "needs curl or wget"; fi
}

echo "Downloading $asset"
fetch "$url" "$tmp/$asset" || fail "download failed: $url"
fetch "$url.sha256" "$tmp/$asset.sha256" || fail "checksum download failed"

expected=$(cut -d' ' -f1 < "$tmp/$asset.sha256" | tr -d '*')
if command -v sha256sum >/dev/null 2>&1; then actual=$(sha256sum "$tmp/$asset" | cut -d' ' -f1)
else actual=$(shasum -a 256 "$tmp/$asset" | cut -d' ' -f1); fi
[ "$expected" = "$actual" ] || fail "checksum mismatch, nothing was installed"

tar -xzf "$tmp/$asset" -C "$tmp"
mkdir -p "$DIR"
mv -f "$tmp/pp" "$DIR/pp.new"
chmod 755 "$DIR/pp.new"
mv -f "$DIR/pp.new" "$DIR/pp"
# `promptpad` is a link to `pp`, so updating one updates both.
ln -sf pp "$DIR/promptpad"
echo "Installed promptpad $("$DIR/pp" --version) to $DIR"

case ":$PATH:" in
  *":$DIR:"*) ;;
  *)
    line="export PATH=\"$DIR:\$PATH\""
    case "${SHELL:-}" in
      */zsh) rc="$HOME/.zshrc" ;;
      */bash) if [ "$os" = "Darwin" ]; then rc="$HOME/.bash_profile"; else rc="$HOME/.bashrc"; fi ;;
      */fish) rc="" ;;
      *) rc="$HOME/.profile" ;;
    esac
    if [ -z "$rc" ]; then
      fish -c "fish_add_path '$DIR'" >/dev/null 2>&1 || true
      echo "Added $DIR to your fish PATH."
    elif ! grep -qs "$DIR" "$rc"; then
      printf '\n# promptpad\n%s\n' "$line" >> "$rc"
      echo "Added $DIR to your PATH in $rc. Open a new terminal, or run: $line"
    fi
    ;;
esac
echo "Start it with: promptpad   (or the short name: pp)"
