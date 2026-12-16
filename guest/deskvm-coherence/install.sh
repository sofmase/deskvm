#!/bin/sh
# Install deskvm-coherence (Apps mode, guest side) in a KDE Plasma Wayland guest.
# Run as the desktop user from this directory, after `cargo build --release`
# (or pass the binary: ./install.sh path/to/deskvm-coherence). Uses sudo for the system files.
set -eu
cd "$(dirname "$0")"
BIN=${1:-${CARGO_TARGET_DIR:-target}/release/deskvm-coherence}
[ -x "$BIN" ] || { echo "build first: cargo build --release (no $BIN)" >&2; exit 1; }

sudo install -D -m 755 "$BIN" /usr/local/bin/deskvm-coherence
# KWin authorizes restricted Wayland interfaces by matching the client's executable with the
# Exec= of an installed .desktop file (X-KDE-Wayland-Interfaces).
sudo install -D -m 644 deskvm-coherence.desktop /usr/share/applications/deskvm-coherence.desktop
sudo install -D -m 644 deskvm-coherence.service /usr/lib/systemd/user/deskvm-coherence.service
# Every user's session starts it.
sudo systemctl --global enable deskvm-coherence.service

# Mac trackpad scrolling goes through a virtual touchpad (src/trackpad.rs). It needs
# /dev/uinput, and libinput must not drop its fast flicks as touch jumps (read when KWin starts).
sudo install -D -m 644 70-deskvm-uinput.rules /usr/lib/udev/rules.d/70-deskvm-uinput.rules
sudo install -D -m 644 deskvm-trackpad.quirks /usr/share/libinput/60-deskvm-trackpad.quirks
sudo modprobe uinput 2>/dev/null || true
sudo udevadm control --reload 2>/dev/null || true
sudo udevadm trigger --action=change --subsystem-match=misc --sysname-match=uinput 2>/dev/null || true
sudo udevadm settle --timeout=10 2>/dev/null || true

# The old private compositor (guest/deskvm-apps) used the same vsock port.
if [ -e /usr/lib/systemd/user/deskvm-apps.service ] || [ -e "$HOME/.config/systemd/user/deskvm-apps.service" ]; then
    systemctl --user disable --now deskvm-apps.service 2>/dev/null || true
    sudo systemctl --global disable deskvm-apps.service 2>/dev/null || true
fi

# Refresh KDE's service cache so KWin sees the .desktop file now.
if [ -n "${DBUS_SESSION_BUS_ADDRESS:-}" ] || [ -S "/run/user/$(id -u)/bus" ]; then
    export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
    export DBUS_SESSION_BUS_ADDRESS=${DBUS_SESSION_BUS_ADDRESS:-unix:path=$XDG_RUNTIME_DIR/bus}
    for k in kbuildsycoca6 kbuildsycoca5; do
        command -v $k >/dev/null 2>&1 && { $k >/dev/null 2>&1 || true; break; }
    done
    systemctl --user daemon-reload
    # Restart it in a running Wayland session. Otherwise the session starts it: started now
    # (a console-only VM, a session still starting) it would fail and hit its start limit.
    # DESKVM_AGENT_KEEP_RUNNING=1: a running agent keeps its session; the next one starts this.
    wd=$(systemctl --user show-environment 2>/dev/null | sed -n 's/^WAYLAND_DISPLAY=//p')
    if [ "${DESKVM_AGENT_KEEP_RUNNING:-0}" = 1 ]; then
        :
    elif [ -n "$wd" ] && [ -S "$XDG_RUNTIME_DIR/$wd" ]; then
        systemctl --user restart deskvm-coherence.service || true
    else
        systemctl --user try-restart deskvm-coherence.service || true
    fi
    systemctl --user --no-pager --lines=5 status deskvm-coherence.service || true
fi
echo "installed /usr/local/bin/deskvm-coherence (user service deskvm-coherence.service)"
