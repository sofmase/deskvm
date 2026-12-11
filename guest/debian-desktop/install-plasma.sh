#!/bin/sh
# Upgrade a DeskVM Debian 13 guest to a normal Plasma Wayland session.
set -eu
test -f /etc/deskvm-template
test -x /usr/local/bin/deskvm-session
/usr/local/sbin/deskvm-install-quick-app desktop "${1:?missing desktop user}"
install -d /var/lib/deskvm
exec 9>/var/lib/deskvm/apt.lock
flock -w 300 9
[ ! -e /var/lib/deskvm/plasma-installed ] || exit 0
touch /var/lib/deskvm/plasma-attempted

export DEBIAN_FRONTEND=noninteractive
apt-get -q -o Acquire::Retries=3 update
apt-get -q -y --no-install-recommends -o Acquire::Retries=3 -o DPkg::Lock::Timeout=300 \
    -o Dpkg::Use-Pty=0 install plasma-desktop plasma-workspace breeze systemsettings konsole \
    kscreen plasma-pa powerdevil polkit-kde-agent-1
test -x /usr/bin/startplasma-wayland

# Plasma takes logind's power-key inhibitor and then ignores the key: DeskVM's Shut Down and
# Restart press the VM's power button, so let logind take it.
install -d /etc/systemd/logind.conf.d
cat > /etc/systemd/logind.conf.d/deskvm-power.conf <<'DESKVM_POWER'
# deskvm: Shut down / Restart in deskvm (the VM power button) powers off.
[Login]
HandlePowerKey=poweroff
PowerKeyIgnoreInhibited=yes
DESKVM_POWER
systemctl reload systemd-logind || true

# Keep greetd's existing autologin and the original small session as a fallback.
install -d /etc/xdg/autostart
for service in deskvm-desktop deskvm-background waybar; do
    dropin=/etc/systemd/user/$service.service.d
    install -d "$dropin"
    cat > "$dropin/plasma.conf" <<'EOF'
[Unit]
ConditionEnvironment=!DESKVM_PLASMA=1
EOF
done

cat > /etc/systemd/user/deskvm-display.service <<'EOF'
[Unit]
Description=DeskVM display follows the Mac window
PartOf=graphical-session.target

[Service]
ExecStart=/usr/local/bin/deskvm-display
EOF

cat > /etc/xdg/autostart/deskvm-plasma.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=DeskVM Plasma integration
OnlyShowIn=KDE;
Exec=systemctl --user start --no-block deskvm-display.service deskvm-coherence.service
NoDisplay=true
EOF

session=/usr/local/bin/deskvm-session
if [ ! -e "$session-quick" ]; then
    install -m 755 "$session" "$session-quick"
fi
next=$(mktemp "$session.XXXXXXXX")
trap 'rm -f "$next"' EXIT
cat > "$next" <<'EOF'
#!/bin/sh
if [ -f /var/lib/deskvm/plasma-installed ]; then
    export XDG_SESSION_TYPE=wayland XDG_SESSION_DESKTOP=KDE XDG_CURRENT_DESKTOP=KDE DESKVM_PLASMA=1
    systemctl --user import-environment DESKVM_PLASMA
    if /usr/bin/startplasma-wayland; then
        exit 0
    fi
    systemctl --user unset-environment DESKVM_PLASMA
    unset DESKVM_PLASMA XDG_SESSION_DESKTOP
fi
exec /usr/local/bin/deskvm-session-quick
EOF
chmod 755 "$next"
mv -f "$next" "$session"
touch /var/lib/deskvm/plasma-installed
