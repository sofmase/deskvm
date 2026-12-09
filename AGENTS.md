# AGENTS.md: deskvm backlog and progress

This file is the hand-off between agents (and people) working on deskvm. **Keep it current.**

## Rules for agents

1. Read this whole file before you change anything.
2. When you start an item, mark it `in progress` in the Backlog with the date.
3. When you finish or stop, update the Backlog item **and** add an entry to the Progress log
   (newest first): date, what changed, how you verified it, commit hash, what is left.
4. Write down anything you learned the hard way under Gotchas, so the next agent does not
   relearn it.
5. Verify before you claim: build with `./build.sh`, run it, and check the result (control
   socket `snap` screenshots, `deskvm list`, SSH into the guest). Say what you did not verify.
6. Never rebuild the guest's desktop session by restarting `sddm` (see Gotchas).

## Architecture map

| Path | What it is |
|---|---|
| `src/main.rs` | `Config` (`vm.conf` key=value), cloud-init (`cloud_init`), VZ configuration (`build_configuration`), gvproxy relay (`start_gvproxy`), `VmWindow` (one VM: window, display fit, suspend/resume, lifecycle), CLI. |
| `src/library.rs` | `Manager`: the library window (sidebar, header, tabs: Overview, Hardware, Storage, Network, Sharing, Snapshots, Logs), pending-after-shutdown operations, quit flow, control-socket commands. |
| `src/ops.rs` | Work that is not UI: SSH (`ssh_run`), guest monitor thread (stats, auto port forwarding, hostname, guest settings hook), snapshots, clones, disk growth. |
| `src/apps.rs` | Seamless guest apps, Mac side: vsock listener on port 7100 (`listen`, after start/resume), protocol v1 codec, one `AppView` NSWindow per guest toplevel (frames → layer contents, newest frame only), keyboard (Mac → evdev, ⌘ = Ctrl, ⌃ = Meta), mouse, scroll, resize, close. Control commands `app NAME COMMAND…`, `apps NAME`. Design and wire protocol: `docs/SEAMLESS-APPS.md`. |
| `guest/deskvm-apps` | Seamless guest apps, guest side: a Smithay Wayland compositor that sends each toplevel to the Mac. |
| `tools/fake_guest.py` | Stand-in for the guest compositor (Python, vsock): one test window, logs input. Run it in a VM to test the Mac side alone. |
| `src/qcow2.rs` | Reading the Ubuntu cloud image (qcow2) into a raw disk. |
| `net/` | `deskvm-net`: Go replacement for gvproxy (same flags, plus `-mode none|tailscale|netbird|wireguard`) with private networks run on the Mac. HTTP API on `<vm>/net.sock`: `/status`, `/status.txt`, `POST /ports`. Built by `build.sh` into `target/release/`; deskvm falls back to gvproxy when it is missing and no private network is set. |
| `net/third_party/gvisor-tap-vsock` | Patched copy: `forwarder.Dial` and `dns.Overlay` hooks. |
| `games/craterline/` | Craterline, the bundled game (Python + pygame). `build.rs` packs it into the binary; `ops::ensure_games` installs or updates it in every VM over SSH (after cloud-init, apt or dnf for pygame), marker `/opt/craterline/.deskvm-version`. `games=0` in `vm.conf` turns it off. |
| `games/craterline/craterline/net.py`, `online.py` | Online play: stdlib WebSocket client on a thread (`net.Connection`, RFC 6455 codec shared with the local relay); `online.Session` = lobby + "shooter decides" sync (snapshots, leader, dropouts). `scenes.OnlineScene` is the Play Online menu and lobby. |
| `games/craterline/tools/` | `relay_local.py` (the relay in plain Python, same protocol, optional TLS), `online_test.py` (headless matches between game processes through a relay; needs pygame, so run it in a VM). |
| `relay/` | Craterline relay: Cloudflare Worker + one Durable Object per game code (`src/index.js`, `wrangler.toml`, protocol tests in `test/`). Deploy steps and protocol: `relay/README.md`. |
| `build.sh` | Build + codesign (Virtualization.framework requires the entitlement). Signs a copy and moves it, so a running deskvm is safe. |
| `ROADMAP.md` | Feature comparison with Lima, UTM, Tart, OrbStack. |

