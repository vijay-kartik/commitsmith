#!/bin/sh
# Install smith (Commitsmith) from GitHub Releases on Linux or macOS.
#
#   curl -fsSL https://raw.githubusercontent.com/vijay-kartik/commitsmith/main/install/install.sh | sh
#
# Settings (environment variables):
#   SMITH_VERSION      version to install, for example 0.1.0 (default: the latest release)
#   SMITH_INSTALL_DIR  where to put the binary (default: ~/.local/bin)
set -eu

REPO="vijay-kartik/commitsmith"
BASE_URL="${SMITH_BASE_URL:-https://github.com/$REPO/releases}"
INSTALL_DIR="${SMITH_INSTALL_DIR:-$HOME/.local/bin}"

say() { printf 'smith-install: %s\n' "$*" >&2; }
die() { say "$*"; exit 1; }
need() { command -v "$1" > /dev/null 2>&1 || die "this script needs $1"; }

need curl
need tar
need uname

case "$(uname -s)" in
  Linux) os="unknown-linux-musl" ;;
  Darwin) os="apple-darwin" ;;
  *) die "unsupported system $(uname -s); on Windows use install.ps1" ;;
esac
case "$(uname -m)" in
  x86_64 | amd64) arch="x86_64" ;;
  aarch64 | arm64) arch="aarch64" ;;
  *) die "unsupported CPU $(uname -m)" ;;
esac
# An Intel shell on an Apple Silicon Mac still gets the native binary.
if [ "$os" = "apple-darwin" ] && [ "$arch" = "x86_64" ] &&
  [ "$(sysctl -n sysctl.proc_translated 2> /dev/null || echo 0)" = "1" ]; then
  arch="aarch64"
fi
target="$arch-$os"

version="${SMITH_VERSION:-}"
if [ -z "$version" ]; then
  latest="$(curl -fsSLI -o /dev/null -w '%{url_effective}' "$BASE_URL/latest")" ||
    die "could not find the latest release at $BASE_URL"
  version="${latest##*/}"
fi
version="${version#v}"
[ -n "$version" ] && [ "$version" != "latest" ] || die "could not find the latest release at $BASE_URL"

name="smith-$version-$target"
url="$BASE_URL/download/v$version/$name.tar.gz"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

say "downloading smith $version for $target"
if ! curl -fsSL "$url" -o "$tmp/$name.tar.gz"; then
  if [ "$target" = "x86_64-apple-darwin" ]; then
    die "download failed: $url (this release may have no Intel Mac build; try SMITH_VERSION=0.2.0, or cargo install commitsmith)"
  fi
  die "download failed: $url"
fi
curl -fsSL "$url.sha256" -o "$tmp/$name.tar.gz.sha256" || die "download failed: $url.sha256"

expected="$(cut -d' ' -f1 < "$tmp/$name.tar.gz.sha256")"
if command -v sha256sum > /dev/null 2>&1; then
  actual="$(sha256sum "$tmp/$name.tar.gz" | cut -d' ' -f1)"
else
  actual="$(shasum -a 256 "$tmp/$name.tar.gz" | cut -d' ' -f1)"
fi
[ "$expected" = "$actual" ] || die "checksum mismatch for $name.tar.gz"

tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
mkdir -p "$INSTALL_DIR"
cp "$tmp/$name/smith" "$INSTALL_DIR/smith.tmp"
chmod 755 "$INSTALL_DIR/smith.tmp"
mv -f "$INSTALL_DIR/smith.tmp" "$INSTALL_DIR/smith"
say "installed $INSTALL_DIR/smith"

case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *) say "add $INSTALL_DIR to your PATH to run smith" ;;
esac
"$INSTALL_DIR/smith" --version
