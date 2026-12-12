# deskvm

A native macOS app for Linux desktop VMs on Apple silicon, written in Rust on Apple's
Virtualization.framework. It aims to make each thing the open-source tools do (Lima, UTM, Tart)
one click instead of a config file.

- **Library window**: a sidebar of VMs and a detail view with Overview, Hardware, Storage,
  Network, Sharing, Snapshots and Logs, all live.
- **KDE Plasma desktop** set up by cloud-init: autologin, Retina scaling, Mac keyboard
  (⌘ acts as Ctrl), clipboard sharing, sound.
- **Display** follows the window, sharp (2×) or fast (1×), remembered per VM with full screen.
- **Networking that works behind VPNs and Zscaler**: gvproxy user-mode networking with a
  Lima-style relay, automatic port forwarding of whatever the guest listens on.
- **Private networks without touching the guest**: join Tailscale (or Headscale), NetBird,
  Cloudflare WARP (free) or Cloudflare One, or any WireGuard VPN (Surfshark, Mullvad, Proton…) per VM. `deskvm-net` runs the client on the
  Mac; the VM shows up under its own name and is reachable on every port.
- **Craterline**, an original turn-based artillery game, comes installed in the Ubuntu, Fedora and Debian guests (Games
  menu and desktop icon; `games=0` in `vm.conf` to skip it).
- **Disks** grow with one button, even while running; APFS snapshots and clones are instant.
- **Shared folders** from the Mac, live, at `/mnt/mac/<name>`.
- **Suspend and resume**: quitting saves running VMs' memory; the next start resumes.
- Disk caching is Cached + Fsync, as in Lima: the default corrupts ext4 on Apple silicon.

## One Mac, two browsers

Choose **Quick Launch → New Dedicated Browser…**, name it **GitLab Owner** and enter an optional starting hostname. DeskVM creates a separate Linux VM and a Mac shortcut. Drag it to your Dock and use the ordinary website. Sign-ins and downloads stay on that guest disk. The Mac administers the VM and the website still determines the account’s permissions.

Use [personal workspaces](docs/PERSONAL-WORKSPACES.md) to create a browser or terminal, save a versioned setup and let each colleague sign in independently. For limited access to a specific monitoring record, try the optional [self-hosted check service](integrations/access/README.md) with synthetic data. Run `deskvm skill show` for the bundled agent instructions.

See the [workspace roadmap](docs/WORKSPACE-ROADMAP.md) for design decisions, current limits and pilot criteria.

## Install on macOS

