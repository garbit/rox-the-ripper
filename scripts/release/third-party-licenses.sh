#!/usr/bin/env bash
# Writes THIRD-PARTY-LICENSES.txt: the licence of every Rust crate and
# JavaScript package built into the downloads. Most of those licences require
# their text to travel with anything built from the code, so build.sh puts
# this file inside the app and beside rox-cli.
#
#   scripts/release/third-party-licenses.sh [output-file]
#
# Needs cargo-about (`cargo install --locked cargo-about`), Node and pnpm, and
# `pnpm install` must already have run. It fails if a crate carries a licence
# that about.toml does not accept, or if a package's licence text is missing.
set -euo pipefail
cd "$(dirname "$0")/../.."

out=${1:-THIRD-PARTY-LICENSES.txt}

if ! cargo about --version > /dev/null 2>&1; then
  echo "error: cargo-about is not installed; run: cargo install --locked cargo-about" >&2
  exit 1
fi

# Fetch every crate first, so cargo-about reads the licence files the crates
# themselves carry and asks no outside service about them.
cargo fetch --locked
mkdir -p target
cargo about generate --workspace --locked --offline --fail about.hbs -o target/rust-licenses.txt
pnpm licenses list --prod --json | node scripts/release/npm-licenses.mjs > target/npm-licenses.txt

{
  cat <<'EOF'
THIRD-PARTY LICENCES
====================

RoxTheRipper is built from the open-source components listed below. Each is
the work of its own authors and is used under the licence shown with it.
RoxTheRipper's own licence is in the LICENSE file.

The Rust crates are listed for every system RoxTheRipper is published for, so
some of them are not in the download for your system.


EOF
  cat target/rust-licenses.txt
  echo
  cat target/npm-licenses.txt
} > "$out"

echo "Wrote $out: $(grep -c '^Applies to:' target/rust-licenses.txt) licence texts for Rust crates," \
  "$(grep -c "^-\{80\}$" target/npm-licenses.txt) JavaScript packages"
