#!/bin/sh
# Cold build in an isolated disposable VM. No Mac login, SSH key or user
# workspace is available. The next boot must go through NoCloud again.
set -eu
recipe=$1
nonce=$2
phase=media
finish() {
    if [ "$?" != 0 ]; then
        printf '\nDESKVM-BUILD-FAILED %s\n' "$phase" >/dev/hvc0
        systemctl --no-block poweroff
    fi
}
trap finish EXIT
mkdir /run/packages /run/pack
mount -o ro,nosuid,nodev,noexec /dev/vdb /run/pack
tar -xf /run/pack/browser.tar -C /run/packages debs
umount /run/pack
phase=install
export DEBIAN_FRONTEND=noninteractive
dpkg -i /run/packages/debs/*.deb >/run/install.log 2>&1
test "$(dpkg-query -W -f='${db:Status-Status}' firefox-esr)" = installed
test -x /usr/bin/firefox-esr
test -f /usr/share/applications/firefox-esr.desktop
test -z "$(dpkg --audit)"
touch /etc/deskvm-firefox-prepared
phase=clean
# Leave the first-boot services enabled. Stop volatile state writers only
# for this boot, before clearing the builder identity.
systemctl mask --runtime --now systemd-random-seed.service systemd-machine-id-commit.service
systemctl stop ssh.socket ssh.service
systemctl stop systemd-networkd.socket systemd-networkd.service
cloud-init clean --logs --machine-id
rm -rf /var/lib/cloud /var/lib/dhcp /var/lib/systemd/network /var/log/journal
rm -f /etc/ssh/ssh_host_* /var/lib/systemd/random-seed /root/.bash_history
rm -f /var/lib/dbus/machine-id
ln -s /etc/machine-id /var/lib/dbus/machine-id
printf 'uninitialized\n' >/etc/machine-id
printf 'debian\n' >/etc/hostname
rm -f /etc/systemd/system/deskvm-prepared-seal.service /usr/local/sbin/deskvm-prepare-firefox
test -z "$(find /etc/ssh -name 'ssh_host_*' -print -quit)"
test ! -e /var/lib/cloud
test -z "$(ls -A /home)"
test ! -e /var/lib/systemd/random-seed
test "$(cat /etc/machine-id)" = uninitialized
sync
printf '\nDESKVM-PREPARED %s %s\n' "$recipe" "$nonce" >/dev/hvc0
systemctl --no-block poweroff
