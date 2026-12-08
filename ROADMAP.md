# deskvm roadmap

deskvm is a native macOS app (Rust + Apple Virtualization.framework) for Linux desktop VMs.
It takes from the open-source tools, and tries to make each feature one click instead of a config file.

## What the others do, and what we take

| Feature | Lima | UTM | Tart | OrbStack | deskvm |
|---|---|---|---|---|---|
| Library window with per-VM detail | – (CLI) | yes, settings sheets | – (CLI) | yes | sidebar + tabs, live, no modal settings |
| Grow disk | `limactl edit --disk` | Drives → Resize | `tart set --disk-size` | auto | one button, even while running (shuts down, grows, restarts, guest grows itself) |
| Snapshots | qemu only | qemu only | clone | – | APFS clones: instant, share blocks |
| Clone VM | `limactl clone` | Clone | `tart clone` | – | APFS clone + new MAC, port, hostname |
| Port forwarding | automatic (guest agent) | manual table (qemu) | – | automatic | automatic over gvproxy, listed with Open buttons |
| Shared folders | mounts in YAML | Sharing pane | `--dir` | automatic | add with a folder picker, live, at `/mnt/mac/<name>` |
| Networking behind VPN/Zscaler | gvisor user net | shared/bridged | NAT | own stack | gvproxy relay (Lima design) |
| Disk safety on Apple silicon | Cached + Fsync | – | – | – | Cached + Fsync (UTM#4840) |
| Display follows window | – | yes (SPICE) | yes | – | VZ reconfigure + guest xrandr follower, scale 2 |
| Guest stats (CPU, memory, disk) | – | – | – | yes | Overview tab, over SSH |
| Templates | many distros | gallery | OCI images | many distros | phase 2 |
| Suspend / resume | – | yes | yes | yes | ⋯ → Suspend, and quitting deskvm suspends running VMs; Start resumes in seconds |
| Menu bar | – | – | – | yes | phase 2 |
| Mac keyboard in the guest | – | option | – | n/a | ⌘ acts as Ctrl (⌘C, ⌘V, ⌘T) |
| Display quality | – | retina toggle | – | n/a | Sharp (Retina, 2×) or Fast (1×, ~1.5–2× the frame rate on software rendering); the guest switches KDE's scale at boot via a settings share |
| Window remembered | – | yes | – | n/a | size and full screen per VM; the guest boots at the window's size |
| Private networks (Tailscale, NetBird, Cloudflare One, WireGuard) | – | – | – | – | per VM, run on the Mac, nothing installed in the guest |
| Sound | – | yes | – | n/a | virtio-snd to the Mac's output (generic kernel modules) |

## Phase 1 (now)
1. Library window: sidebar of VMs + detail with Overview, Hardware, Storage, Network, Sharing, Snapshots, Logs.
2. Hardware edits save at any time and apply on the next start.
3. Grow disk, including the shut-down → grow → restart flow for a running VM.
4. Snapshots and clones (APFS).
5. Automatic port forwarding.
6. Shared folders (live).
7. Guest stats and quick actions (Terminal, Finder, copy SSH command).

## Phase 2
Templates gallery, menu bar item, import/export, start at login.
