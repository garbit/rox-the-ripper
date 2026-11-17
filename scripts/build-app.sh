#!/bin/sh
# Build the desktop app for this Mac, signed with a local certificate when
# there is one. A fixed signature keeps the app's identity the same from one
# build to the next, so macOS remembers permissions you granted (such as
# "access files on a removable volume") instead of asking again after every
# rebuild. See "Stop the permission prompts after each rebuild" in README.md.
set -e
NAME="Rox the Ripper (local)"
if [ -z "$APPLE_SIGNING_IDENTITY" ] && security find-identity -p codesigning 2>/dev/null | grep -q "\"$NAME\""; then
  export APPLE_SIGNING_IDENTITY="$NAME"
  echo "Signing with \"$NAME\""
fi
pnpm tauri build --bundles app "$@"
