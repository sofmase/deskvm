#!/bin/sh
set -eu
runtime=/run/deskvm-browser-runtime
mkdir -p "$runtime"
mount -t udf -o ro,nodev,nosuid,uid=0,gid=0,dmode=0555,mode=0555 /dev/vdc "$runtime"
test -x "$runtime/usr/lib/firefox-esr/firefox-esr"
test -x "$runtime/deskvm-coherence"
# Firefox expects its Debian layout, including relative resource links and system preferences.
for path in /usr/lib/firefox-esr /usr/share/firefox-esr /etc/firefox-esr; do
    mkdir -p "$path"
    mount --bind "$runtime$path" "$path"
done
install -m 0644 "$runtime/usr/share/applications/firefox-esr.desktop" /usr/share/applications/
install -m 0755 "$runtime/deskvm-coherence" /usr/local/bin/deskvm-coherence
if [ -f /run/deskvm-prepare-ready ]; then
    # The sealed image already has its units, session link and service masks.
    systemctl start deskvm-preview.service
    touch /run/deskvm-browser-ready
    systemctl --no-block start greetd
    exit 0
fi
systemctl mask --now ssh.socket ssh.service
systemctl --global mask deskvm-coherence.service
systemctl daemon-reload
systemctl enable --now deskvm-preview.service
ln -sf browser-start /usr/local/lib/deskvm/browser-session
touch /run/deskvm-browser-ready
systemctl enable greetd
systemctl --no-block start greetd
