#!/bin/sh
# Rebuild, reinstall and restart deskvm, then start the given VMs. Each VM is suspended (its
# memory saved, so starting it resumes the session where it was) or, when it cannot be, shut
# down cleanly; if one does not stop within 3 minutes, nothing is quit.
# Usage: tools/restart.sh [VM...]
set -e
cd "$(dirname "$0")/.."
./build.sh >/dev/null
D=target/release/deskvm
for vm in "$@"; do
  case "$($D suspend "$vm" 2>&1)" in
    suspending*) ;;
    *) $D stop "$vm" >/dev/null 2>&1 || true ;;
  esac
  i=0
  until $D status "$vm" 2>/dev/null | grep -qxE "stopped|suspended"; do
    i=$((i + 1))
    if [ $i -gt 90 ]; then echo "$vm did not shut down: not restarting" >&2; exit 1; fi
    sleep 2
  done
done
# The instance that owns this root's control socket (other roots, e.g. agents' DESKVM_ROOT
# test instances, are left alone).
ROOT="${DESKVM_ROOT:-$HOME/vms}"
OLD=$(lsof -t "$ROOT/.deskvm.sock" 2>/dev/null | head -1 || true)
$D quit >/dev/null 2>&1 || true
# Wait for it to exit: a new one would see its control socket and just hand over.
i=0
while [ -n "$OLD" ] && kill -0 "$OLD" 2>/dev/null; do
  i=$((i + 1))
  if [ $i -gt 90 ]; then echo "old deskvm (pid $OLD) still running" >&2; exit 1; fi
  sleep 1
done
./install.sh >/dev/null
APP="$HOME/Applications/deskvm.app"; [ -d /Applications/deskvm.app ] && APP=/Applications/deskvm.app
if [ $# -gt 0 ]; then open "$APP" --args gui --start "$1"; else open "$APP"; fi
sleep 3
shift 2>/dev/null || true
for vm in "$@"; do "$APP/Contents/MacOS/deskvm" start "$vm"; done
echo "restarted: $APP"
