#!/usr/bin/env bash
# Lists every file a release must have, one name per line. The release
# workflow refuses to publish unless the built files match this list exactly.
set -euo pipefail
version=${1:?usage: expected-assets.sh <version>}
# Sorted as the release workflow lists the built files.
LC_ALL=C sort <<EOF
RoxTheRipper_${version}_linux-aarch64.AppImage
RoxTheRipper_${version}_linux-aarch64.rpm
RoxTheRipper_${version}_linux-amd64.deb
RoxTheRipper_${version}_linux-arm64.deb
RoxTheRipper_${version}_linux-x86_64.AppImage
RoxTheRipper_${version}_linux-x86_64.rpm
RoxTheRipper_${version}_macos-universal.dmg
RoxTheRipper_${version}_windows-x64-setup.exe
SHA256SUMS
latest.json
RoxTheRipper_${version}_linux-aarch64.AppImage.sig
RoxTheRipper_${version}_linux-aarch64.rpm.sig
RoxTheRipper_${version}_linux-amd64.deb.sig
RoxTheRipper_${version}_linux-arm64.deb.sig
RoxTheRipper_${version}_linux-x86_64.AppImage.sig
RoxTheRipper_${version}_linux-x86_64.rpm.sig
RoxTheRipper_${version}_macos-universal.app.tar.gz
RoxTheRipper_${version}_macos-universal.app.tar.gz.sig
RoxTheRipper_${version}_windows-x64-setup.exe.sig
rox-cli_${version}_linux-aarch64.tar.gz
rox-cli_${version}_linux-x86_64.tar.gz
rox-cli_${version}_macos-universal.tar.gz
rox-cli_${version}_windows-x64.zip
EOF
