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
- **Craterline**, an original turn-based artillery game, comes installed in every VM (Games
  menu and desktop icon; `games=0` in `vm.conf` to skip it).
- **Disks** grow with one button, even while running; APFS snapshots and clones are instant.
- **Shared folders** from the Mac, live, at `/mnt/mac/<name>`.
- **Suspend and resume**: quitting saves running VMs' memory; the next start resumes.
- Disk caching is Cached + Fsync, as in Lima: the default corrupts ext4 on Apple silicon.

## Install on macOS

Download `deskvm-<version>-macos-arm64.dmg` from [GitHub Releases](https://github.com/sofmase/deskvm/releases),
open it, and drag `deskvm.app` to Applications. The DMG includes the networking helper and runs on
Apple silicon. These prereleases are ad hoc signed and macOS Gatekeeper may require approval
because they have not been notarized by Apple.

## Build

```sh
./build.sh          # cargo build --release, then codesign with the virtualization entitlement
./target/release/deskvm          # opens the library window
```

Needs Xcode command line tools, Rust, and Go. `build.sh` also builds `deskvm-net` (in `net/`),
the user-mode network helper; without Go, deskvm uses `gvproxy` (from Podman or
gvisor-tap-vsock) if it is installed, without private networks.

### Build a DMG

On an Apple silicon Mac with Rust and Go, run `./tools/package-dmg.sh`. The DMG and its SHA-256
checksum go in `target/release/`. For a GitHub prerelease, push a `v<version>` tag that matches
the version in `Cargo.toml`, such as `v0.1.0`. Running the **macOS DMG** workflow on a branch
builds the same installer as an Actions artifact without publishing a release.

## Command line

```
deskvm [gui]                      open the library window
deskvm create NAME [--distro ubuntu|fedora] [--cpus N --memory GB --disk GB]
deskvm list | start | stop | kill | status | ip | ssh NAME
deskvm grow NAME GB               grow the disk (shuts down and restarts a running VM)
deskvm snapshot NAME [label] | snapshots NAME | restore NAME ID
deskvm clone NAME NEW
deskvm share NAME FOLDER [--ro] | unshare NAME SHARE
deskvm suspend NAME
deskvm display NAME sharp|fast
deskvm network NAME [off|warp|tailscale|netbird|cloudflare|wireguard] [--url URL] [--key KEY] [--conf FILE]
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
