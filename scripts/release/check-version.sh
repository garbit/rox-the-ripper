#!/usr/bin/env bash
# Prints the release version, after checking that every place that states it
# agrees: the workspace Cargo.toml, package.json and, when given, the git tag
# (vX.Y.Z). Run with no argument to check the files alone.
set -euo pipefail
cd "$(dirname "$0")/../.."

cargo_version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
node_version=$(sed -n 's/^  "version": "\(.*\)",$/\1/p' package.json)

if [ -z "$cargo_version" ] || [ -z "$node_version" ]; then
  echo "error: could not read the version from Cargo.toml or package.json" >&2
  exit 1
fi
if [ "$cargo_version" != "$node_version" ]; then
  echo "error: Cargo.toml says $cargo_version but package.json says $node_version" >&2
  exit 1
fi
if [ -n "${1:-}" ]; then
  tag=${1#refs/tags/}
  if [ "$tag" != "v$cargo_version" ]; then
    echo "error: tag $tag does not match version $cargo_version (expected v$cargo_version)" >&2
    exit 1
  fi
fi
echo "$cargo_version"
