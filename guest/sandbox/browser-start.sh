#!/bin/sh
# greetd starts this KWin session as a dedicated, unprivileged browser user.
set -eu
export XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=KDE QT_QPA_PLATFORM=wayland MOZ_ENABLE_WAYLAND=1
umask 077
test -f /run/deskvm-browser-ready
if [ "${0##*/}" != browser-session ]; then
    exec kwin_wayland --drm --no-lockscreen --no-global-shortcuts --exit-with-session /usr/local/lib/deskvm/browser-session
fi
dbus-update-activation-environment --systemd WAYLAND_DISPLAY XDG_RUNTIME_DIR XDG_SESSION_TYPE XDG_CURRENT_DESKTOP
/usr/local/bin/deskvm-coherence --workspace --vsock-port 7111 2>"$XDG_RUNTIME_DIR/deskvm-browser.log" &
bridge=$!
trap 'kill "$bridge" 2>/dev/null || true' EXIT
mkdir -p "$HOME/firefox-profile"
LD_LIBRARY_PATH=/run/deskvm-browser-runtime/usr/lib/aarch64-linux-gnu \
    /usr/lib/firefox-esr/firefox-esr --no-remote --kiosk --profile "$HOME/firefox-profile" http://127.0.0.1:8173/
