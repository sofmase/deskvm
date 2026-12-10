#!/bin/sh
# Runs as root in the Debian guest. Quick Launch passes a fixed app ID.
set -eu

case "${1:-}" in
    desktop) packages= ;;
    firefox) packages='firefox-esr fonts-noto-color-emoji' ;;
    dolphin) packages='dolphin qt6-wayland kf6-breeze-icon-theme' ;;
    craterline) packages='python3-pygame python3-numpy fonts-dejavu-core' ;;
    *) exit 2 ;;
esac

install -d /var/lib/deskvm
exec 9>/var/lib/deskvm/apt.lock
flock -w 300 9

screencast=/usr/lib/aarch64-linux-gnu/qt6/plugins/kwin/plugins/screencast.so
if [ ! -r "$screencast" ] || [ ! -x /usr/bin/kwin_wayland ]; then
    packages="$packages kwin-wayland kwin-common kscreen libgl1-mesa-dri xwayland
        waybar swaybg fuzzel foot pipewire pipewire-pulse wireplumber fonts-dejavu-core"
fi

missing=
for package in $packages; do
    status=$(dpkg-query -W -f='${db:Status-Status}' "$package" 2>/dev/null) || status=
    [ "$status" = installed ] || missing="$missing $package"
done

if [ -n "$missing" ]; then
    log=/var/log/deskvm-quick-apps.log
    export DEBIAN_FRONTEND=noninteractive
    if ! {
        dpkg --configure -a &&
        apt-get -q -o Acquire::Retries=3 -o Acquire::http::Timeout=30 update &&
        apt-get -q -y --no-install-recommends -o Acquire::Retries=3 \
            -o Acquire::http::Timeout=30 -o DPkg::Lock::Timeout=300 install $missing
    } >"$log" 2>&1; then
        tail -n 12 "$log" >&2
        exit 1
    fi
fi

test -r "$screencast"
if grep -qx 'debian-13-base' /etc/deskvm-template; then
    # The SSH login has already started the user manager. Load and activate the
    # units installed since that login so the first Wayland session can capture windows.
    user_manager="${2:?missing desktop user}@.host"
    if ! systemctl --user --machine="$user_manager" is-active --quiet pipewire.socket; then
        systemctl --user --machine="$user_manager" daemon-reload
        systemctl --user --machine="$user_manager" start pipewire.socket pipewire-pulse.socket wireplumber.service
    fi
    # The base image boots with SSH and a console. Start Wayland only when requested.
    if ! systemctl is-enabled --quiet greetd.service; then
        systemctl set-default graphical.target
        systemctl enable greetd.service
    fi
    systemctl start greetd.service
fi
