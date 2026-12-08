#!/bin/sh
# Rebuild, reinstall and restart deskvm, then start the given VMs (shut down cleanly first, so
# no suspend file is written). Usage: tools/restart.sh [VM...]
set -e
cd "$(dirname "$0")/.."
./build.sh >/dev/null
D=target/release/deskvm
for vm in "$@"; do
  $D stop "$vm" >/dev/null 2>&1 || true
  i=0
  while [ $i -lt 60 ] && ! $D status "$vm" 2>/dev/null | grep -q stopped; do sleep 2; i=$((i + 1)); done
done
$D quit >/dev/null 2>&1 || true
i=0
while [ $i -lt 30 ] && $D list >/dev/null 2>&1 && pgrep -f "deskvm( |$)|deskvm gui" >/dev/null; do sleep 1; i=$((i + 1)); done
./install.sh >/dev/null
APP="$HOME/Applications/deskvm.app"; [ -d /Applications/deskvm.app ] && APP=/Applications/deskvm.app
if [ $# -gt 0 ]; then open "$APP" --args gui --start "$1"; else open "$APP"; fi
sleep 3
shift 2>/dev/null || true
for vm in "$@"; do "$APP/Contents/MacOS/deskvm" start "$vm"; done
echo "restarted: $APP"
