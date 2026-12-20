#!/usr/bin/env bash
# Checks the downloads that build.sh made for one platform the way a user
# would meet them: install or open each one, then start the app and wait for
# its window to load and talk to the Rust side ("rox: window connected").
#
#   scripts/release/smoke-test.sh <platform> [assets-dir]
#
# The app runs with a scratch settings folder and never touches a drive tray
# or MakeMKV's own settings. On Linux it needs xvfb-run when there is no
# display; on Windows the installer is installed for the current user and
# removed again afterwards.
set -euo pipefail
cd "$(dirname "$0")/../.."

platform=${1:?usage: smoke-test.sh <platform> [assets-dir]}
assets=$(cd "${2:-release-assets}" && pwd)
version=$(scripts/release/check-version.sh)
work=$(mktemp -d)
failures=0

pass() { echo "  ok    $*"; }
fail() { echo "  FAIL  $*"; failures=$((failures + 1)); }
need() { [ -s "$1" ] || { echo "error: missing or empty: $1" >&2; exit 1; }; }

# Starts the app twice, each time with a scratch configuration:
#   1. as a fresh install: it must show the legal notice and start nothing;
#   2. with the notice accepted (through rox-cli): the window must load and
#      connect to the Rust side.
# Arguments: a label, then the command that starts the app. Needs $cli (from
# check_cli). Only the processes started here are stopped afterwards, never
# another copy of the app that happens to be open on the same machine.
launch() {
  local label=$1; shift

  mkdir -p "$work/$label-fresh-config"
  start_app "$work/$label-fresh-config" "$work/$label-fresh.log" "$@"
  wait_for "rox: legal notice shown"
  # Give it a moment to prove nothing starts behind the notice.
  sleep 3
  if grep -q "rox: legal notice shown" "$log" && ! grep -q "rox: window connected" "$log"; then
    pass "$label: a fresh install shows the legal notice and starts nothing ($((waited + 3))s)"
  else
    fail "$label: a fresh install did not stop at the legal notice; app output:"
    sed 's/^/        /' "$log"
  fi
  stop_tree $pid
  { wait $pid; } 2> /dev/null || true

  local accepted_config=$work/$label-accepted-config
  mkdir -p "$accepted_config"
  "$cli" --settings "$accepted_config/settings.json" legal --accept > /dev/null
  start_app "$accepted_config" "$work/$label-accepted.log" "$@"
  wait_for "rox: window connected"
  if grep -q "rox: window connected" "$log" && ! grep -q -e "rox: window error" -e "rox: legal notice shown" "$log"; then
    pass "$label: once accepted, the window loaded and connected after ${waited}s"
  elif ! kill -0 $pid 2> /dev/null; then
    local status=0; wait $pid || status=$?
    fail "$label: app exited with status $status after ${waited}s; its output:"
    sed 's/^/        /' "$log"
  else
    fail "$label: window did not connect within ${waited}s; app output:"
    sed 's/^/        /' "$log"
  fi
  stop_tree $pid
  { wait $pid; } 2> /dev/null || true
}

# Starts the app in the background. Arguments: its settings folder, its log
# file, then the command. Sets $pid and $log.
start_app() {
  local config=$1
  log=$2
  shift 2
  ROX_CONFIG_DIR=$config ROX_NO_TRAY=1 ROX_MAKEMKV_SETTINGS_FILE=none \
    "$@" > "$log" 2>&1 &
  pid=$!
}

# Waits up to two minutes for a line in $log, or for the app to exit or
# report a window error. Sets $waited.
wait_for() {
  waited=0
  while [ $waited -lt 120 ]; do
    if grep -q -e "$1" -e "rox: window error" "$log"; then break; fi
    if ! kill -0 $pid 2> /dev/null; then break; fi
    sleep 1; waited=$((waited + 1))
  done
}

# Stops a process and everything it started.
stop_tree() {
  local child
  case "$platform" in
    windows-*)
      # An app that has already gone has no Windows process id to stop; its
      # MSYS id is a different number and must not be handed to taskkill.
      child=$(cat "/proc/$1/winpid" 2> /dev/null) || child=""
      [ -z "$child" ] || taskkill //F //T //PID "$child" > /dev/null 2>&1 || true ;;
    *)
      for child in $(pgrep -P "$1" 2> /dev/null); do stop_tree "$child"; done
      kill "$1" 2> /dev/null || true ;;
  esac
  sleep 1
}

