# deskvm roadmap

deskvm is a native macOS app (Rust + Apple Virtualization.framework) for Linux desktop VMs.
It takes from the open-source tools, and tries to make each feature one click instead of a config file.

## Personal workspaces and shared access

The [workspace roadmap](docs/WORKSPACE-ROADMAP.md) starts with one dedicated browser on the Dock. It then covers reusable setup files and a self-hosted service that can approve a specific use of a vault record. All three work without a DeskVM account. Managed distribution is a later decision.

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

## Phase 3: agent sandboxes (proposed 2026-12-10, nothing built yet)

The idea (from a conversation with Idan): a deskvm VM is a good sandbox for AI agents, because
the network lives outside the guest. The VPN or tunnel runs on the Mac in `deskvm-net`, so
nothing the agent does as root inside can switch it off or route around it, and with the
tunnel down the guest has no internet. The goal: agents spawn sandboxes fast, drive them
through an API, and run unattended because the blast radius is a disposable VM.

### Holes to close before calling it a sandbox
Found in the code on 2026-12-10. Until these are fixed, do not claim "the agent cannot touch
your Mac":
1. **Mac localhost is reachable**: `net/main.go` maps the guest's host address
   (`host.deskvm.internal`) to `127.0.0.1`, so dev servers, local MCP servers or a TCP Docker
   socket on the Mac are open to the guest.
2. **Clipboard is two-way**: an agent inside can read what is copied on the Mac.
3. **Shared folders are read-write** unless added with `--ro`.

A per-VM **Sandbox** switch closes all three: no Mac localhost, clipboard Mac → VM only, shares
read-only.

### How fast can sandboxes start (vs Firecracker)
| | Firecracker | deskvm today | Status |
|---|---|---|---|
| Disk copy | copy-on-write rootfs | APFS clone, instant | measured |
| Cold start | ~125 ms (minimal kernel) | ~10 s to a ready Debian desktop | measured (cold Quick Launch) |
| Start from saved memory | ms (memory loaded lazily) | ~1 s for a 3 GB VM (saved state read in full) | measured (resume) |
| Density | memory shared between VMs | each VM has its own RAM: ~5–15 per 32–64 GB Mac | estimate |

**Fork** is the fast path: boot a base once, save its memory, then each sandbox = APFS clone
of disk + saved state + restore (~1 s). Not verified: Virtualization.framework may refuse to
restore saved state onto a cloned VM; this experiment comes first. Forks share the same RNG
state, so each fork must be reseeded with fresh entropy right after restore (VZ has no
VM generation ID). A headless template with direct kernel boot (`VZLinuxBootLoader`, no EFI or
GRUB) should cut the cold start too.

### Features, by value
1. **Unattended agent, safely**: `deskvm agent claude ~/repo` copies the repo into a fresh
   sandbox (a copy, not a mount), runs the agent inside with permission prompts off, shows its
   terminal and browser as Mac windows (Apps mode), and returns a git branch or patch to
   review. Nothing is written to the Mac directly. Run N agents on N forks to try N approaches.
2. **Network as the boundary**: an allowlist of domains (model API, GitHub, package
   registries), fail-closed; a log of every connection the sandbox made; **ask to allow**: a new
   domain raises a Mac notification with Allow once / Always / Deny.
3. **Secrets never enter the sandbox**: the Mac-side network layer adds API keys to requests
   for allowed hosts, so the agent never holds the real key (defeats token exfiltration by
   prompt injection). deskvm already installs CA certificates in guests, which this needs.
4. **An API agents can drive**:
   - Lifecycle: create, fork, checkpoint, restore, pause, destroy, auto-delete after a time limit.
   - exec with streamed output, exit code and timeout; upload, download and watch files.
     Over vsock (a direct Mac-to-VM channel), not SSH, so it works with the network off.
   - Three ways in: CLI with `--json`, a local API, and an **MCP server** so Claude Code, Codex
     or Cursor can spawn sandboxes as tools. Possibly an E2B-compatible SDK so existing agent
     code moves to local with one changed line.
5. **Computer use on a real Linux desktop**: screenshot, click and type APIs (much of it exists
   as control-socket test hooks: `click`, `key`, `wpng`, `cursor`). The human watches as Mac
   windows and can take over.
6. **Images from a Dockerfile**: most projects already describe their environment in one;
   convert it to a VM template.

### Order
1. The fork experiment (decides what we promise).
2. The Sandbox switch (the three holes).
3. vsock exec/files API + `--json` CLI + MCP server.
4. `deskvm agent` with the allowlist.
5. Secrets via the network layer, ask to allow, computer-use API, Dockerfile templates.

The competitor to watch is Apple's `container` (macOS 26): Linux containers in lightweight VMs
with sub-second start. deskvm wins on the full desktop, the network outside the guest and the
agent workflow, not on raw start time.
