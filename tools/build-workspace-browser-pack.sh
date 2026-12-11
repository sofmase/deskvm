#!/bin/sh
# Run on Debian arm64. The pack supplements DeskVM's pinned template-4 desktop image.
set -eu
[ "$#" -eq 2 ] || { echo "usage: $0 BUILT_DESKVM_COHERENCE OUTPUT.tar" >&2; exit 2; }
[ "$(dpkg --print-architecture)" = arm64 ]
binary=$(realpath "$1")
output=$(realpath -m "$2")
test -x "$binary"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT HUP INT TERM
cd "$stage"
install -m 0755 "$binary" deskvm-coherence
mkdir debs
cd debs
# Versions are from the signed Debian indexes for the builder. The Mac owner pins
# the resulting pack digest. Refresh both together for a newer browser release.
apt-get download firefox-esr libevent-2.1-7t64 libnspr4 libvpx9 >&2
for deb in *.deb; do dpkg-deb -f "$deb" Package Version Architecture; done > ../packages.txt
cd ..
tar --format=ustar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner -cf "$output" debs deskvm-coherence packages.txt
sha256sum "$output"