Download `deskvm-<version>-macos-arm64.dmg` from [GitHub Releases](https://github.com/sofmase/deskvm/releases),
open it, and drag `deskvm.app` to Applications. The DMG includes the networking helper and runs on
Apple silicon. Check the release notes for its signing status. The initial `v0.1.0` preview uses
ad hoc signing, so Gatekeeper may require approval.

For Terminal commands, open DeskVM and choose **VMs → Install Terminal Command**. This links
`deskvm` into `~/.local/bin` and makes it available in new zsh or Bash login windows. Other shells
can add `~/.local/bin` to their PATH. The **Copy** button next to a VM's SSH command also works
before this setup by using the app's full path.

## Build

```sh
./build.sh          # cargo build --release, then codesign with the virtualization entitlement
./target/release/deskvm          # opens the library window
```

Needs Xcode command line tools, Rust, and Go. `build.sh` also builds `deskvm-net` (in `net/`),
the user-mode network helper; without Go, deskvm uses `gvproxy` (from Podman or
gvisor-tap-vsock) if it is installed, without private networks.

New VMs start with Cloudflare WARP when the bundled network helper is available. While WARP is
active, guest internet connections and DNS wait for the tunnel to connect. Set another provider
or turn it off from the **Network** tab. For a VM using macOS NAT, choose **Enable Cloudflare
WARP** in its **Network** tab. A running VM asks you to approve a restart. The VM keeps its guest
IP and disk, and DeskVM assigns a local SSH port.

### Omarchy Desktop pilot

Choose **New VM → Omarchy · Desktop Pilot**. The first use downloads and verifies about
3.3 GB from the [Try Omarchy ARM64 release](https://github.com/omacom/try-omarchy/releases/tag/v1.5.0).
DeskVM prepares a reusable sparse disk and clones it for new VMs on APFS. Allow at least
20 GB for the VM disk. Omarchy completes setup and signs in to the Hyprland desktop
automatically. The pilot runs in the VM window.

DeskVM starts the pilot with Cloudflare WARP when the bundled network helper is available.
Use `deskvm ssh NAME` to connect as `deskvm` with the VM's SSH key. If you need to use
`sudo`, the generated first-boot password is in `~/.config/deskvm/initial-password` inside
the guest. Use `passwd` to change it.

### Debian quick launch

Click the **DeskVM icon on the right side of the macOS menu bar**, or **Quick Launch** next to
**New VM** in the library. Both open the same menu with Firefox, Google Chrome, Terminal, Dolphin and Craterline at the
top. Each VM has its own **Controls** submenu, and running VMs have **All Apps**.
You can also use **VMs → Quick Launch** from the app menu.

If the icon is missing on macOS Tahoe, check **System Settings → Menu Bar → Allow in the Menu Bar**.
In a reported case, macOS also hid DeskVM when its launching app's entry was switched off.
The shortcuts are also available from the DeskVM window menu.

DeskVM uses the selected Debian VM, finds an existing one, or creates a 4-CPU, 4-GB VM with a
12-GB sparse disk. Creating the first Debian VM downloads the lightweight desktop image to
the local cache. Interrupted downloads resume and DeskVM verifies the image before use.

The VM boots into a lightweight Wayland desktop with an application menu, terminal, and file
manager. Open it from **Show Desktop** in the VM's **Controls**. **Terminal** in Quick Launch
opens an SSH session in macOS Terminal as soon as Debian is ready. Browser and Dolphin
packages are installed on demand in the same VM. The progress panel reports setup and
installation errors. Choose the app again to retry.

For a standard KDE Plasma Wayland desktop, select the running Debian VM in DeskVM and choose
**Overview → Desktop → Install KDE Plasma**. The guest downloads the packages in the background.
When DeskVM shows **Restart VM**, restart and choose **Show Desktop** for the Plasma panel,
application menu, file manager and System Settings. Quick Launch is available in either session.
In Apps Mode, DeskVM prevents Plasma from locking automatically when idle. If Debian is already
locked, DeskVM shows its desktop and continues Quick Launch after you unlock it.
Use 4 CPUs and 6 GB of RAM when running Firefox with the full Plasma desktop.

The desktop image includes SSH, deskvm-coherence, and Craterline's dependencies. DeskVM
installs the current Craterline from its app bundle as soon as it reaches the guest over SSH.
Firefox ESR and Dolphin come from Debian's
package repositories. Google Chrome Stable comes from Google's signed ARM64 repository and is
installed on first selection. Chrome Quick Launch uses a persistent DeskVM profile and an
automatically unlocked, encrypted keyring. Google's terms appear when that profile first opens.
An existing Chrome profile is available from the guest's application launcher. The VM's Chrome
keyring key lives on the Mac outside the guest disk and accompanies VM clones and exports.
You can install additional Debian software with APT from the terminal.
DeskVM caches `deskvm-debian13-desktop-v2-arm64.qcow2` in the VM root's `.cache`.
Each VM gets its own cloud-init identity, user, and SSH keys.
DeskVM unpacks the Debian image into `.cache/template-disks-v1` on first use and clones that
disk for each new VM. On APFS, the clones share blocks until the VM writes to them. Replacing
the template refreshes the cache. Each existing VM keeps its own disk.

To build the template, download `debian-13-generic-arm64.qcow2` and verify it against `SHA512SUMS`
from the [official Debian 13 cloud image directory](https://cloud.debian.org/images/cloud/trixie/latest/).
On ARM64 Linux with loop devices, use `qemu-utils`, `cloud-guest-utils`, `fdisk`, `e2fsprogs`,
Rust 1.89 or newer, a C toolchain, `pkg-config`, `libclang-dev`, `libpipewire-0.3-dev`, and
`plasma-wayland-protocols`. Run the builder as root on a build machine.

```sh
sudo ./tools/build-debian-template.sh debian-13-generic-arm64.qcow2 deskvm-debian13-desktop-v2-arm64.qcow2
```

The builder uses `/var/tmp` for its working disk by default. Set `TMPDIR` to a directory on a
filesystem with enough space for an 8 GiB disk if you need a different location.
Rebuild the template when updating its Debian packages or the bundled guest helper.
Publish each reworked image as a new `debian-template-N` release and update
`IMAGE_URL`, `IMAGE_SIZE` and `IMAGE_SHA256` in `src/debian.rs`.

### Craterline

Open the game through **VMs → Quick Launch → Craterline**. **Quick Duel** starts a
single round against the CPU with you going first. Drag on the field to aim, then
drag the power bar or scroll to adjust power. Press **Space** to fire. On your next
turn, **T** restores your last angle and power while keeping the current wind and
weapon. **V** toggles the trail. Hold **Shift** during local CPU turns for triple speed.
The final standings show the last five battlefields and their winners. Choose **Play
Again** for a fresh field with the same local settings.

Click the current weapon or press
**E** during your turn to open the Arsenal. Browse to see what each weapon does, then click it
or press Enter to equip it. Tab cycles through weapons with ammo. During battle, look near
the top for the active weapon and its result. Press **F2** or click **Shot log** to review
the last six shots of the round, including computer and online turns. The Supply Depot
opens between rounds.

In the **Target Range**, try any weapon with unlimited ammo across six courses. The targets
never fire. Open the course map with **L**, retry with **R** or move on with **C**.
Clear three targets for one star, finish at or below par for two, and land hits
with three different weapons within par for three. Each course saves your highest
star count and fewest shots separately. **W** changes the wind. Firing in custom wind
makes that attempt free practice until you restart. Here **T** also restores the
previous weapon and wind.
Try **Sunburst** for a large crater, **Pinwheel** for shells that split on impact, and **Rampart**
to raise dirt cover. Destroyed tanks throw dirt, metal and sparks in three different patterns.
**Blast effects → Reduced** softens Sunburst and wreck shockwaves. The additional
weapons and fields are available online when everyone in the lobby supports them.
Choose **Endless** below one round or set any finite round count in **New Game**. Set **Screen
edges** to **Wrap** to have airborne shells cross between the left and right edges. Multiplayer
lobbies offer those rules when everyone is on a compatible version.

In **Play Online → Host**, set **CPU opponents** and start whenever you're ready. It defaults
to one opponent so you can start as soon as the room opens. A player joining midmatch with
the room code watches the current turn, then takes over an available CPU tank at a turn
boundary. If every tank belongs to a player, newcomers can still watch. Use the same
current version for CPU opponents and midmatch joins.

### Guest audio

DeskVM plays the Linux desktop's audio on the Mac's current output device. In the guest this
appears as **Mac Speakers**. It uses the existing private SSH connection and works for both
Desktop mode and Quick Launch. The VM's **Hardware → Audio** checkbox switches back to the
Virtualization framework's VirtIO output. Both modes leave guest-selected external audio devices
available.

### Build a DMG

On an Apple silicon Mac with Rust and Go, run `./tools/package-dmg.sh`. The DMG and its SHA-256
checksum go in `target/release/`. This development build uses ad hoc signing. The **macOS DMG**
workflow on a branch uploads a development build as an Actions artifact.

### Publish a notarized GitHub prerelease

Use a Mac with a Developer ID Application signing identity in Keychain and a notary profile
created interactively with `xcrun notarytool store-credentials`. Check out the release commit, set
`DESKVM_SIGN_IDENTITY` to the identity name or fingerprint, set `DESKVM_NOTARY_PROFILE` to the
profile name, and run `./tools/package-dmg.sh v<version>` with the version from `Cargo.toml`.

The script signs both executables and the DMG, staples Apple’s ticket, and checks the DMG and app
with Gatekeeper. After those checks pass, it writes the DMG and checksum to `target/distribution/`.
Push the matching tag on the release commit and publish both files using GitHub CLI. For example,
for `v0.1.1`:

```sh
gh release create v0.1.1 --verify-tag --prerelease --title 'DeskVM v0.1.1' \
  --notes 'Developer ID signed and Apple notarized for Apple silicon.' \
  target/distribution/deskvm-0.1.1-macos-arm64.dmg \
  target/distribution/deskvm-0.1.1-macos-arm64.dmg.sha256
```

## Command line

```
deskvm [gui]                      open the library window
deskvm create NAME [--distro ubuntu|fedora|debian|omarchy] [--cpus N --memory GB --disk GB]
deskvm quick-app firefox|chrome|terminal|dolphin|craterline  open a Debian app on the Mac
deskvm list | start | stop | kill | status | ip | ssh NAME
deskvm grow NAME GB               grow the disk (shuts down and restarts a running VM)
deskvm snapshot NAME [label] | snapshots NAME | restore NAME ID
deskvm clone NAME NEW
deskvm share NAME FOLDER [--ro] | unshare NAME SHARE
deskvm suspend NAME
deskvm display NAME sharp|fast
deskvm network NAME [off|warp|tailscale|netbird|cloudflare|wireguard] [--url URL] [--key KEY] [--conf FILE]
deskvm network NAME enable-private  switch an existing stopped NAT VM to private-capable networking
deskvm network NAME pause|resume  turn the private network off or on, at once
deskvm app NAME COMMAND…          run a guest app as its own Mac window (seamless apps, stage 1)
deskvm apps NAME                  list the guest app windows open on the Mac
deskvm certs | cert add FILE      CA certificates trusted in every VM (TLS inspection roots)
deskvm mode NAME apps|desktop     Apps mode hides the VM desktop (also ⌃⌘C, the Apps menu, the menu-bar icon)
deskvm quit
```

VMs live in `~/vms/<name>/` (`vm.conf`, `disk`, `efi-vars`, logs, snapshots).

## Status

See [AGENTS.md](AGENTS.md) for the backlog and the progress log, and
[ROADMAP.md](ROADMAP.md) for the comparison with Lima, UTM, Tart and OrbStack.

## License

MIT. `net/third_party/gvisor-tap-vsock` is a patched copy of
[gvisor-tap-vsock](https://github.com/containers/gvisor-tap-vsock) under its own Apache-2.0 license.
