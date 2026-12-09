#!/bin/sh
# Build and verify a drag-to-Applications disk image for Apple silicon.
set -eu
cd "$(dirname "$0")/.."

fail() {
  echo "$*" >&2
  exit 1
}

[ "$(uname -s)/$(uname -m)" = Darwin/arm64 ] || fail 'An Apple silicon Mac is required.'
command -v go >/dev/null 2>&1 || fail 'Go is required to bundle deskvm-net.'

version=$(sed -n 's/^version = "\([0-9][0-9.]*\)"$/\1/p' Cargo.toml | head -1)
printf '%s\n' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || fail 'Expected a three-part version in Cargo.toml.'
if [ "$#" -gt 0 ] && [ "$1" != "v$version" ]; then
  fail "Tag $1 does not match Cargo.toml (expected v$version)."
fi

GOFLAGS="${GOFLAGS:+$GOFLAGS }-mod=readonly" ./build.sh

scratch=$(mktemp -d "${TMPDIR:-/tmp}/deskvm-dmg.XXXXXXXX")
mountpoint="$scratch/mount"
mounted=0
cleanup() {
  if [ "$mounted" = 1 ]; then
    hdiutil detach "$mountpoint" >/dev/null || return 1
  fi
  rm -rf "$scratch"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

mkdir -p "$scratch/image/Licenses" "$mountpoint" "$scratch/vms"
ditto target/release/deskvm.app "$scratch/image/deskvm.app"
ln -s /Applications "$scratch/image/Applications"
cp LICENSE "$scratch/image/Licenses/deskvm.txt"
cp net/third_party/gvisor-tap-vsock/LICENSE "$scratch/image/Licenses/gvisor-tap-vsock.txt"

filename="deskvm-$version-macos-arm64.dmg"
hdiutil create -srcfolder "$scratch/image" -volname deskvm -format UDZO "$scratch/$filename"
hdiutil verify "$scratch/$filename"
hdiutil attach -readonly -nobrowse -mountpoint "$mountpoint" "$scratch/$filename"
mounted=1

app="$mountpoint/deskvm.app"
[ "$(readlink "$mountpoint/Applications")" = /Applications ] || fail 'The DMG lacks the Applications shortcut.'
bundle_version=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist")
[ "$bundle_version" = "$version" ] || fail "App version $bundle_version does not match $version."
lipo "$app/Contents/MacOS/deskvm" -verify_arch arm64
lipo "$app/Contents/MacOS/deskvm-net" -verify_arch arm64
codesign --verify --strict "$app/Contents/MacOS/deskvm-net"
codesign --verify --deep --strict "$app"
codesign --display --xml --entitlements - "$app" > "$scratch/entitlements.plist"
entitlement=$(/usr/libexec/PlistBuddy -c 'Print :com.apple.security.virtualization' "$scratch/entitlements.plist")
[ "$entitlement" = true ] || fail 'The app lacks the virtualization entitlement.'
DESKVM_ROOT="$scratch/vms" "$app/Contents/MacOS/deskvm" list
hdiutil detach "$mountpoint"
mounted=0

cd "$scratch"
shasum -a 256 "$filename" > "$filename.sha256"
cd - >/dev/null
mv -f "$scratch/$filename" "$scratch/$filename.sha256" target/release/
echo "built: $(pwd)/target/release/$filename"