Runtime layout: `~/vms/<name>/` holds `vm.conf`, `disk` (raw, sparse), `efi-vars`, `machine-id`,
`seed.iso`, `ssh_key`, `console.log`, `deskvm.log`, `gvproxy.log`, `snapshots/<epoch>/`,
`guest/` (settings the guest reads at boot), `suspended.vzvmsave` (when suspended).
The control socket is `~/vms/.deskvm.sock` (`printf 'cmd args\n' | nc -U ~/vms/.deskvm.sock`).
Hidden commands for testing: `dump` (every control in the library window with frame, text and
enabled state: the reliable UI check), `snap` (PNGs of all windows to `~/vms/.snap-*.png`; text
does not render when the window is on an asleep or secondary display, so prefer `dump`),
`select NAME`, `tab N`, `resize W H` (library window), `resize-vm NAME W H`, `popup KEY N`
(choose item N of a pane popup, as a click), `type KEY TEXT` (focus a pane field and type).
Run a second, isolated deskvm for experiments with `DESKVM_ROOT=~/some-dir deskvm gui`.

## Gotchas (learned the hard way)

- **Disk caching**: VZ's default caching corrupts ext4 on Apple silicon. Use
  `cachingMode Cached` + `synchronizationMode Fsync`, as Lima does. It looked like "the network
  dies mid-install" for hours.
- **Check Lima first** (`pkg/driver/vz/`) for any VZ disk, network, boot or shutdown problem.
- **Networking**: VZ gets one end of a SOCK_DGRAM socketpair (1 MB send / 4 MB receive
  buffers); deskvm relays frames to gvproxy's QEMU stream socket and retries on ENOBUFS.
- **Never `systemctl restart sddm`** in the guest: KWin stayed stopped and windows lost their
  frames. Reboot the VM, or restart only `plasma-plasmashell.service`.
- **KDE scaling**: deskvm sets the guest display to window points × scale (2 Sharp, 1 Fast)
  itself (`setAutomaticallyReconfiguresDisplay(false)`). The guest's KDE scale is locked with
  `[KScreen][$i]` in `/etc/xdg/kdeglobals`, written at boot by `deskvm-settings`; a user change
  in KDE's display settings to scale 1 made everything blurry. Plasma panels are sized in device
  pixels (44 × scale).
- **No GPU** for Linux guests in Virtualization.framework: everything is drawn by llvmpipe. KWin
  compositing and animations are off for that reason.
- **Mac keyboard**: ⌘ arrives in the guest as Meta, so ⌘V opened Klipper instead of pasting.
  The guest swaps Win and Ctrl (`ctrl:swap_lwin_lctl`).
- **Sound**: Ubuntu's cloud kernel has no `virtio_snd`; install `linux-image-generic`.
- **Clones on user networking keep the MAC**: the guest's netplan matches on it.
- **Suspend** needs free Mac disk space of about memory + 1 GB; deskvm refuses otherwise.
- **objc2**: callbacks can fire while an object is still being built (`windowDidResize` during
  `setFrameUsingName`); guard ivars with `get()`, never `unwrap()` there.
- **Curated Go proxies** can block very new module versions with 403.
  Pin older ones (Tailscale v1.104.2, NetBird v0.80.0, `golang.org/x/crypto` v0.59.0 worked).
- **Private network secrets** live in `<vm>/overlay.key` and `<vm>/wireguard.conf` (0600), never in
  `vm.conf`. Switching networks deletes `<vm>/overlay-state` (the old identity).
- **WireGuard full tunnel** (`AllowedIPs = 0.0.0.0/0`): until the server answers, the guest has
  no internet and no DNS by design (no leak). DNS goes to the `.conf`'s `DNS =` through the tunnel.
- **Corporate TLS inspection**: HTTPS from the guest fails certificate checks on a Mac behind
  TLS inspection (Zscaler); that is the network, not deskvm-net (gvproxy behaves the same).
