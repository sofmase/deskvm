#!/bin/sh
# Build and verify a drag-to-Applications disk image for Apple silicon.
set -eu
cd "$(dirname "$0")/.."

fail() {
  echo "$*" >&2
  exit 1
}

sign_for_distribution() {
  if [ -n "${DESKVM_SIGN_KEYCHAIN:-}" ]; then
    set -- --keychain "$DESKVM_SIGN_KEYCHAIN" "$@"
  fi
  codesign --force --sign "$DESKVM_SIGN_IDENTITY" --timestamp "$@"
}

notarytool() {
  if [ -n "${DESKVM_SIGN_KEYCHAIN:-}" ]; then
    set -- "$@" --keychain "$DESKVM_SIGN_KEYCHAIN"
  fi
  xcrun notarytool "$@" --keychain-profile "$DESKVM_NOTARY_PROFILE"
}

[ "$(uname -s)/$(uname -m)" = Darwin/arm64 ] || fail 'An Apple silicon Mac is required.'
command -v go >/dev/null 2>&1 || fail 'Go is required to bundle deskvm-net.'
# Debian VMs get the Apps mode agent from the app (OPS-07). DESKVM_DEBIAN_AGENT names the output
# of tools/build-debian-agent.sh for these exact sources; without it the app installs no agent
# in Debian VMs, which a published release must not do (AGENTS.md rule 4). GitHub Actions has
# no Debian VM; DESKVM_ALLOW_NO_DEBIAN_AGENT=1 allows such a build elsewhere.
if [ -z "${DESKVM_DEBIAN_AGENT:-}" ] && [ "${GITHUB_ACTIONS:-}" != true ] && [ "${DESKVM_ALLOW_NO_DEBIAN_AGENT:-}" != 1 ]; then
  fail 'Set DESKVM_DEBIAN_AGENT to the output directory of tools/build-debian-agent.sh (or DESKVM_ALLOW_NO_DEBIAN_AGENT=1 for a build without it).'
fi
if [ -n "${DESKVM_DEBIAN_AGENT:-}" ]; then
  [ "$(cat "$DESKVM_DEBIAN_AGENT/deskvm-coherence.version" 2>/dev/null)" = "$(python3 tools/coherence_version.py)" ] ||
    fail 'DESKVM_DEBIAN_AGENT holds an agent built from other sources: run tools/build-debian-agent.sh again.'
  export DESKVM_DEBIAN_AGENT
  echo "Bundling the Debian Apps mode agent from $DESKVM_DEBIAN_AGENT."
else
  echo 'warning: DESKVM_DEBIAN_AGENT is not set, so this build installs no Apps mode agent in Debian VMs.' >&2
fi
# VMs with gpu=virgl do not start without the Mac GPU renderer, and build.sh only skips it when
# target/gpu/lib is missing, as in a fresh worktree (dev.56 shipped without it).
if [ ! -f target/gpu/lib/libvirglrenderer.1.dylib ] || [ ! -f target/gpu/lib/libepoxy.0.dylib ]; then
  # A tagged build (with an argument) is a release and gets no exemption.
  if [ "$#" -ne 0 ] || { [ "${GITHUB_ACTIONS:-}" != true ] && [ "${DESKVM_ALLOW_NO_GPU:-}" != 1 ]; }; then
    fail 'target/gpu/lib has no Mac GPU renderer: run tools/gpu/build-deps.sh (or DESKVM_ALLOW_NO_GPU=1 for a build without it).'
  fi
  gpu=0
  echo 'warning: no target/gpu/lib, so VMs with gpu=virgl will not start in this build.' >&2
else
  gpu=1
fi

version=$(sed -n 's/^version = "\([0-9][0-9.]*\)"$/\1/p' Cargo.toml | head -1)
printf '%s\n' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || fail 'Expected a three-part version in Cargo.toml.'
[ "$#" -le 1 ] || fail "Usage: $0 [v$version]"
output=target/release
if [ "$#" -eq 1 ]; then
  [ "$1" = "v$version" ] || fail "Tag $1 does not match Cargo.toml (expected v$version)."
  : "${DESKVM_SIGN_IDENTITY:?Set the Developer ID Application signing identity for a release.}"
  [ "$DESKVM_SIGN_IDENTITY" != - ] || fail 'A release requires a Developer ID Application certificate.'
  : "${DESKVM_NOTARY_PROFILE:?Set the notarytool keychain profile for a release.}"
  output=target/distribution
fi

GOFLAGS="${GOFLAGS:+$GOFLAGS }-mod=readonly" ./build.sh