# rox-cli from its archive must run and report this version. Leaves the
# unpacked binary's path in $cli.
check_cli() {
  local archive=$1 name binary
  need "$archive"
  name=$(basename "$archive"); name=${name%.tar.gz}; name=${name%.zip}
  mkdir -p "$work/cli"
  case "$archive" in
    *.zip)
      # GitHub's Windows machines have 7-Zip but no unzip.
      if command -v unzip > /dev/null; then
        unzip -q "$archive" -d "$work/cli"
      else
        (cd "$work/cli" && 7z x -bd "$(cygpath -w "$archive")" > /dev/null)
      fi ;;
    *) tar -xzf "$archive" -C "$work/cli" ;;
  esac
  binary=$work/cli/$name/rox-cli
  [ -f "$binary.exe" ] && binary=$binary.exe
  local reported
  reported=$("$binary" --version)
  if [ "$reported" = "rox-cli $version" ]; then
    pass "rox-cli --version says $reported"
  else
    fail "rox-cli --version says '$reported', expected 'rox-cli $version'"
  fi
  local settings=$work/cli-config/settings.json
  if "$binary" --settings "$settings" library show < /dev/null > "$work/cli-gate.txt" 2>&1; then
    fail "rox-cli ran before the legal notice was accepted"
  elif grep -q "has not been accepted" "$work/cli-gate.txt"; then
    pass "rox-cli refuses to run until the legal notice is accepted"
  else
    fail "rox-cli failed for another reason:"; sed 's/^/        /' "$work/cli-gate.txt"
  fi
  "$binary" --settings "$settings" legal --accept > /dev/null
  if "$binary" --settings "$settings" library show < /dev/null > "$work/cli-gate.txt" 2>&1; then
    pass "rox-cli runs once the notice is accepted"
  else
    fail "rox-cli still refuses after acceptance:"; sed 's/^/        /' "$work/cli-gate.txt"
  fi
  for file in README.md LICENSE LEGAL.md THIRD-PARTY-LICENSES.txt docs/cli.md; do
    [ -f "$work/cli/$name/$file" ] && pass "rox-cli archive has $file" || fail "rox-cli archive lacks $file"
  done
  cli=$binary
}

# The licences of the open-source components must come inside the app,
# somewhere under the folder given.
check_licences() {
  local found
  found=$(find "$1" -name THIRD-PARTY-LICENSES.txt -size +100k 2> /dev/null | head -1)
  [ -n "$found" ] && pass "app comes with ${found#"$1"/}" || fail "no THIRD-PARTY-LICENSES.txt under $1"
}

echo "Smoke test, $platform, version $version"

