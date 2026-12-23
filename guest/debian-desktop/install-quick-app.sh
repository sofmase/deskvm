#!/bin/sh
# Runs as root in the Debian guest. Quick Launch passes a fixed app ID.
set -eu
desktop_user=${2:-}

case "${1:-}" in
    desktop) packages= ;;
    firefox)
        packages=firefox-esr
        # A prepared desktop already includes the browser. Supplemental
        # fonts must not force a package download before the first window.
        if [ ! -e /etc/deskvm-firefox-prepared ]; then
            packages="$packages fonts-noto-color-emoji"
        fi
        ;;
    chrome) packages='google-chrome-stable gnome-keyring' ;;
    dolphin) packages='dolphin kf6-breeze-icon-theme' ;;
    craterline) packages='python3-pygame python3-numpy fonts-dejavu-core' ;;
    *) exit 2 ;;
esac
# kscreen-doctor uses the Qt Wayland plugin even when the selected app does not use Qt.
packages="$packages qt6-wayland"

install -d /var/lib/deskvm
exec 9>/var/lib/deskvm/apt.lock
flock -w 300 9

screencast=/usr/lib/$(uname -m)-linux-gnu/qt6/plugins/kwin/plugins/screencast.so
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
    set --
    case " $missing " in
        *" google-chrome-stable "*)
            if [ ! -f /etc/apt/sources.list.d/google-chrome.sources ] &&
               [ ! -f /etc/apt/sources.list.d/google-chrome.list ]; then
                # Scope the bootstrap key to Chrome's repository. The installed package
                # supplies its own signed source for later updates.
                scratch=$(mktemp -d)
                trap 'rm -rf "$scratch"' EXIT
                chmod 755 "$scratch"
                key="$scratch/google.asc"
                if ! /usr/lib/apt/apt-helper download-file \
                    https://dl.google.com/linux/linux_signing_key.pub "$key" >"$log" 2>&1; then
                    tail -n 12 "$log" >&2
                    exit 1
                fi
                chmod 644 "$key"
                sources="$scratch/sources.list"
                if [ -f /etc/apt/sources.list ]; then
                    cat /etc/apt/sources.list >"$sources"
                fi
                printf '\ndeb [arch=%s signed-by=%s,%s] %s stable main\n' \
                    "$(dpkg --print-architecture)" "$key" EB4C1BFD4F042F6DDDCCEC917721F63BD38B4796 \
                    https://dl.google.com/linux/chrome-stable/deb/ >>"$sources"
                set -- -o "Dir::Etc::sourcelist=$sources"
            fi
            ;;
    esac
    if ! {
        dpkg --configure -a &&
        apt-get "$@" -q -o Acquire::Retries=3 -o Acquire::http::Timeout=30 update &&
        apt-get "$@" -q -y --no-install-recommends -o Acquire::Retries=3 \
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
    user_manager="${desktop_user:?missing desktop user}@.host"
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
