#!/bin/sh
# Build the Debian base template on an arm64 or x86_64 Linux build machine, for its own
# architecture.
set -eu

case "$(uname -s)/$(uname -m)" in
  Linux/aarch64 | Linux/x86_64) supported=1 ;;
  *) supported='' ;;
esac
if [ -z "$supported" ] || [ "$(id -u)" != 0 ] || [ "$#" != 2 ]; then
  echo "Usage on arm64 or x86_64 Linux as root: $0 debian-13-generic-ARCH.qcow2 OUTPUT.qcow2 (ARCH: arm64 or amd64)" >&2
  exit 2
fi

base=$(realpath "$1")
output=$(realpath -m "$2")
[ -f "$base" ] && [ "$base" != "$output" ] && [ ! -e "$output" ] || exit 2
cd "$(dirname "$0")/.."
agent=guest/deskvm-coherence
scratch=$(mktemp -d "${TMPDIR:-/var/tmp}/deskvm-template.XXXXXXXX")
root="$scratch/root"
raw="$scratch/disk"
loop=''
agent_build=''
part="$output.part.$$"

detach() {
  if mountpoint -q "$root"; then
    umount -R "$root" || return 1
  fi
  if [ -n "$loop" ]; then
    losetup -d "$loop" || return 1
    loop=''
  fi
}

cleanup() {
  if [ -n "$agent_build" ]; then
    kill "$agent_build" 2>/dev/null || true
    wait "$agent_build" 2>/dev/null || true
  fi
  detach || return 1
  rm -rf "$scratch"
  rm -f "$part"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

target=${CARGO_TARGET_DIR:-$scratch/target}
binary=${DESKVM_COHERENCE_BINARY:-$target/release/deskvm-coherence}
if [ -z "${DESKVM_COHERENCE_BINARY:-}" ]; then
  CARGO_TARGET_DIR="$target" cargo build --locked --release --manifest-path "$agent/Cargo.toml" &
  agent_build=$!
fi

mkdir "$root"
qemu-img convert -f qcow2 -O raw "$base" "$raw"
qemu-img resize -f raw "$raw" 8G
loop=$(losetup --find --show --partscan "$raw")
growpart "$loop" 1
partx --update --nr 1 "$loop"
partition="${loop}p1"
result=0
e2fsck -pf "$partition" || result=$?
[ "$result" -le 1 ]
resize2fs "$partition"
mount "$partition" "$root"
grep -Eq '^13([.]|$)' "$root/etc/debian_version"
mount --bind /dev "$root/dev"
mount -t proc proc "$root/proc"
mount --bind /sys "$root/sys"

for path in etc/resolv.conf usr/sbin/policy-rc.d; do
  if [ -e "$root/$path" ] || [ -L "$root/$path" ]; then
    mv "$root/$path" "$scratch/$(basename "$path")"
  fi
done
cp -L /etc/resolv.conf "$root/etc/resolv.conf"
printf '#!/bin/sh\nexit 101\n' > "$root/usr/sbin/policy-rc.d"
chmod 755 "$root/usr/sbin/policy-rc.d"

chroot "$root" apt-get -o Acquire::Retries=3 update -q
chroot "$root" env DEBIAN_FRONTEND=noninteractive apt-get -o Acquire::Retries=3 -o Dpkg::Use-Pty=0 -q -y --no-install-recommends install \
  greetd dbus-user-session libpam-systemd openssh-server sudo cloud-init netplan.io systemd-resolved \
  kwin-wayland kwin-common kscreen qt6-wayland libgl1-mesa-dri xwayland waybar swaybg fuzzel foot \
  thunar adwaita-icon-theme pipewire pipewire-pulse wireplumber fonts-dejavu-core \
  python3-pygame python3-numpy
chroot "$root" apt-get clean
rm -rf "$root/var/lib/apt/lists"/*

# Debian's smaller cloud kernel can omit the sound device exposed by DeskVM, or uinput.
for modules in "$root"/usr/lib/modules/*; do
  chroot "$root" modinfo -k "$(basename "$modules")" virtio_snd >/dev/null
  # Apps mode's trackpad scrolling needs uinput (deskvm-coherence src/trackpad.rs).
  chroot "$root" modinfo -k "$(basename "$modules")" uinput >/dev/null
done

if [ -n "$agent_build" ]; then
  wait "$agent_build"
  agent_build=''
fi
install -D -m 755 "$binary" "$root/usr/local/bin/deskvm-coherence"
install -D -m 644 "$agent/deskvm-coherence.desktop" "$root/usr/share/applications/deskvm-coherence.desktop"
install -D -m 644 "$agent/deskvm-coherence.service" "$root/usr/lib/systemd/user/deskvm-coherence.service"
install -D -m 644 "$agent/70-deskvm-uinput.rules" "$root/usr/lib/udev/rules.d/70-deskvm-uinput.rules"
install -D -m 644 "$agent/deskvm-trackpad.quirks" "$root/usr/share/libinput/60-deskvm-trackpad.quirks"
sh guest/debian-desktop/install.sh "$root"
systemctl --root="$root" enable ssh.service systemd-networkd.service systemd-resolved.service
systemctl --root="$root" enable greetd.service
systemctl --root="$root" set-default graphical.target

install -d "$root/etc/systemd/system/greetd.service.d"
cat > "$root/usr/local/bin/deskvm-session" <<'EOF'
#!/bin/sh
export XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=KDE QT_QPA_PLATFORM=wayland
exec kwin_wayland --drm --xwayland --no-lockscreen --exit-with-session /usr/local/bin/deskvm-session-ready
EOF
cat > "$root/usr/local/bin/deskvm-session-ready" <<'EOF'
#!/bin/sh
set -eu
dbus-update-activation-environment --systemd DISPLAY WAYLAND_DISPLAY XDG_SESSION_TYPE XDG_CURRENT_DESKTOP
/usr/local/bin/deskvm-display &
display=$!
sleep infinity &
session=$!
trap 'kill "$display" "$session" 2>/dev/null || true; systemctl --user stop deskvm-coherence.service' EXIT
trap 'exit 0' INT TERM HUP
systemctl --user start deskvm-coherence.service
wait "$session"
EOF
chmod 755 "$root/usr/local/bin/deskvm-session" "$root/usr/local/bin/deskvm-session-ready"
printf '[Unit]\nAfter=cloud-final.service\n' > "$root/etc/systemd/system/greetd.service.d/deskvm.conf"
printf 'datasource_list: [NoCloud, None]\n' > "$root/etc/cloud/cloud.cfg.d/99-deskvm-template.cfg"
printf 'debian-13-base\n' > "$root/etc/deskvm-template"
touch "$root/etc/deskvm-wayland"
touch "$root/etc/deskvm-craterline-runtime"

# A new VM gets its own machine ID, SSH host keys and cloud-init state on first boot.
chroot "$root" cloud-init clean --logs --machine-id
rm -f "$root/etc/ssh/ssh_host_"* "$root/root/.bash_history"
for path in etc/resolv.conf usr/sbin/policy-rc.d; do
  rm -f "$root/$path"
  saved="$scratch/$(basename "$path")"
  if [ -e "$saved" ] || [ -L "$saved" ]; then
    mv "$saved" "$root/$path"
  fi
done

fstrim "$root" || true
sync
detach
qemu-img convert -f raw -O qcow2 -c "$raw" "$part"
qemu-img check -f qcow2 "$part"
mv "$part" "$output"
echo "Built $output"
