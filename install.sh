#!/bin/sh
# Install deskvm.app into /Applications (or ~/Applications) and put `deskvm` on PATH.
set -e
cd "$(dirname "$0")"
[ -d target/release/deskvm.app ] || ./build.sh
if [ -w /Applications ]; then DEST=/Applications; else DEST="$HOME/Applications"; mkdir -p "$DEST"; fi
rm -rf "$DEST/deskvm.app.new"
cp -R target/release/deskvm.app "$DEST/deskvm.app.new"
rm -rf "$DEST/deskvm.app"
mv "$DEST/deskvm.app.new" "$DEST/deskvm.app"
echo "installed: $DEST/deskvm.app"
BIN=""
for d in /opt/homebrew/bin /usr/local/bin "$HOME/.local/bin" "$HOME/bin"; do
  if [ -d "$d" ] && [ -w "$d" ]; then BIN="$d"; break; fi
done
if [ -z "$BIN" ]; then BIN="$HOME/.local/bin"; mkdir -p "$BIN"; fi
ln -sf "$DEST/deskvm.app/Contents/MacOS/deskvm" "$BIN/deskvm"
echo "linked: $BIN/deskvm"
case ":$PATH:" in *":$BIN:"*) ;; *) echo "add $BIN to your PATH to run deskvm from a terminal" ;; esac
