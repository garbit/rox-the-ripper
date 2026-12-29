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
#
# ROX_RELEASE_VERSION, when set, is the full version being released, with a
# release candidate's suffix (0.2.0-rc.1); the app shows it and updates by
# it. Without it the version is the plain one from Cargo.toml.
#
# With TAURI_SIGNING_PRIVATE_KEY (and TAURI_SIGNING_PRIVATE_KEY_PASSWORD, if
# the key has one) each download the app can update itself from is signed,
# beside it as <file>.sig. A release is refused without them; see
# docs/development.md. REQUIRE_UPDATE_SIGNING=1 makes a missing key an error.
set -euo pipefail
cd "$(dirname "$0")/../.."

platform=${1:?usage: build.sh <platform>}
version=$(scripts/release/check-version.sh)
export ROX_RELEASE_VERSION=${ROX_RELEASE_VERSION:-$version}
case "$ROX_RELEASE_VERSION" in
  "$version" | "$version"-?*) ;;
  *) echo "error: ROX_RELEASE_VERSION $ROX_RELEASE_VERSION is not version $version" >&2; exit 1 ;;
esac
out=release-assets
mkdir -p "$out"

if [ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ]; then
  if [ ! -s src-tauri/updater-key.pub ]; then
    echo "error: there is a signing key but no public key in src-tauri/updater-key.pub:" \
      "the app could not check what it signs" >&2
    exit 1
  fi
elif [ "${REQUIRE_UPDATE_SIGNING:-}" = 1 ]; then
  echo "error: TAURI_SIGNING_PRIVATE_KEY is not set, so the app's updates cannot be signed" >&2
  exit 1
else
  echo "note: no TAURI_SIGNING_PRIVATE_KEY, so the downloads are not signed for updating" >&2
fi

# Signs one download the app can update itself from, binding the signature to
# the version, which the app checks against the one it was offered.
sign_update() {
  [ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ] || return 0
  pnpm -s tauri signer sign --app-version "$ROX_RELEASE_VERSION" "$1" > /dev/null
  [ -s "$1.sig" ] || { echo "error: signing $1 made no $1.sig" >&2; exit 1; }
}

# Tauri skips the Finder window styling of the DMG, which needs a logged-in
# desktop, when CI is set.
export CI=true

# The licences of everything built in go inside the app (the release
# configuration adds the file to it) and beside rox-cli.
scripts/release/third-party-licenses.sh THIRD-PARTY-LICENSES.txt

# A release candidate's .rpm is packaged as the plain version too, so give it
# a release number that sorts before the release's own (1): 0.rc.1, then
# 0.rc.2. Otherwise `rpm -U`, which the app updates with, would refuse to
# move from the candidate to the release as the same package.
rpm_release=1
if [ "$ROX_RELEASE_VERSION" != "$version" ]; then
  suffix=${ROX_RELEASE_VERSION#"$version"-}
  rpm_release="0.${suffix//[^A-Za-z0-9.]/.}"
fi

# As a file: JSON on the command line does not survive Windows' quoting.
mkdir -p target
rpm_config=target/release-rpm.json
printf '{"bundle":{"linux":{"rpm":{"release":"%s"}}}}\n' "$rpm_release" > "$rpm_config"

app_build() {
  local target=$1 bundles=$2
  pnpm tauri build --ci --target "$target" --bundles "$bundles" \
    --config src-tauri/tauri.release.conf.json --config "$rpm_config"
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
    # The app bundle is asked for too: built only for the DMG, Tauri
    # removes it afterwards, and the update below is packed from it.
    app_build universal-apple-darwin app,dmg
    cp target/universal-apple-darwin/release/bundle/dmg/*.dmg \
      "$out/RoxTheRipper_${version}_macos-universal.dmg"
    # The app updates itself from the bundle alone, packed up. Without
    # AppleDouble files (._*) for extended attributes, which would land in
    # the installed app and break its signature's seal.
    if [ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ]; then
      update="$out/RoxTheRipper_${version}_macos-universal.app.tar.gz"
      COPYFILE_DISABLE=1 tar -C target/universal-apple-darwin/release/bundle/macos \
        -czf "$update" RoxTheRipper.app
      sign_update "$update"
    fi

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
    sign_update "$out/RoxTheRipper_${version}_windows-x64-setup.exe"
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
    sign_update "$out/RoxTheRipper_${version}_linux-$arch.AppImage"
    sign_update "$out/RoxTheRipper_${version}_linux-$deb_arch.deb"
    sign_update "$out/RoxTheRipper_${version}_linux-$arch.rpm"
    cli_build "$target"
    package_cli "target/$target/release/rox-cli" "rox-cli_${version}_linux-$arch"
    ;;

  *)
    echo "error: unknown platform $platform" >&2
    exit 1 ;;
esac

echo "Built for $platform:"
ls -l "$out"
