#!/usr/bin/env bash
# Prints the release version, after checking that every place that states it
# agrees: the workspace Cargo.toml, package.json and, when given, the git tag
# (vX.Y.Z). Run with no argument to check the files alone.
#
# A tag with a suffix (vX.Y.Z-rc.1) is a release candidate: a build of version
# X.Y.Z itself, published as a pre-release. The files keep the plain version,
# because package formats disagree about suffixes (.rpm refuses the hyphen,
# and .deb sorts 0.2.0-rc.1 after 0.2.0).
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
  case "$tag" in
    "v$cargo_version" | "v$cargo_version"-?*) ;;
    *)
      echo "error: tag $tag does not match version $cargo_version" \
        "(expected v$cargo_version, or v$cargo_version-rc.1 for a release candidate)" >&2
      exit 1 ;;
  esac
fi
echo "$cargo_version"
