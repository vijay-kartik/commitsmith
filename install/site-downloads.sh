#!/usr/bin/env bash
# Add the Windows downloads to the website, for networks that block github.com.
#
# Usage: GH_TOKEN=... install/site-downloads.sh <site-dir> [owner/repo]
#
# Copies the Windows archive and checksum of every published stable release into <site-dir>, in the
# layout install.ps1 reads:
#   install.ps1
#   latest.txt                       the latest version, for example 0.2.0
#   download/v<version>/<archive>    and <archive>.sha256
#   download/smith-windows-x64.zip   the latest archive, under a name that never changes
# Old versions stay available, so a cached latest.txt never points at a missing file.
set -euo pipefail

site="$1"
repo="${2:-vijay-kartik/commitsmith}"
target="x86_64-pc-windows-msvc"

latest="$(gh api "repos/$repo/releases/latest" --jq .tag_name)"
tags="$(gh api "repos/$repo/releases?per_page=100" --jq '.[] | select((.draft or .prerelease) | not) | .tag_name')"

for tag in $tags; do
  zip="smith-${tag#v}-$target.zip"
  dir="$site/download/$tag"
  mkdir -p "$dir"
  for file in "$zip" "$zip.sha256"; do
    curl -fsSL --retry 3 -o "$dir/$file" "https://github.com/$repo/releases/download/$tag/$file"
  done
  (cd "$dir" && sha256sum -c "$zip.sha256")
done

cp "$site/download/$latest/smith-${latest#v}-$target.zip" "$site/download/smith-windows-x64.zip"
echo "${latest#v}" > "$site/latest.txt"
cp "$(dirname "$0")/install.ps1" "$site/install.ps1"
