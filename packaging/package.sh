#!/usr/bin/env bash
# Package a built trunk-pro binary for release.
#
#   packaging/package.sh <kind> <version> <binary> <out-dir>
#
#   kind: macos | linux-x86_64 | linux-aarch64 | windows-x86_64 | browser
#   (browser: <binary> is the built web/dist-web folder)
#
# Writes into <out-dir>:
#   macos    trunk-pro-<v>-macos.dmg               Trunk Recorder Pro.app (universal)
#            trunk-pro-<v>-macos-universal.tar.gz  the command-line binary
#   linux-*  trunk-pro-<v>-linux-<arch>.tar.gz     binary (glibc ≥ 2.28), install.sh, udev rule, service, menu entry
#   windows  trunk-pro-<v>-windows-x86_64.zip      trunk-pro.exe, and trunk-pro-launcher.exe from beside <binary>
#   browser  trunk-pro-<v>-browser.zip             the WebAssembly build, for any static web server
#
# Each package carries README.md, LICENSE and THIRD-PARTY-NOTICES.txt (made by
# scripts/third_party_notices.py if <out-dir> doesn't have one yet); the DMG has
# them inside the app, in Contents/Resources.
#
# macOS signing (optional; otherwise the app is signed ad hoc):
#   MACOS_SIGN_IDENTITY   "Developer ID Application: …" (in the keychain)
#   APPLE_ID, APPLE_TEAM_ID, APPLE_APP_PASSWORD   notarize and staple the DMG (CI: release tags only)
set -euo pipefail

kind=$1 version=$2 bin=$3 out=$4
root=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$out"
out=$(cd "$out" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

py=$(command -v python3 || command -v python)
notices="$out/THIRD-PARTY-NOTICES.txt"
if [ ! -s "$notices" ]; then
  "$py" "$root/scripts/third_party_notices.py" > "$notices"
fi

# Plain tarballs: no macOS extended attributes / AppleDouble files.
tgz() { # <dir> <archive>
  if tar --version 2>/dev/null | grep -q bsdtar; then
    COPYFILE_DISABLE=1 tar --no-xattrs --no-mac-metadata -C "$(dirname "$1")" -czf "$2" "$(basename "$1")"
  else
    tar -C "$(dirname "$1")" -czf "$2" "$(basename "$1")"
  fi
}

docs() { # <dir> [license name]
  cp "$root/README.md" "$1/README.md"
  cp "$root/LICENSE" "$1/${2:-LICENSE}"
  cp "$notices" "$1/THIRD-PARTY-NOTICES.txt"
}

case "$kind" in
macos)
  app="$work/dmg/Trunk Recorder Pro.app"
  mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
  cp "$bin" "$app/Contents/MacOS/trunk-pro"
  chmod 755 "$app/Contents/MacOS/trunk-pro"
  sed "s/@VERSION@/$version/g" "$root/packaging/macos/Info.plist" > "$app/Contents/Info.plist"
  cp "$root/packaging/icons/AppIcon.icns" "$app/Contents/Resources/AppIcon.icns"
  docs "$app/Contents/Resources" # in the app, before it's signed: the DMG's window holds only what to drag where
  # Signs the app, or the bare binary in the tarball, which needs its own
  # signature: one copied out of the signed app still seals the app's
  # Info.plist and resources, fails to verify and is killed at launch.
  sign() { # <app or binary>
    if [ -n "${MACOS_SIGN_IDENTITY:-}" ]; then
      codesign --force --options runtime --timestamp --identifier org.trunkrecorder.pro --entitlements "$root/packaging/macos/entitlements.plist" --sign "$MACOS_SIGN_IDENTITY" "$1"
    else
      codesign --force --identifier org.trunkrecorder.pro --sign - "$1"
    fi
    codesign --verify --strict "$1"
  }
  notarize() { # <dmg or zip>; a DMG is stapled too
    if [ -n "${MACOS_SIGN_IDENTITY:-}" ] && [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ] && [ -n "${APPLE_APP_PASSWORD:-}" ]; then
      xcrun notarytool submit "$1" --apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" --password "$APPLE_APP_PASSWORD" --wait
      case "$1" in *.dmg) xcrun stapler staple "$1" ;; esac
    fi
  }
  sign "$app"
  ln -s /Applications "$work/dmg/Applications"
  # The window Finder opens: its picture and layout, made by packaging/macos/dmg/make.py.
  cp "$root/packaging/macos/dmg/background.tiff" "$work/dmg/.background.tiff"
  cp "$root/packaging/macos/dmg/DS_Store" "$work/dmg/.DS_Store"
  dmg="$out/trunk-pro-$version-macos.dmg"
  rm -f "$dmg"
  # (hdiutil fails now and then on a CI runner — "Resource busy" — and succeeds when asked again; its error is shown.)
  for try in 1 2 3 4 5; do
    hdiutil create -volname "Trunk Recorder Pro" -srcfolder "$work/dmg" -fs HFS+ -format UDZO -ov "$dmg" && break
    [ "$try" = 5 ] && { echo "hdiutil create failed $try times" >&2; exit 1; }
    echo "hdiutil create failed (try $try): again in $((try * 5)) s" >&2
    sleep $((try * 5))
  done
  if [ -n "${MACOS_SIGN_IDENTITY:-}" ]; then
    codesign --force --timestamp --sign "$MACOS_SIGN_IDENTITY" "$dmg"
    notarize "$dmg"
  fi
  # The command-line binary alone (servers, scripts). A bare binary can't be
  # stapled; notarized, Gatekeeper finds the ticket online.
  d="$work/trunk-pro-$version-macos-universal"
  mkdir -p "$d"
  install -m755 "$bin" "$d/trunk-pro"
  sign "$d/trunk-pro"
  "$d/trunk-pro" --version
  (cd "$work" && ditto -c -k "$d/trunk-pro" cli.zip)
  notarize "$work/cli.zip"
  docs "$d"
  tgz "$d" "$out/trunk-pro-$version-macos-universal.tar.gz"
  ;;
linux-*)
  d="$work/trunk-pro-$version-$kind"
  mkdir -p "$d"
  install -m755 "$bin" "$d/trunk-pro"
  install -m755 "$root/packaging/linux/install.sh" "$d/install.sh"
  cp "$root/packaging/linux/60-trunk-pro-rtlsdr.rules" "$root/packaging/linux/trunk-pro.service" "$root/packaging/linux/trunk-pro.desktop" "$d/"
  cp "$root/packaging/icons/trunk-pro.png" "$d/"
  docs "$d"
  tgz "$d" "$out/trunk-pro-$version-$kind.tar.gz"
  ;;
windows-*)
  d="$work/trunk-pro-$version-$kind"
  mkdir -p "$d"
  cp "$bin" "$d/trunk-pro.exe"
  cp "$(dirname "$bin")/trunk-pro-launcher.exe" "$d/trunk-pro-launcher.exe"
  docs "$d" LICENSE.txt
  (cd "$work" && "$py" -m zipfile -c "$out/trunk-pro-$version-$kind.zip" "$(basename "$d")")
  ;;
browser)
  d="$work/trunk-pro-$version-browser"
  cp -R "$bin" "$d"
  docs "$d"
  (cd "$work" && "$py" -m zipfile -c "$out/trunk-pro-$version-browser.zip" "$(basename "$d")")
  ;;
*)
  echo "unknown kind: $kind" >&2
  exit 2
  ;;
esac
ls -la "$out"