case "$platform" in
  macos-universal)
    dmg=$assets/RoxTheRipper_${version}_macos-universal.dmg
    need "$dmg"
    hdiutil verify -quiet "$dmg" && pass "DMG checksum verifies" || fail "DMG does not verify"
    mount=$work/mount
    # The DMG carries the legal notice and asks for it to be agreed to before
    # it opens; with no terminal to ask on, hdiutil gives up unless told "Y".
    hdiutil attach -nobrowse -readonly -mountpoint "$mount" "$dmg" <<< Y > /dev/null
    trap 'hdiutil detach -quiet "$mount" 2> /dev/null || true' EXIT
    app="$mount/RoxTheRipper.app"
    [ -d "$app" ] && pass "DMG holds RoxTheRipper.app" || { fail "DMG has no RoxTheRipper.app"; exit 1; }
    [ -L "$mount/Applications" ] && pass "DMG has the Applications shortcut" || fail "DMG has no Applications shortcut"

    # A user drags it out of the DMG; run that copy.
    cp -R "$app" "$work/"
    app="$work/RoxTheRipper.app"
    binary="$app/Contents/MacOS/rox-the-ripper"
    archs=$(lipo -archs "$binary")
    [[ $archs == *x86_64* && $archs == *arm64* ]] && pass "app runs natively on Intel and Apple silicon ($archs)" \
      || fail "app is not universal: $archs"
    check_licences "$app/Contents/Resources"
    plist_version=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist")
    [ "$plist_version" = "$version" ] && pass "Info.plist version $plist_version" || fail "Info.plist version $plist_version"
    codesign --verify --deep --strict "$app" 2> "$work/codesign.txt" \
      && pass "bundle signature is intact (whole bundle sealed)" \
      || { fail "bundle signature does not verify:"; sed 's/^/        /' "$work/codesign.txt"; }
    if [ "${EXPECT_NOTARIZED:-}" = 1 ]; then
      spctl --assess --type execute "$app" && pass "Gatekeeper accepts the app" || fail "Gatekeeper rejects the app"
      xcrun stapler validate "$app" > /dev/null && pass "notarisation ticket is stapled" || fail "no notarisation ticket"
    else
      echo "  note  not notarised (no Apple Developer ID); users open it via Privacy & Security"
    fi

    check_cli "$assets/rox-cli_${version}_macos-universal.tar.gz"
    launch "app-native" "$binary"
    if arch -x86_64 /usr/bin/true 2> /dev/null; then
      launch "app-intel" arch -x86_64 "$binary"
    else
      echo "  note  Rosetta is not installed here, so the Intel half was not started"
    fi

    archs=$(lipo -archs "$cli")
    [[ $archs == *x86_64* && $archs == *arm64* ]] && pass "rox-cli is universal ($archs)" || fail "rox-cli is not universal: $archs"
    ;;

  windows-x64)
    installer=$assets/RoxTheRipper_${version}_windows-x64-setup.exe
    need "$installer"
    installer_win=$(cygpath -w "$installer")
    # NSIS silent install; the default is a per-user install.
    powershell -NoProfile -Command "Start-Process -Wait -FilePath '$installer_win' -ArgumentList '/S'"
    dir="$LOCALAPPDATA/RoxTheRipper"
    binary="$dir/rox-the-ripper.exe"
    [ -f "$binary" ] && pass "installer put the app in $dir" || { fail "no app at $binary"; ls -la "$dir" || true; exit 1; }
    file_version=$(powershell -NoProfile -Command "(Get-Item '$(cygpath -w "$binary")').VersionInfo.ProductVersion")
    [[ $file_version == $version* ]] && pass "app file version $file_version" || fail "app file version '$file_version'"
    check_licences "$dir"
    check_cli "$assets/rox-cli_${version}_windows-x64.zip"
    launch "app" "$binary"
    uninstaller="$dir/uninstall.exe"
    if [ -f "$uninstaller" ]; then
      powershell -NoProfile -Command "Start-Process -Wait -FilePath '$(cygpath -w "$uninstaller")' -ArgumentList '/S'"
      # The uninstaller copies itself elsewhere and finishes in the background.
      for _ in $(seq 30); do [ -f "$binary" ] || break; sleep 1; done
      [ -f "$binary" ] && fail "uninstaller left the app behind" || pass "uninstaller removed the app"
    else
      fail "no uninstaller at $uninstaller"
    fi
    ;;

  linux-x86_64 | linux-aarch64)
    arch=${platform#linux-}
    case "$arch" in x86_64) deb_arch=amd64 ;; aarch64) deb_arch=arm64 ;; esac
    deb=$assets/RoxTheRipper_${version}_linux-$deb_arch.deb
    rpm=$assets/RoxTheRipper_${version}_linux-$arch.rpm
    appimage=$assets/RoxTheRipper_${version}_linux-$arch.AppImage
    need "$deb"; need "$rpm"; need "$appimage"
    sudo=""; [ "$(id -u)" = 0 ] || sudo=sudo

    # WebKitGTK in a virtual display without a GPU.
    export WEBKIT_DISABLE_COMPOSITING_MODE=1 WEBKIT_DISABLE_DMABUF_RENDERER=1 LIBGL_ALWAYS_SOFTWARE=1
    display=()
    [ -n "${DISPLAY:-}" ] || display=(xvfb-run -a)

    check_cli "$assets/rox-cli_${version}_linux-$arch.tar.gz"

    deb_info_arch=$(dpkg-deb -f "$deb" Architecture)
    deb_info_version=$(dpkg-deb -f "$deb" Version)
    [ "$deb_info_arch" = "$deb_arch" ] && pass ".deb architecture $deb_info_arch" || fail ".deb architecture $deb_info_arch"
    [ "$deb_info_version" = "$version" ] && pass ".deb version $deb_info_version" || fail ".deb version $deb_info_version"
    # apt resolves the dependencies the .deb declares, so a clean install
    # proves they are right.
    $sudo apt-get install -y --no-install-recommends "$deb" > "$work/apt.log" 2>&1 \
      && pass ".deb installs with apt" || { fail ".deb does not install:"; tail -20 "$work/apt.log"; }
    [ -x /usr/bin/rox-the-ripper ] && launch "deb" "${display[@]}" /usr/bin/rox-the-ripper \
      || fail ".deb did not install /usr/bin/rox-the-ripper"
    [ -f "/usr/share/applications/RoxTheRipper.desktop" ] && pass ".deb adds a menu entry" \
      || fail ".deb adds no menu entry"
    check_licences /usr/lib
    $sudo apt-get remove -y rox-the-ripper > /dev/null 2>&1 && pass ".deb uninstalls" || fail ".deb does not uninstall"

    if command -v rpm > /dev/null; then
      rpm_arch=$(rpm -qp --queryformat '%{ARCH}' "$rpm" 2> /dev/null)
      rpm_version=$(rpm -qp --queryformat '%{VERSION}' "$rpm" 2> /dev/null)
      [ "$rpm_arch" = "$arch" ] && pass ".rpm architecture $rpm_arch" || fail ".rpm architecture $rpm_arch"
      [ "$rpm_version" = "$version" ] && pass ".rpm version $rpm_version" || fail ".rpm version $rpm_version"
    else
      echo "  note  rpm is not installed here, so the .rpm was only checked for size"
    fi

    # The AppImage carries its own libraries; run it as a downloaded file.
    cp "$appimage" "$work/app.AppImage"
    chmod +x "$work/app.AppImage"
    APPIMAGE_EXTRACT_AND_RUN=1 launch "appimage" "${display[@]}" "$work/app.AppImage"
    ;;

  *)
    echo "error: unknown platform $platform" >&2
    exit 1 ;;
esac

if [ $failures -gt 0 ]; then
  echo "$failures check(s) failed"
  exit 1
fi
echo "All checks passed"
