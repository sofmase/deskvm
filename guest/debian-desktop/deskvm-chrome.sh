#!/bin/sh
set -eu

export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
runtime="$XDG_RUNTIME_DIR/deskvm-chrome"
state="$HOME/.local/share/deskvm/chrome"
service=org.freedesktop.secrets
object=/org/freedesktop/secrets
unit=deskvm-chrome-keyring.service

if [ "${1:-}" = --keyring ]; then
    # This process has its own D-Bus session. Plasma can keep its own wallet.
    umask 077
    mkdir -p "$state" "$runtime/keyring"
    if ! mountpoint -q /run/deskvm; then
        sudo -n install -d /run/deskvm
        sudo -n mount -t virtiofs -o ro deskvm-meta /run/deskvm
    fi
    password=$(sudo -n cat /run/deskvm/chrome-keyring)
    if [ "${#password}" != 64 ]; then
        echo 'The DeskVM Chrome keyring password is missing or invalid.' >&2
        exit 1
    fi
    case "$password" in
        *[!0123456789abcdef]*) exit 1 ;;
    esac
    printf '%s\n' "$DBUS_SESSION_BUS_ADDRESS" > "$runtime/bus"
    # gnome-keyring reads the password from stdin, not the command line or environment.
    printf '%s' "$password" |
        XDG_DATA_HOME="$state" gnome-keyring-daemon --foreground --unlock \
            --components=secrets --control-directory="$runtime/keyring"
    exit
fi

if ! systemctl --user --quiet is-active "$unit"; then
    systemd-run --user --quiet --collect --unit="$unit" --property=Type=exec \
        --property=RuntimeDirectory=deskvm-chrome --property=RuntimeDirectoryMode=0700 \
        /usr/bin/dbus-run-session -- /usr/local/bin/deskvm-chrome --keyring ||
        systemctl --user --quiet is-active "$unit"
fi

keyring_bus() {
    busctl --address="$address" --timeout=1 "$@"
}

unlocked=false
for attempt in $(seq 1 25); do
    if [ -s "$runtime/bus" ]; then
        address=$(cat "$runtime/bus")
        if [ "$(keyring_bus call org.freedesktop.DBus /org/freedesktop/DBus \
            org.freedesktop.DBus NameHasOwner s "$service" 2>/dev/null)" = 'b true' ]; then
            collection=$(keyring_bus call "$service" "$object" org.freedesktop.Secret.Service \
                ReadAlias s default 2>/dev/null | awk -F '"' '{print $2}')
            if [ "$collection" = / ]; then
                if keyring_bus call "$service" "$object" org.freedesktop.Secret.Service \
                    SetAlias so default "$object/collection/login" >/dev/null 2>&1; then
                    collection="$object/collection/login"
                fi
            fi
            if [ -n "$collection" ] && [ "$(keyring_bus get-property "$service" "$collection" \
                org.freedesktop.Secret.Collection Locked 2>/dev/null)" = 'b false' ]; then
                unlocked=true
                break
            fi
        fi
    fi
    sleep 0.2
done

if [ "$unlocked" != true ]; then
    echo 'DeskVM could not unlock the encrypted Chrome keyring.' >&2
    exit 1
fi
[ "${1:-}" != --prepare ] || exit 0

# Keep any existing Chrome profile with its original backend.
export DBUS_SESSION_BUS_ADDRESS="$address"
exec google-chrome-stable --ozone-platform=wayland --password-store=gnome-libsecret \
    --user-data-dir="$state/profile" --no-default-browser-check --new-window about:blank
