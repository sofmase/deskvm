#!/bin/sh
# Build and sign deskvm (Virtualization.framework refuses unsigned callers).
# Signs a copy and moves it into place, so a running deskvm keeps its own binary intact.
set -e
cd "$(dirname "$0")"
cargo build --release
cp target/release/deskvm target/release/deskvm.new
codesign --force --sign - --entitlements deskvm.entitlements target/release/deskvm.new
mv -f target/release/deskvm.new target/release/deskvm
# deskvm-net: the network helper (gvproxy + Tailscale, NetBird, WireGuard). Optional: deskvm falls
# back to gvproxy when it is missing and no private network is set.
if command -v go >/dev/null 2>&1; then
  (cd net && go build -trimpath -ldflags "-s -w" -o ../target/release/deskvm-net.new .)
  mv -f target/release/deskvm-net.new target/release/deskvm-net
  echo "built: $(pwd)/target/release/deskvm-net"
else
  echo "go not found: skipping deskvm-net (private networks unavailable)"
fi
echo "built: $(pwd)/target/release/deskvm"
