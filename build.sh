#!/bin/sh
# Build and sign deskvm (Virtualization.framework refuses unsigned callers).
# Signs a copy and moves it into place, so a running deskvm keeps its own binary intact.
set -e
cd "$(dirname "$0")"
cargo build --release
cp target/release/deskvm target/release/deskvm.new
codesign --force --sign - --entitlements deskvm.entitlements target/release/deskvm.new
mv -f target/release/deskvm.new target/release/deskvm
echo "built: $(pwd)/target/release/deskvm"
