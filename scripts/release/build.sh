#!/usr/bin/env bash
# Builds the release downloads for one platform and puts them, under their
# published names, in release-assets/. The release workflow runs this on each
# platform; it runs the same way on a developer's machine.
#
#   scripts/release/build.sh macos-universal | windows-x64 | linux-x86_64 | linux-aarch64
#
# Expects Rust (with the platform's targets), cargo-about, Node and pnpm, and
# on Linux the WebKitGTK development packages the CI workflow installs.
# `pnpm install` must already have run.
set -euo pipefail
cd "$(dirname "$0")/../.."

platform=${1:?usage: build.sh <platform>}
version=$(scripts/release/check-version.sh)
out=release-assets
mkdir -p "$out"

# Tauri skips the Finder window styling of the DMG, which needs a logged-in
# desktop, when CI is set.
export CI=true

# The licences of everything built in go inside the app (the release
# configuration adds the file to it) and beside rox-cli.
scripts/release/third-party-licenses.sh THIRD-PARTY-LICENSES.txt

app_build() {
  local target=$1 bundles=$2
  pnpm tauri build --ci --target "$target" --bundles "$bundles" \
    --config src-tauri/tauri.release.conf.json
}

cli_build() {
  cargo build --release --locked -p rox-cli --target "$1"
}

package_cli() {
  local binary=$1 name=$2 stage
  stage=$(mktemp -d)
  mkdir "$stage/$name"
  cp "$binary" README.md LICENSE LEGAL.md THIRD-PARTY-LICENSES.txt "$stage/$name/"
  # The pages the README links to.
  mkdir "$stage/$name/docs"
  cp docs/*.md "$stage/$name/docs/"
  case "$name" in
    *windows*)
      if command -v zip > /dev/null; then
        (cd "$stage" && zip -qr "$name.zip" "$name")
      else
        (cd "$stage" && 7z a -bd -tzip "$name.zip" "$name" > /dev/null)
      fi
      mv "$stage/$name.zip" "$out/" ;;
    *)
      tar -C "$stage" -czf "$out/$name.tar.gz" "$name" ;;
  esac
  rm -rf "$stage"
}

case "$platform" in
  macos-universal)
    # Without a Developer ID certificate, sign ad hoc. That seals the whole
    # bundle, so a downloaded copy can be opened through System Settings →
    # Privacy & Security instead of being reported as damaged. Notarisation
    # runs only when the Apple secrets are present.
    if [ -z "${APPLE_CERTIFICATE:-}" ]; then
      unset APPLE_CERTIFICATE APPLE_CERTIFICATE_PASSWORD APPLE_ID APPLE_PASSWORD APPLE_TEAM_ID
      export APPLE_SIGNING_IDENTITY=-
    fi
    app_build universal-apple-darwin dmg
    cp target/universal-apple-darwin/release/bundle/dmg/*.dmg \
      "$out/RoxTheRipper_${version}_macos-universal.dmg"

    cli_build aarch64-apple-darwin
    cli_build x86_64-apple-darwin
    universal=$(mktemp -d)/rox-cli
    lipo -create -output "$universal" \
      target/aarch64-apple-darwin/release/rox-cli target/x86_64-apple-darwin/release/rox-cli
    codesign --force --sign - "$universal"
    package_cli "$universal" "rox-cli_${version}_macos-universal"
    ;;

  windows-x64)
    target=x86_64-pc-windows-msvc
    app_build "$target" nsis
    cp target/$target/release/bundle/nsis/*-setup.exe \
      "$out/RoxTheRipper_${version}_windows-x64-setup.exe"
    cli_build "$target"
    package_cli "target/$target/release/rox-cli.exe" "rox-cli_${version}_windows-x64"
    ;;

  linux-x86_64 | linux-aarch64)
    arch=${platform#linux-}
    target=$arch-unknown-linux-gnu
    case "$arch" in x86_64) deb_arch=amd64 ;; aarch64) deb_arch=arm64 ;; esac
    app_build "$target" appimage,deb,rpm
    bundle=target/$target/release/bundle
    cp "$bundle"/appimage/*.AppImage "$out/RoxTheRipper_${version}_linux-$arch.AppImage"
    cp "$bundle"/deb/*.deb "$out/RoxTheRipper_${version}_linux-$deb_arch.deb"
    cp "$bundle"/rpm/*.rpm "$out/RoxTheRipper_${version}_linux-$arch.rpm"
    cli_build "$target"
    package_cli "target/$target/release/rox-cli" "rox-cli_${version}_linux-$arch"
    ;;

  *)
    echo "error: unknown platform $platform" >&2
    exit 1 ;;
esac

echo "Built for $platform:"
ls -l "$out"