scratch=$(mktemp -d "${TMPDIR:-/tmp}/deskvm-dmg.XXXXXXXX")
mountpoint="$scratch/mount"
mounted=0
# Spotlight or a security scanner can hold a fresh volume for some seconds ("Resource busy").
unmount() {
  for wait in 1 2 4 8 15; do
    hdiutil detach "$mountpoint" >/dev/null 2>&1 && return 0
    sleep "$wait"
  done
  hdiutil detach "$mountpoint"
}
cleanup() {
  if [ "$mounted" = 1 ]; then
    unmount || return 1
  fi
  rm -rf "$scratch"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

mkdir -p "$scratch/image/Licenses" "$mountpoint" "$scratch/vms"
app="$scratch/image/deskvm.app"
ditto target/release/deskvm.app "$app"
if [ "$#" -eq 1 ]; then
  sign_for_distribution --options runtime "$app/Contents/MacOS/deskvm-net"
  if [ "$gpu" = 1 ]; then
    sign_for_distribution --options runtime "$app/Contents/Frameworks/libepoxy.0.dylib"
    sign_for_distribution --options runtime "$app/Contents/Frameworks/libvirglrenderer.1.dylib"
  fi
  sign_for_distribution --options runtime --entitlements deskvm.entitlements "$app"
fi
ln -s /Applications "$scratch/image/Applications"
cp LICENSE "$scratch/image/Licenses/deskvm.txt"
cp guest/omarchy/LICENSE.zstd "$scratch/image/Licenses/zstd.txt"
cp net/third_party/gvisor-tap-vsock/LICENSE "$scratch/image/Licenses/gvisor-tap-vsock.txt"

filename="deskvm-$version-macos-arm64.dmg"
dmg="$scratch/$filename"
hdiutil create -srcfolder "$scratch/image" -volname deskvm -format UDZO "$dmg"
hdiutil verify "$dmg"
if [ "$#" -eq 1 ]; then
  sign_for_distribution --identifier io.github.sofmase.deskvm.dmg "$dmg"
  result="$scratch/notary-result.json"
  notarytool submit "$dmg" --wait --timeout 30m --no-progress --output-format json > "$result"
  submission=$(plutil -extract id raw -o - "$result")
  status=$(plutil -extract status raw -o - "$result")
  echo "Apple notarization $submission: $status"
  if [ "$status" != Accepted ]; then
    notarytool log "$submission" || true
    fail 'Apple did not accept the disk image for notarization.'
  fi
  xcrun stapler staple "$dmg"
  xcrun stapler validate "$dmg"
  codesign --verify --strict "$dmg"
  hdiutil verify "$dmg"
  spctl --assess --type open --context context:primary-signature --verbose=2 "$dmg"
fi
hdiutil attach -readonly -nobrowse -mountpoint "$mountpoint" "$dmg"
mounted=1

app="$mountpoint/deskvm.app"
[ -z "$(find "$app/Contents/Resources" -name 'deskvm-debian13*.qcow2' -print -quit)" ] ||
  fail 'The Debian template must be downloaded separately.'
[ "$(readlink "$mountpoint/Applications")" = /Applications ] || fail 'The DMG lacks the Applications shortcut.'
bundle_version=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist")
[ "$bundle_version" = "$version" ] || fail "App version $bundle_version does not match $version."
lipo "$app/Contents/MacOS/deskvm" -verify_arch arm64
lipo "$app/Contents/MacOS/deskvm-net" -verify_arch arm64
codesign --verify --strict "$app/Contents/MacOS/deskvm-net"
codesign --verify --deep --strict "$app"
if [ "$#" -eq 1 ]; then
  spctl --assess --type execute --verbose=2 "$app"
fi
if [ "$gpu" = 1 ]; then
  for library in libvirglrenderer.1.dylib libepoxy.0.dylib; do
    [ -f "$app/Contents/Frameworks/$library" ] || fail "The DMG lacks the Mac GPU renderer ($library)."
  done
fi
codesign --display --xml --entitlements - "$app" > "$scratch/entitlements.plist"
entitlement=$(/usr/libexec/PlistBuddy -c 'Print :com.apple.security.virtualization' "$scratch/entitlements.plist")
[ "$entitlement" = true ] || fail 'The app lacks the virtualization entitlement.'
DESKVM_ROOT="$scratch/vms" "$app/Contents/MacOS/deskvm" list
DESKVM_ROOT="$scratch/vms" "$app/Contents/MacOS/deskvm" skill install --dir "$scratch/skills"
cmp "$app/Contents/Resources/skills/deskvm/SKILL.md" "$scratch/skills/deskvm/SKILL.md" ||
  fail 'The packaged agent skill differs from the installed copy.'
unmount
mounted=0

cd "$scratch"
shasum -a 256 "$filename" > "$filename.sha256"
cd - >/dev/null
mkdir -p "$output"
mv -f "$dmg" "$scratch/$filename.sha256" "$output/"
echo "built: $(pwd)/$output/$filename"
