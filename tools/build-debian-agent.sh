#!/bin/sh
# Build the Apps mode guest agent (guest/deskvm-coherence) for Debian 13 arm64, for the release
# app to bundle (DESKVM_DEBIAN_AGENT, OPS-07): Debian VMs then get the agent of the DeskVM build
# they run under without building anything.
#
#   On Debian 13 arm64:  tools/build-debian-agent.sh OUTDIR
#   On the Mac:          tools/build-debian-agent.sh VM OUTDIR   (any Debian 13 VM; uses `deskvm ssh`)
#
# OUTDIR gets deskvm-coherence and deskvm-coherence.version (the sources' version, which build.rs
# checks). The build uses Debian's own Rust (the lockfile is pinned to 1.85-compatible crates)
# unless a cargo is already on PATH.
set -eu
abs() { case $1 in /*) echo "$1" ;; *) echo "$PWD/$1" ;; esac; }

if [ "$(uname -s)" = Darwin ]; then
  [ "$#" = 2 ] || { echo "usage on the Mac: $0 VM OUTDIR" >&2; exit 2; }
  vm=$1
  out=$(abs "$2")
  cd "$(dirname "$0")/.."
  deskvm=${DESKVM:-deskvm}
  mkdir -p "$out"
  # Sources in, build, binary out (base64 keeps the ssh stream plain text).
  COPYFILE_DISABLE=1 tar --no-xattrs --no-mac-metadata --exclude target --exclude '.*' -czf - guest/deskvm-coherence tools/build-debian-agent.sh tools/coherence_version.py |
    "$deskvm" ssh "$vm" 'set -e; s=$HOME/.cache/deskvm-agent-src; rm -rf "$s"; mkdir -p "$s"; tar -xmzf - -C "$s"; sh "$s/tools/build-debian-agent.sh" "$s/out" >&2'
  "$deskvm" ssh "$vm" 'base64 -w0 $HOME/.cache/deskvm-agent-src/out/deskvm-coherence' | base64 -d > "$out/deskvm-coherence.part"
  sum=$("$deskvm" ssh "$vm" 'sha256sum $HOME/.cache/deskvm-agent-src/out/deskvm-coherence' | awk '{print $1}')
  [ "$(shasum -a 256 "$out/deskvm-coherence.part" | awk '{print $1}')" = "$sum" ] || { echo "the copy from $vm is damaged" >&2; exit 1; }
  "$deskvm" ssh "$vm" 'cat $HOME/.cache/deskvm-agent-src/out/deskvm-coherence.version' > "$out/deskvm-coherence.version"
  chmod 755 "$out/deskvm-coherence.part"
  mv -f "$out/deskvm-coherence.part" "$out/deskvm-coherence"
  want=$(python3 tools/coherence_version.py)
  [ "$(cat "$out/deskvm-coherence.version")" = "$want" ] || { echo "the VM built other sources than $want" >&2; exit 1; }
  file "$out/deskvm-coherence"
  echo "built: $out/deskvm-coherence ($want)"
  exit 0
fi

[ "$(uname -s)/$(uname -m)" = Linux/aarch64 ] && [ "$#" = 1 ] || { echo "usage on Debian 13 arm64: $0 OUTDIR" >&2; exit 2; }
. /etc/os-release
[ "$ID/$VERSION_ID" = debian/13 ] || { echo "needs Debian 13 (this is $ID $VERSION_ID)" >&2; exit 2; }
out=$(abs "$1")
cd "$(dirname "$0")/.."
pk="clang libclang-dev libpipewire-0.3-dev plasma-wayland-protocols pkg-config python3"
command -v cargo >/dev/null || pk="$pk rustc cargo"
dpkg -s $pk >/dev/null 2>&1 || {
  # DeskVM's own package installs in the VM take the same lock.
  sudo -n install -d /var/lib/deskvm
  sudo -n flock -w 300 /var/lib/deskvm/apt.lock sh -c "apt-get -q -o Acquire::Retries=2 update >/dev/null &&
    DEBIAN_FRONTEND=noninteractive apt-get -q -y --no-install-recommends -o DPkg::Lock::Timeout=300 install $pk >/dev/null"
}
target=${CARGO_TARGET_DIR:-$HOME/.cache/deskvm-agent-build}
manifest=guest/deskvm-coherence/Cargo.toml
# A shared target directory may hold a build of other sources with newer file times: rebuild
# the agent itself every time (its dependencies stay cached).
CARGO_TARGET_DIR="$target" cargo clean --release --locked -p deskvm-coherence --manifest-path "$manifest"
CARGO_TARGET_DIR="$target" cargo build --release --locked --manifest-path "$manifest"
mkdir -p "$out"
install -m 755 "$target/release/deskvm-coherence" "$out/deskvm-coherence"
strip "$out/deskvm-coherence" 2>/dev/null || true
python3 tools/coherence_version.py > "$out/deskvm-coherence.version"
echo "built: $out/deskvm-coherence ($(cat "$out/deskvm-coherence.version"), $(cargo --version))"
