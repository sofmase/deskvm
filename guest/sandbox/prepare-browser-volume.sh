#!/bin/sh
# Runs on the Mac with a private directory containing the checksum-verified runtime tar.
set -eu
umask 022
export COPYFILE_DISABLE=1
mkdir packages runtime
/usr/bin/tar -xf browser.tar -C packages
/usr/bin/install -m 0755 packages/deskvm-coherence runtime/deskvm-coherence
for deb in packages/debs/*.deb; do
    /usr/bin/tar -xOf "$deb" data.tar.xz > package.tar.xz
    /usr/bin/tar -xf package.tar.xz --no-same-owner -C runtime
done
test -x runtime/usr/lib/firefox-esr/firefox-esr
test -f runtime/usr/lib/aarch64-linux-gnu/libnspr4.so
test -f runtime/usr/lib/aarch64-linux-gnu/libvpx.so.9
test -f runtime/usr/lib/aarch64-linux-gnu/libevent-2.1.so.7
# Linux UDF readers cannot resolve the symlink records emitted by hdiutil.
# Resolve the one absolute Debian link inside the verified tree before copying.
test "$(/usr/bin/readlink runtime/usr/share/firefox-esr/browser/defaults/syspref)" = /etc/firefox-esr
/bin/ln -sfn ../../../../../etc/firefox-esr runtime/usr/share/firefox-esr/browser/defaults/syspref
/bin/cp -RL runtime media
/usr/bin/hdiutil makehybrid -quiet -udf -udf-version 1.50 -default-volume-name DESKVM_BROWSER -o volume.iso media
