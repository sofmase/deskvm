#!/bin/sh
set -eu
work=/run/deskvm-browser
mkdir -p "$work/source" "$work/files"
mount -t iso9660 -o ro,nodev,nosuid,noexec /dev/vdb "$work/source"
tar -xf "$work/source/browser.tar" -C "$work/files"
umount "$work/source"
export DEBIAN_FRONTEND=noninteractive
dpkg -i "$work"/files/debs/*.deb >/var/log/deskvm-browser-install.log 2>&1
install -m 0755 "$work/files/deskvm-coherence" /usr/local/bin/deskvm-coherence
rm -rf "$work/files"
systemctl mask --now ssh.socket ssh.service
systemctl --global mask deskvm-coherence.service
systemctl daemon-reload
systemctl enable --now deskvm-preview.service
ln -sf browser-start /usr/local/lib/deskvm/browser-session
touch /run/deskvm-browser-ready
systemctl enable greetd
systemctl --no-block start greetd