- **Org policy on the owner's Mac** blocks: `screencapture`, reading the keychain (`security
  find-certificate`), `pbcopy`, reading `/proc/*/environ`, force push. Don't retry or work around.
- **The Mac's corporate VPN** (utun, 100.64.0.1) can drop UDP 2408 to Cloudflare: WARP connected,
  then stopped answering after the VPN came up. Port 500 worked; deskvm-net now rotates ports.
- **Pane rebuilds** (tab 3 rebuilds when the guest's ports change) must keep the form: `build_pane`
  saves and restores the Join choice, typed text and cursor.
- **Fedora specifics**: cloud-init rejects `to: default` in a static route (use `0.0.0.0/0`); a
  YAML plain scalar with `: ` or `{}` silently drops the whole user-data (use `- |` blocks and
  check with `ruby -ryaml`); the cloud image lacks `kernel-modules` (virtio_snd) and, with weak
  deps off, `pipewire` itself. The guest settings script skips X11 tweaks on Fedora (Wayland
  scales on its own; font DPI or GDK_SCALE would double it). Plasma 6 ignores the ACPI power
  button (Stop) unless `/etc/xdg/powerdevilrc` sets `[AC|Battery|LowBattery][SuspendAndShutdown]
  PowerButtonAction=8` (the Plasma 5 `powermanagementprofilesrc` is no longer read).
- **Layout**: the library window's minimum is 920×560; panes are laid out for the current width
  and rebuilt when it changes. Check every tab with `dump` at 920 wide (no control past the edge).
- **Screen capture** of the Mac (`screencapture`) is blocked on the owner's machine; use `dump`.
- **No outside apps**: the owner does not want deskvm to depend on other VM apps (UTM was tried
  and removed).
- **Craterline online tests need pygame**: pip on the Mac gets 401 from the org's Artifactory
  (`PIP_INDEX_URL`), so run game tests in the fed VM (pygame from dnf): tar `games/craterline`
  over SSH to `/tmp`. The VM reaches services on the Mac's loopback at `192.168.127.254`.
  `npm install` in `relay/` works through Artifactory (install scripts not approved; wrangler
  and workerd still run).
- **Wrangler**: a Worker module may export only handlers and classes; an exported constant fails
  at start ("Incorrect type for map entry"). Node's `fetch` refuses an `Upgrade` header; the relay
  tests use `node:http` for status checks. A socket closed by the DO takes ~14 s to fire `close`
  in Node's WebSocket under wrangler dev (Python client: immediate).
- **Craterline sync digests**: a tank resting on the ground has an int `y` on the machine that
  simulated it and a float after a snap; snapshots cast to float/int so JSON (and the hash) agree.
- **deskvm-apps (guest compositor)**: Smithay 0.7.0 builds on Fedora's Rust 1.100 with
  `default-features = false, features = ["wayland_frontend", "desktop"]` (no renderer features:
  compositing is our own blit from `RendererSurfaceState` + `shm::with_buffer_contents`).
  `SurfaceCachedState` lives in `wayland::shell::xdg`, not `compositor`; `delegate_cursor_shape!`
  needs an (empty) `TabletSeatHandler` impl; the KDE decoration handler takes the
  `org_kde_kwin_server_decoration::Mode`, the state constructor the `..._manager::Mode`.
  Firefox (software WebRender) damages whole 512-px tiles even for a blinking caret: the
  compositor diffs each damaged rect against the last frame and sends only the changed box
  (caret blink 2 MB → 544 bytes). In the fed VM `connect(AF_VSOCK, CID 2)` fails with ENODEV
  until the VM has a virtio-socket device. A killed compositor leaves
  `$XDG_RUNTIME_DIR/<socket>` + `.lock` behind (harmless, reused on next start).

## Backlog

Status: `todo`, `in progress (date)`, `blocked (why)`, `done (date)`.

### Private networks (`net/`)
- `done (2026-12-08)` **deskvm-net**: Go helper replacing gvproxy; Tailscale (tsnet:
  outbound via `Dial`, inbound on any port via the fallback TCP handler, MagicDNS), NetBird
  (embed client: setup key, `ListenTCP` per guest port), WireGuard (wg-quick `.conf`, any
  provider, e.g. Surfshark, Mullvad, Proton; DNS through the tunnel).
- `done (2026-12-08)` deskvm side: `vm.conf` keys `overlay`, `overlay_url`; Network tab section
  (Join, Server, Key, WireGuard .conf…, Sign in…, Copy address, live status); Overview line;
  CLI `deskvm network NAME [off|tailscale|netbird|wireguard] [--url U] [--key K] [--conf FILE]`.
- `todo` Verify WARP+ with a real key and a Cloudflare One team.
- `todo` Verify end to end with real accounts: Tailscale sign-in (got the login URL, not signed
  in), a NetBird setup key, a real WireGuard provider `.conf` (Surfshark). Needs the owner.
- `todo` **Trusted certificates for the guest**: pick a `.crt`/`.pem` (e.g. the corporate TLS
  inspection root) and install it in the guest's CA store and Firefox policy, so HTTPS works
  behind TLS inspection. Reading the Mac's keychain is blocked by policy on the owner's Mac, so
  take a file, not the keychain.
- `done (2026-12-08)` **Cloudflare WARP** (`net/cloudflare.go`, mode `warp`; old `cloudflare` maps
  to it): one choice for free WARP, WARP+ (license key in the Key field, `PUT /reg/<id>/account`)
  and a Cloudflare One team (team name in Server). Endpoint ports rotate (2408, 500, 1701, 4500, ...)
  until one answers; the working one is remembered. Details:
  registers with the WARP client API (`api.cloudflareclient.com`, shape from MIT-licensed usque
  and wgcf), team enrollment with the token from `https://<team>.cloudflareaccess.com/warp`
  (paste the “Open Cloudflare WARP” link as the key; the token is single-use and is deleted after
  enrollment), then WireGuard on port 2408 with `client_id` in the 3 reserved header bytes.
  Registration is kept in `overlay-state/cloudflare.json`. Free WARP verified live; team
  enrollment not yet (needs a Cloudflare One team).
- `todo` deskvm side: `vm.conf` keys `overlay`, `overlay_url`, key in `overlay.key` (0600);
  launch `deskvm-net` instead of gvproxy; Network tab section (mode, server URL, key, status,
  Sign in…, address); CLI `deskvm network NAME tailscale|netbird|wireguard|cloudflare|off`;
  status on the Overview tab.

### Engines
- `todo` **GPU engine** without outside apps: embed libkrun-efi (Hypervisor.framework) with
  virtio-gpu Venus → MoltenVK → Metal; guest desktop on Zink. Start with a feasibility spike:
  boot the Ubuntu disk with libkrun-efi, then get a Venus context, then a scanout in a deskvm
  window.

### App
- `todo` A real `deskvm.app` bundle (Spotlight, Finder; the icon exists in `assets/`) and
  `deskvm` on PATH.
- `todo` Menu bar item (start, stop, open).
- `todo` Templates gallery (other distros).
- `todo` Import / export, start at login.
- `todo` Verify suspend/resume end to end (needs ~9 GB free on the Mac for an 8 GB VM).
- `todo` Verify that full screen is remembered across restarts (logic is in place, untested).

### Guest
- `todo` Quiet first boot: progress for the first desktop install, no SSH-session spam on the
  console (subagent on branch `first-install-progress`, 2026-12-09).
- `todo` **Seamless apps: install deskvm-apps in every VM** (like `ensure_games`): embed the
  crate source, build it in the guest (Fedora: `rust cargo gcc libxkbcommon-devel pixman-devel
  wayland-devel`; Ubuntu 24.04's rustc may be too old for Smithay 0.7), install the binary and the
  user unit. Or prebuild per distro and embed the binary.
- `done (2026-12-09)` **Craterline multiplayer** (decided with Udi 2026-12-09): play anyone who installed
  deskvm, on any network, no player is the server.
  - **Relay:** a Cloudflare Worker + one Durable Object per game (`relay/`, free tier, Udi's
    Cloudflare account; he runs `wrangler login` once). Players dial out over WebSocket
    (`wss://…/game/CODE`), so any NAT/firewall works. The relay only forwards messages, keeps
    no game state, caps message size and players per game, drops idle games.
  - **Lobby:** "Host online" shows a 6-letter code; "Join online" takes one. Seats sorted by
    player id. Relay URL baked into the game, overridable by `CRATERLINE_RELAY`.
  - **Sync:** the shooter decides. Whoever's turn it is simulates the shot locally and sends the
    result (terrain/craters, HP, positions, money, next turn); others replay the animation and
    snap to it. No determinism needed (physics uses a frame-dependent `dt`, app.py:179).
    Later: lockstep (send only weapon/angle/power) with a fixed step and per-turn state hash.
  - A player who drops is taken over by `ai.py`. Hot-seat and Tailscale direct play stay.
  - Built: see Progress log 2026-12-09. Left: `todo` deploy the relay (Udi: `npx wrangler login`,
    `npx wrangler deploy`, then set `RELAY_URL` in `net.py`); `todo` rejoin after a drop (the
    relay already lets the same id replace its old socket); `todo` turn timer (an AFK player
    stalls everyone; the relay drops a game after 30 min of silence); `todo` lockstep later.
- `done (2026-12-08)` **Fedora 43** (`distro=fedora`, New VM menu, `--distro fedora`):
  `cloud_init_fedora` (wheel group, dnf, NetworkManager, KDE Plasma on Wayland, sddm autologin,
  `deskvm-display` sets the scale and follows resizes with `kscreen-doctor`). Verified: user, SSH,
  network, disk growth, Plasma session, scale 2, resize follows the window, sound, Craterline.
- `todo` Fedora: clipboard Mac ↔ guest (spice-vdagent is X11-only; Wayland apps likely miss it),
  GNOME on Fedora, more distros (Debian, Arch).
- `done (2026-12-08)` Craterline, an original artillery game, installed in the ubuntu VM
  (KDE menu Games → Craterline, `craterline`). Source now in this repo (`games/craterline/`),
  installed in every VM by default; headless `--selftest` passes. Second pass: 13 cheats (backquote console or typed codes,
  cheated rounds flagged), Kite / Cinderflow / Blink Flare / Lodestone, teams, day-dusk-night and
  weather, options screen, Hall of Fame. Known small overlaps: damage number over a tank name,
  turn banner over the moon, banner says the weather in moon mode.

## Progress log (newest first)

### 2026-12-09
- **Craterline online multiplayer** (branch `craterline-online`). Relay `relay/`: Worker + one
  SQLite-backed Durable Object per game, hibernation API, `ping`→`pong` auto-response, caps
  256 KB/message, 8 players/game, 600 msgs/10 s, idle 30 min (alarm). Same protocol in plain
  Python: `games/craterline/tools/relay_local.py`. Game: title → **Play Online** (name, Host a
  game → 6-letter code, Join with a code) → lobby (host sets rounds/ground/aim help, Start).
  Seats sorted by random player id. Shooter decides: the machine playing the turn sends `shot`
  (pre-fire tank + inventory, angle, power, weapon), live `aim`/`steer`, and after settling a
  `result` (terrain mask packbits+zlib, tanks, players, next turn + wind or round over); others
  replay the shot and snap (`Battle.sync` hooks `fired`/`settled`; 6 s grace, then force).
  Leader (lowest connected id) runs dropped seats with `ai.py` and starts every round (seed,
  ground, conditions, state) once all connected crews shopped (shopping is simultaneous).
  Cheats are off online. Transport: own stdlib WebSocket client (Ubuntu 24.04's
  python3-websockets 10.4 has no sync client, Fedora's is a different API), so `ensure_games`
  needs no new package. Verified: `--selftest` passes in fed (now also visits Play Online);
  relay protocol tests 8/8 against `wrangler dev` (real workerd) and 8/8 against
  `relay_local.py`; `tools/online_test.py` in fed, 2 crews × 3-4 rounds + 3 crews with one
  hard-exiting mid-match: every turn's state digest equal on all machines, 5 runs via
  `relay_local.py` and 2 via `wrangler dev` on the Mac (VM → `ws://192.168.127.254:8787`); wss
  path checked with a self-signed `relay_local.py --cert` (200 KB message OK, bad cert reported).
  Screens checked from headless PNGs (menu, both lobby views, remote turn, dropout toast, error).
  Not verified: a deployed Worker (no Cloudflare account here), two humans on real screens, the
  Ubuntu VM (not running; numpy differences are covered by the mask snap at round start).
- Apps mode (Parallels Coherence-like), no terminal needed: an **Apps** menu in the menu bar and
  the same menu behind a menu-bar icon (`macwindow.on.rectangle`) list each running VM with its
  mode switch and an "Open app" submenu (the guest's `.desktop` programs, read over SSH, cached
  60 s). The VM window bar has an "Apps ⌃⌘C" button. ⌃⌘C (local key monitor, before the guest)
  switches the front VM: desktop window → Apps mode (window hidden, VM keeps running; the
  menu-bar menu pops open when no app window exists), app window → desktop. A VM that stops in
  Apps mode shows its window again. Control command `mode NAME apps|desktop`. Verified: mode
  switch via the control command, the app list in fed (11 programs), Konsole and Craterline open
  as Mac windows. Not checked by eye: the menus, the icon, the hotkey. Programs already open in
  the KDE desktop stay there (they run under KWin, not deskvm-apps).
- Seamless apps end to end over vsock in fed: `deskvm apps fed` → connected; `tools/fake_guest.py`
  opened its Mac window; `deskvm app fed firefox` opened Firefox as its own Mac window with the
  Fedora start page and live title. Apps that ask for a tiny size (Firefox ~304×304) get a
  default Mac size and a Configure. The compositor runs as a systemd user service
  (`guest/deskvm-apps/deskvm-apps.service`, binary `/usr/local/bin/deskvm-apps`), installed by
  hand in fed so far. Not yet checked by eye: input, resize, close, sharpness (tester checks 1-6).
- Seamless apps, guest half: `guest/deskvm-apps` (Rust, Smithay 0.7.0), headless Wayland
  compositor speaking wire protocol v1 to the host (vsock CID 2 port 7100, retry every 2 s;
  `--tcp HOST:PORT`, `--socket-name NAME`, `--verbose` for tests). Globals: compositor,
  subcompositor, shm, xdg_wm_base (toplevels, popups with grabs, popups kept inside the window),
  seat (keyboard xkb "us", pointer), output (scale from HostHello), xdg-decoration and KDE
  server-decoration (forced server-side), data device (stub), viewporter, cursor-shape (→ Cursor).
  Software compositing at buffer scale, Frames with changed rectangles only, frame callbacks
  after the Frame is written (16 ms fallback when a commit changed nothing). Build in the VM:
  `cd /mnt/mac/deskvm/guest/deskvm-apps && CARGO_TARGET_DIR=$HOME/target-apps cargo build --release`.
  Verified in the fed VM with `tools/fake_host.py` (TCP fake host): foot 11/11 and Firefox 14/14
  checks (first full Frame, Configure resize → full Frame at the new size, typing a URL loads a
  local page and the title follows, scroll, right-click menu popup and Escape, reconnect
  re-announces, CloseRequest → WindowClose and the process exits; PNGs inspected by eye).
  Not verified: against the real Mac side (the VM has no vsock device yet: ENODEV), two windows,
  Hebrew layout, XWayland apps.

### 2026-12-08
- Fedora 43 added and verified (see Backlog). Library window: Network form hints moved under the
  fields, status shows one address, stale status hidden for stopped VMs, button rows wrap,
  Hardware rows fit the width, panes re-laid out on width change; every tab checked at 920 and
  1200 wide with `dump`. Fedora mirror redirector can hand out dead mirrors: download retries and
  falls back to dl.fedoraproject.org.
- Craterline bundled: `games/craterline/`, embedded by `build.rs`, installed by deskvm in every VM
  (on by default). Verified on a throwaway copy: installed, marker written, desktop icon,
  `craterline --selftest` passed from `/opt/craterline`. Fonts now found on Ubuntu and Fedora.
- One "Cloudflare WARP" choice (free, WARP+ key, or team); WARP+ key unit-tested against a fake
  API (not live). WARP stopped answering on 2408 behind the Mac's VPN: endpoint port rotation,
  verified on the owner's VM (2408 -> 500, `warp=on`, Google/GitHub/Wikipedia load). Network form
  keeps its state across pane rebuilds (checked with the new `popup`/`type` test hooks).
- Turn off / Turn on for the private network, live (no restart): deskvm-net `POST /pause`,
  `-paused` at start, `overlay_paused` in `vm.conf`, CLI `deskvm network NAME pause|resume`.
  Verified on the owner's VM: `warp=off` while turned off, `warp=on` after.
- Free WARP is its own choice (`warp`, "Cloudflare WARP (free, no account)"); `cloudflare` is now
  Cloudflare One (team). The owner's ubuntu VM runs on free WARP (`warp=on`, HTTPS verified).
- App icon: `assets/icon.png`, drawn by `assets/make-icon.swift`, set as the Dock icon at start.
  Not seen in the Dock by an agent (screen capture is blocked); the image itself was checked.
- Free WARP verified on a throwaway VM: guest `cdn-cgi/trace` says `warp=on` with a Cloudflare
  IP (Mac: `warp=off`), ~7 MB/s download, and verified HTTPS works in the guest (the tunnel skips
  the Mac's TLS inspection). Server field defaults: Tailscale `controlplane.tailscale.com`,
  NetBird `api.netbird.io:443`, swapped on mode change unless a custom URL was typed (checked
  with `dump`). Tailscale MagicDNS search domain is pushed to the guest resolver as soon as it
  connects (`resolvectl domain`), so `ssh mybox` works without a VM restart (not verified live:
  needs a signed-in tailnet).
- Private networks: deskvm-net replaces gvproxy (built by `build.sh`). Verified on a throwaway
  copy VM (`DESKVM_ROOT=~/vms-test`): mode none: guest DHCP/DNS/internet, SSH forward, and an
  automatic port forward (python http.server on 8765 → 200 on the Mac). Tailscale: reached the
  control server and showed the sign-in URL (`needs-login`), guest internet still up. WireGuard
  with a dummy `.conf`: handshakes sent, guest had no internet or DNS (no leak); bad `.conf`
  rejected by the CLI. Network tab checked with `dump`. Not verified: a signed-in Tailscale,
  NetBird, a real WireGuard server.
- Cloudflare One / WARP mode (code + unit tests; not run live, see Backlog).
- Control command `dump` (text view of the library window) and `.snap-pane.png`.
- Display quality per VM: Sharp (2×) or Fast (1×). The guest applies the scale at boot from a
  read-only virtiofs share (`deskvm-meta`, `~/vms/<name>/guest/`) via `deskvm-settings.service`;
  older VMs get the hook over SSH. Verified on a throwaway copy: Fast gave 1280×800, KDE scale 1,
  panel 44; Sharp 2560×1600, scale 2, panel 88. glxgears (software): Fast ~94–140 FPS, Sharp
  ~66–74 FPS at the same window size. Commit ee7038e.
- KWin compositing and animations off (no GPU). Commit 1b25d47.
- 2× cursor and GTK scale (72c916e); KDE panel at 2× height (46be188).
- Suspend/resume (⋯ menu, CLI, on quit), display that follows the window at 2× points,
  remembered window size and full screen, sound (virtio_snd), ⌘ as Ctrl, low-disk warning,
  clone keeps the MAC on user networking. Commit 363550c.
- Library window with sidebar and tabs, snapshots, clones, disk growth, automatic port
  forwarding, shared folders, CLI for all of it. Commit e1f34eb.
- First version: VZ manager with gvproxy relay, Cached+Fsync disks, KDE display fit.
  Commit 71dd621.
