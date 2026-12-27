#!/usr/bin/env bash
# Writes latest.json, which tells the app what this release is and where its
# signed downloads are, one for each kind of install it can update.
#
#   scripts/release/updater-manifest.sh <full-version> <tag> <assets-dir>
#
# <full-version> is the version the app is told (0.2.0-rc.1 for a release
# candidate); the downloads are named after the plain version in Cargo.toml.
# Every download and its .sig must be in <assets-dir>; the file is written
# there too.
set -euo pipefail
cd "$(dirname "$0")/../.."

full=${1:?usage: updater-manifest.sh <full-version> <tag> <assets-dir>}
tag=${2:?usage: updater-manifest.sh <full-version> <tag> <assets-dir>}
dir=${3:?usage: updater-manifest.sh <full-version> <tag> <assets-dir>}
version=$(scripts/release/check-version.sh "$tag")
base="https://github.com/garbit/rox-the-ripper/releases/download/$tag"

# The app looks for "<os>-<arch>-<kind of install>" first, then "<os>-<arch>".
# A plain .deb or .rpm install updates from a package of its own kind; a
# Linux install of no known kind is taken for an AppImage.
entries=(
  "darwin-aarch64 RoxTheRipper_${version}_macos-universal.app.tar.gz"
  "darwin-aarch64-app RoxTheRipper_${version}_macos-universal.app.tar.gz"
  "darwin-x86_64 RoxTheRipper_${version}_macos-universal.app.tar.gz"
  "darwin-x86_64-app RoxTheRipper_${version}_macos-universal.app.tar.gz"
  "windows-x86_64 RoxTheRipper_${version}_windows-x64-setup.exe"
  "windows-x86_64-nsis RoxTheRipper_${version}_windows-x64-setup.exe"
  "linux-x86_64 RoxTheRipper_${version}_linux-x86_64.AppImage"
  "linux-x86_64-appimage RoxTheRipper_${version}_linux-x86_64.AppImage"
  "linux-x86_64-deb RoxTheRipper_${version}_linux-amd64.deb"
  "linux-x86_64-rpm RoxTheRipper_${version}_linux-x86_64.rpm"
  "linux-aarch64 RoxTheRipper_${version}_linux-aarch64.AppImage"
  "linux-aarch64-appimage RoxTheRipper_${version}_linux-aarch64.AppImage"
  "linux-aarch64-deb RoxTheRipper_${version}_linux-arm64.deb"
  "linux-aarch64-rpm RoxTheRipper_${version}_linux-aarch64.rpm"
)

platforms=()
for entry in "${entries[@]}"; do
  target=${entry%% *}
  file=${entry#* }
  if [ ! -s "$dir/$file" ] || [ ! -s "$dir/$file.sig" ]; then
    echo "error: $file or its signature is missing from $dir" >&2
    exit 1
  fi
  platforms+=("$(jq -n --arg target "$target" --arg url "$base/$file" --rawfile sig "$dir/$file.sig" \
    '{($target): {url: $url, signature: ($sig | rtrimstr("\n"))}}')")
done

printf '%s\n' "${platforms[@]}" | jq -s \
  --arg version "$full" \
  --arg notes "https://github.com/garbit/rox-the-ripper/releases/tag/$tag" \
  --arg date "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  '{version: $version, notes: $notes, pub_date: $date, platforms: add}' > "$dir/latest.json"
echo "Wrote $dir/latest.json for version $full"
