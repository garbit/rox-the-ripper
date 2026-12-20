#!/bin/sh
# Build RoxTheRipper from this folder and install it in /Applications.
# Run it again to update after pulling new code. Settings, the job history and
# your library live outside the app, so they carry over.
#
#   scripts/install-macos.sh
set -eu

cd "$(dirname "$0")/.."

APP="RoxTheRipper.app"
BUILT="target/release/bundle/macos/$APP"
DEST="${ROX_INSTALL_DIR:-/Applications}/$APP"

if [ "$(uname -s)" != Darwin ]; then
  echo "This script is for macOS. On Windows or Linux, see \"Build from source\" in docs/development.md."
  exit 1
fi

missing=0
if ! xcode-select -p >/dev/null 2>&1; then
  echo "Missing: Apple's command-line developer tools. Install them with:  xcode-select --install"
  missing=1
fi
if ! command -v cargo >/dev/null 2>&1; then
  echo "Missing: Rust. Install it from https://rustup.rs, then open a new terminal."
  missing=1
fi
if ! command -v node >/dev/null 2>&1; then
  echo "Missing: Node.js 24 or later. Install it from https://nodejs.org."
  missing=1
elif [ "$(node -p 'process.versions.node.split(".")[0]')" -lt 24 ]; then
  echo "Node.js $(node --version) is too old; RoxTheRipper needs 24 or later (https://nodejs.org)."
  missing=1
fi
if ! command -v pnpm >/dev/null 2>&1; then
  echo "Missing: pnpm. Turn it on with:  corepack enable"
  missing=1
fi
[ "$missing" = 0 ] || exit 1

# Replacing the app while it runs would stop a rip halfway. Only check; never
# quit it from here.
if pgrep -x rox-the-ripper >/dev/null 2>&1; then
  echo "RoxTheRipper is open. Wait until no disc is being ripped, quit it (Cmd-Q), then run this again."
  exit 1
fi

echo "Building RoxTheRipper (a few minutes the first time)..."
pnpm install --frozen-lockfile
pnpm tauri build --bundles app

echo "Installing to $DEST"
rm -rf "$DEST"
ditto "$BUILT" "$DEST"

echo "Done. Opening RoxTheRipper."
open "$DEST"
