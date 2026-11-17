#!/usr/bin/env bash
# Lists every file a release must have, one name per line. The release
# workflow refuses to publish unless the built files match this list exactly.
set -euo pipefail
version=${1:?usage: expected-assets.sh <version>}
cat <<EOF
RoxTheRipper_${version}_linux-aarch64.AppImage
RoxTheRipper_${version}_linux-aarch64.rpm
RoxTheRipper_${version}_linux-amd64.deb
RoxTheRipper_${version}_linux-arm64.deb
RoxTheRipper_${version}_linux-x86_64.AppImage
RoxTheRipper_${version}_linux-x86_64.rpm
RoxTheRipper_${version}_macos-universal.dmg
RoxTheRipper_${version}_windows-x64-setup.exe
SHA256SUMS
rox-cli_${version}_linux-aarch64.tar.gz
rox-cli_${version}_linux-x86_64.tar.gz
rox-cli_${version}_macos-universal.tar.gz
rox-cli_${version}_windows-x64.zip
EOF
