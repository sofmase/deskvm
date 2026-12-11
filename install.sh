#!/bin/sh
# Install deskvm.app into /Applications (or ~/Applications) and put `deskvm` on PATH.
set -e
with_skill=0
case "${1:-}" in
  --with-skill) with_skill=1; shift ;;
  "") ;;
  *) echo "Usage: ./install.sh [--with-skill [skill install options]]" >&2; exit 2 ;;
esac
caller_dir=$PWD
cd "$(dirname "$0")"
# Build the current checkout before replacing an installed bundle. Cargo reuses unchanged targets.
./build.sh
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
if [ "$with_skill" = 1 ]; then
  (cd "$caller_dir" && "$DEST/deskvm.app/Contents/MacOS/deskvm" skill install "$@")
else
  echo "Optional agent skill: deskvm skill install --global"
fi
