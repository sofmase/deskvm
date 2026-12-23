# AGENTS.md: deskvm backlog and progress

This file is the hand-off between agents (and people) working on deskvm. **Keep it current.**

## Rules for agents

**Capture steering before switching tasks.** Read [WORK.md](WORK.md) first.
Give each new outcome a stable ID, acceptance check, next step and owner there, including requests received mid-task. Keep earlier items open when interrupted. Record a replacement ID for changes of direction. Do not publish sensitive context. Before handoff, update evidence and gaps, run `python3 tools/work_board.py` and report changed IDs, open work and the verified release separately. Never infer acceptance from a commit or a green build. Keep the engineering log below in sync.

After release verification, follow [the board receipt procedure](WORK.md#release-verification). Include only IDs shipped with local evidence and the one release ID. Re-render with `--published TAG` and retain pending reviews and private follow-ups separately.

> **Standing release authorization for all DeskVM agents (2026-12-12).**
> The owner authorizes normal pushes of completed, tested DeskVM changes to
> GitHub `main` and publication of verified DeskVM releases, including the tag,
> release notes, macOS DMG and SHA-256. Do not ask the owner to approve each
> push or release again. When sessions overlap, send commits and test results
> to the coordinating publisher. That session publishes once, verifies the
> public downloads and reports the link. Follow any later explicit hold on
> particular work. Keep secrets, personal files and private test data out of
> the repository and release assets. This covers DeskVM development only.

> **Every DeskVM capability has four entry points (owner decision, 2026-12-12).**
> This applies to every human, coding agent, helper, maintainer and release session.
> Start with the user's task and [the interface checklist](docs/INTERFACES.md).
> Before coding, locate or add its row in `integrations/capabilities.json`. Name
> the UI control, CLI invocation, API or MCP operation and skill or plugin behavior.
> Use one implementation and one permission model. Prefer an isolated default.
> Every supported agent should be able to start ordinary work without manual setup.
> An owner-only action needs a discoverable handoff in the other interfaces.
> Never add a way for the agent to approve its own request, disclose a secret
> or bypass review. Distinguish a handoff from direct execution in the catalog.
>
> Apply this check to bug fixes, new capabilities, removals and changes of defaults.
> Update affected code, docs, both skill copies, the Codex hook and Claude mod
> together. Record why an unchanged interface needs no change. Add tests for the
> success path, refusal and reconnect where applicable. Run
> `python3 tools/check_interfaces.py` and the affected real journeys. Record each
> result, including missing evidence, under Progress. A catalog row by itself
> does not establish that a feature works. A missing route is unfinished work.

> **Required for every change (owner decision, 2026-12-12).** Check how the change affects
> the shared DeskVM skill (`skills/deskvm/SKILL.md`), the Claude Code and Codex plugins,
> the Claude Code mod and its Codex equivalent. **Update every affected component in the
> same change.** Keep install instructions, examples and tests in sync. Verify the affected
> workflows before marking the change complete, including human handoff when it changes.

> **Build for the product, not for this Mac or one VM (owner decision, 2026-12-16).**
> “every feature we develop is not specifically for this computer / vm instance but for
> the product so it should work on any mac after clean installations”. A feature is done
> only when it works on any Apple silicon Mac after a clean install of the release DMG,
> and in a new VM made from the shipped templates. Every guest-side change needs a
> delivery path, through DeskVM or the template build: the helper, udev rules, packages,
> kernel modules, settings. A manual install in the owner's VM proves the idea but does
> not ship it. Don't depend on state left on the development Mac: local builds, caches,
> keychain items, `~/vms` files. Verify on a fresh VM, or record under Progress that
> this wasn't done and what is still missing.

1. Read this whole file before you change anything.
2. When you start an item, mark it `in progress` in the Backlog with the date.
3. When you finish or stop, update the Backlog item **and** add an entry to the Progress log
   (newest first): date, what changed, how you verified it, commit hash, what is left.
4. Write down anything you learned the hard way under Gotchas, so the next agent does not
   relearn it.
5. Verify before you claim: build with `./build.sh`, run it, and check the result (control
   socket `snap` screenshots, `deskvm list`, SSH into the guest). Say what you did not verify.
6. Never rebuild the guest's desktop session by restarting `sddm` (see Gotchas).
7. Push completed changes to `main` and publish the verified macOS DMG from that commit.

## Coordination protocol (all agents: Claude, Codex, anyone else)

Several agents work on this repo at the same time, from different Macs. On 2026-12-10 three
branches (two from Codex, one from the MacBook Air session) sat outside `main` all evening, and
one of them silently reversed a product decision the owner had just made (KDE Plasma by
default on Debian). These rules exist so that does not happen again. They override any
habit of your own tooling.

**Branches and `main`**
1. `main` is the only integration branch and the only source for releases and tags. The
   owner runs what is on `main`, so finished work belongs on `main` the same day.
2. Start every session with `git fetch --all --prune`, switch to `main` and fast-forward it
   from `origin/main`. Check other sessions' outstanding work before editing shared areas.
3. Work directly on current `main`. Fetch again before pushing, integrate concurrent
   updates and rerun the affected tests. Run `cargo test --release` and use a normal push.
4. A completed change must land on GitHub `main` in the same session and get a new macOS
   Apple silicon DMG. Build from the exact `main` commit with `./tools/package-dmg.sh`, with
   `DESKVM_DEBIAN_AGENT` set to the output of `tools/build-debian-agent.sh VM DIR` for that
   commit (the Apps mode agent for Debian VMs, built in any Debian 13 VM). Verify the image,
   and publish it and its SHA-256 in a new GitHub release tagged to that commit. Verify the
   public assets and share the release link. Coordinate the next tag across sessions. Record
   any blocker under **Working now**.
5. Merging someone else's branch: do it when it merges cleanly and does not contradict an
   entry under **Owner decisions**. If it conflicts with a decision, or the conflict is a
   product choice rather than mechanics, stop and ask the owner; do not pick a side yourself.

**Claim before you build**
6. Before you start, add a line under **Working now**: agent, branch, area (files or
   feature), start time. Check the list first: if another agent holds the same area, pick
   something else or ask the owner. Remove your line when the work is on `main`.
   Areas that collide most: `src/apps.rs` + `src/apps/status_panel.rs` (status menu,
   progress window), `src/debian.rs` + `src/ops.rs` (Debian session, Plasma, ensure_*),
   `games/craterline/`, `net/`.

**Owner decisions are binding**
7. What the owner decided is recorded under **Owner decisions** with the date and his
   words. Do not reverse or water one down, even for a good reason (size, speed, scope).
   Write your case under **Open questions for the owner** and keep the decision until he
   answers. When the owner decides something new, add it here in the same commit.
8. Do not start a new feature, distro or service the owner did not ask for. Propose it under
   **Open questions for the owner**. "Leave it for now" means do not build it.

**Identity and history**
9. Commit as `Udi Romano <udirom@gmail.com>` (never a work address, never a machine-local
   address like `udi@<host>.local`) and add a trailer naming the agent:
   `Agent: Codex`, `Agent: Claude`. One topic per commit; the message says what and why.
10. Every change that lands gets a Progress log entry (rule 3 above) with how it was
    verified. Say plainly what you did not verify.

**The owner's machine**
11. Test in an isolated root (`DESKVM_ROOT=<scratch dir>`) with your own VMs, and delete them
    when done. Do not use the owner's VMs or their windows for tests (an agent closed his
    Firefox window on 2026-12-10). Kill only processes you started.
12. Reinstalling or restarting the owner's running DeskVM saves and resumes his VMs: say
    so in your reply when you do it, and do not do it while he is clearly in the middle of
    using a VM unless the change fixes what he is using.

### Working now
_One line per agent: agent · branch · area · since · what is left. Remove it when merged._



- Codex · main · Phase 3 completion evidence and remaining journeys · 2026-12-11 · The bounded direct-boot experiment is archived separately. Root IPv4 host-canary, file/environment/share, listed vsock-port and scoped HTTPS checks now pass on the unchanged verified app, with a connected control VM and adversarially reviewed fixture. Prepared Offline also passes. The managed Firefox guest clipboard, owner export and stale-control checks passed in disposable VMs. The physical input walkthrough remains open. Retention passed locally. In-flight APFS recovery and restart verification passed on the packaged app. Local artifact only; see docs/PHASE-3-COMPLETION.md.


- Codex · main · Phase 3 agent workspaces, session tools and VM recovery · 2026-12-11 01:00 IST · Offline sessions, Activity command handoff, reviewed project forks and patch export verified. One-use HTTPS, external harness decisions and disposable stdio MCP calls verified. Managed Firefox handoff and two runs in one chat verified. The prepared browser runtime and repeated single and paired launches passed. Disposable calls have owner-visible attribution, cancellation and recent outcomes. Run links now resolve to a focused native Activity view with current owner-side access checks. Native Activity actions and synthetic viewer input passed. Modifier forwarding, ordered key release after queue saturation, stale recovery callbacks and closed-viewer retirement are covered. Retained MCP tools now cover project files, Firefox, matching human decisions, network requests and scoped cancellation. Native SDK tests and existing Deep Agents and disposable MCP regressions passed. Native harness pairing, file and policy review, saved settings and individual revocation now pass the real-VM fixture. Native comparison of existing forks and stale-result redaction now pass real-VM tests. Displayed patches export through the owner API; the native save chooser opens. Shared VM/RAM admission and retained FIFO queues now pass the isolated crash/recovery fixture. Native creation of private human copies and explicit chat adoption now pass two-chat, held-input, crash and competing-action fixtures. One-slot consecutive comparison now passes with owner-kept immutable project results, separate retention, native review/delete and selected export. Durable offline Park/Resume now passes native, API and harness journeys plus crash, queue, storage and cancellation faults; all 59 Rust tests and 16 regression groups passed. Normal personal suspend/resume now passes on the unlocked Mac, preserving boot identity, saved files and a live process. Physical Mac input and live shortcut focus remain open. Local development preview only; public publishing remains outside this increment.


### Owner decisions
- **Real GPU, lighter Apps mode** (2026-12-15). “do the real fix … can you do the real gpu fix and push to github? also the shrink hidden desktop sounds sensible”. Build the VZ custom virtio-gpu path from docs/GPU.md (VirGL first, 2D display stays the fallback) and stop paying for the unseen desktop in Apps mode.
- **One source of truth** (2026-12-13). “ה manifest צריך להיות ה source of truth של כל workspace וה ui והסוכנים פשוט עורכים את אותו הדבר. אל תשאיר מסלולים מקבילים”. One definition for forms, code and agent workflows. Preserve reviewed, running instances and owner consent.
- **Workspace configuration** (2026-12-13). One reusable template, values per instance, external secret references, network and policy. Support a simple view and the full manifest for people and agents.
- **Startup and storage** (2026-12-13). Keep isolated starts fast and reveal which workspaces came from each base under advanced details.
- **Workspaces and instances** (2026-12-13). One reusable definition, independent instances started by a person or agent. Keep setup in code and in the app, expose agent tools, and configure secret references and delivery with the workspace. Keep ordinary work simple. Preserve Quick Launch, dedicated app shortcuts and advanced controls. A person can take over an agent task and return it after an interaction. Do not expose personal apps to an agent by default.
- **Startup and navigation** (2026-12-12). Prepare a clean base once for independent fast environments, including dedicated browsers. Keep sidebar labels in place on selection. Review outbound policy and interactive vault login after this work.
- **Start with the person** (2026-12-12). “תחשוב על ה user journeys מעיניים של משתמש אנושי”. Explain what the person can do, what changes and where they resume across the product.
- **Workspace UX and tracking** (2026-12-12). Keep the product generic. Move explanations out of default screens, preserve Quick Launch, advanced options and explicit security decisions. Track every change of scope with visible acceptance evidence.
- **Secrets** (2026-12-12). Implement Direct now. Design the Brokered proxy separately. Environment setup selects the source, when and how to deliver, and whether to ask. Ordinary tool users should never select individual package files.
- **Ordinary commands** (2026-12-12). “הוא פשוט מריץ yarn install וזה אמור לעבוד”. The environment defines credential source, timing, delivery and approvals. A matching tool should work without a separate resource request from the agent.
- **Provider-neutral workspace definitions** (2026-12-12). “זה פשוט חלק מהגדרת הסביבה שום דבר לא צריך להיות ספציפי לספק מסויים”. Tools and sign-in are environment choices. Describe access through named resources and policy. Keep vendor code in optional adapters, outside the workspace contract.
- **Development workspaces** (2026-12-12). An agent should choose a task workspace across repositories. Resolve only credentials needed for the operation, never persist development tokens in macOS tools, and retire the workspace after review. Keep Quick Launch, Mac app shortcuts and advanced VM controls. An on-call engineer's permission to delegate Write is distinct from approval of a change. Keep organization assignment and fleet control for later.
- **One workspace language** (2026-12-12). Give people and agents discoverable profiles for tasks, with clear policy and separate activation, delegation and action decisions. Finish local open source journeys first. Keep broad managed assignment and Okta on the cloud roadmap.
- **Start through an agent, cover every interface** (2026-12-12). “אני רוצה חוויה שפשוט אפשר להתחיל לעבוד עם המוצר דרך סוכן בלי להגדיר דברים” and “כל דבר שאנחנו בונים יש ביטוי ב ui, cli, api / mcp ו skill / plugin”. Apply this to every contributor and keep sensitive decisions in the owner's hands.
- **Light workspaces** (2026-12-12). Keep the full distributions for rich or persistent work. Offer a faster offline base for agents and a lightweight UI when a person needs to act inside the same VM. Coordinate the Claude Code mod and Codex equivalent with the vault and runtime changes.
- **Personal vault APIs** (2026-12-12). Support selecting a record for a workspace and opening a workspace from a record. No vendor browser extension setup wizard.
- **Open source first** (2026-12-12). Continue personal workspace management, template updates, operator-run record access and owner approvals before any hosted management work.
- **Workspace first** (2026-12-12). Start with a separate browser in a VM accessible from the Dock. GitLab Owner is an example. Build sharing access to a specific secret on top of reusable workspaces. Complete the open source product before cloud management.
- **One native library for personal VMs and agent workspaces** (2026-12-11). The owner asked to merge Activity into the main UI, with clear attribution and a better daily workflow.
- **Agent harnesses can use DeskVM as a tool** (2026-12-11). Start with a guest-only command from an existing conversation. Retain a VM explicitly when a person or a later tool call needs the same state.
- **Personal Mac apps** (2026-12-11). The owner approved 2A, 3A and 3B. Give personal
  Apps Mode windows a distinct Dock and switcher identity per machine and app, with
  badged icons, opt-in Applications shortcuts, custom names and optional idle suspension.
  Keep agent workspace control separate.
- **No X11.** Wayland only; no fallbacks, migrations or X11 test VMs ("I don't care about
  x11 and don't want x11").
- **Scope is Apps mode working perfectly**; new distros or features need his go ("apps mode
  should be perfect and thats it"). Debian Quick Launch was later accepted.
- **Debian template is downloaded on first Quick Launch, with progress, not bundled**
  ("it shouldn't be bundled... auto downloaded with progress indication", 2026-12-10).
- **Debian Quick Launch starts from a base guest and provisions the selected app**
  (2026-12-10). Terminal needs only SSH. The full KDE Plasma desktop is available
  through the install action in Overview.
- **Debian boots into a lightweight desktop with a launcher, terminal and file manager**
  (2026-12-11). New Quick Launch VMs have 4 CPUs and 4 GB of RAM. Browser packages and
  the full Plasma desktop are installed on demand.
- **Quick Launch Chrome uses a persistent, encrypted profile** and opens without a KDE
  Wallet configuration dialog (2026-12-11).
- **The status menu is the one place to open programs with minimum clicks**: Quick
  Launch plus every running VM's apps; no separate "VM Controls" popover that repeats it
  (2026-12-10).
- **Opening an app must give feedback and focus**: progress while it starts, the window
  comes to the front (2026-12-10).
- **Opening the desktop means Desktop mode**: programs opened inside the VM stay inside it
  (2026-12-10).
- **Overview fits without scrolling at the library window's minimum size** (2026-12-11).
- **The standard Plasma panel includes Konsole** (2026-12-11).
- **Omarchy is a full Desktop pilot with unattended first-boot setup** (2026-12-11).
  Download the ARM64 factory on demand, open its Hyprland desktop automatically,
  and use DeskVM's normal per-VM WARP default. The approved pilot is Desktop mode.
- **Game relay**: after deferring it on 2026-12-09, the owner asked on 2026-12-10 to use
  a Cloudflare Worker on his Free account for multiplayer. It was deployed and verified.
- **Craterline online matches** can start with CPU opponents before friends arrive.
  Late players watch the in-progress turn and take a CPU tank at the next eligible turn
  boundary (2026-12-11).
- **Work from current `main` and publish a DMG after each completed change** (2026-12-10).
  The owner confirmed continuing authorization on 2026-12-12. Proceed without
  asking for another release confirmation.
- Commit email `udirom@gmail.com`; never the work address. No force pushes.

### Open questions for the owner
_None currently._

## Architecture map

| Path | What it is |
|---|---|
| `src/main.rs` | `Config` (`vm.conf` key=value), cloud-init (`cloud_init`), VZ configuration (`build_configuration`), gvproxy relay (`start_gvproxy`), `VmWindow` (one VM: window, display fit, suspend/resume, lifecycle), CLI. |
| `src/library.rs` | `Manager`: the library window (sidebar, header, tabs: Overview, Hardware, Storage, Network, Sharing, Snapshots, Logs), pending-after-shutdown operations, quit flow, control-socket commands. |
| `src/ops.rs` | Work that is not UI: SSH (`ssh_run`, one shared connection per VM: `ssh_control_path`), guest monitor thread (stats, auto port forwarding, hostname, guest settings hook), snapshots, clones, disk growth. |
| `src/firstboot.rs` | The first install: `install_script` (`/usr/local/sbin/deskvm-install-desktop`, run by cloud-init and by Retry), the progress block of the monitor's stats script (`GUEST_SCRIPT`), the Mac-side state (`observe`, `state`, `status_line`), the overlay over the VM display, `retry`. |
| `src/apps.rs` | Seamless guest apps, Mac side: vsock listener on port 7100 (`listen`, after start/resume), protocol v1 codec, one `AppView` NSWindow per guest toplevel (frames → layer contents, newest frame only), keyboard (Mac → evdev, ⌘ = Ctrl, ⌃ = Meta), mouse, scroll, resize, close. Control commands `app NAME COMMAND…`, `apps NAME`. Design and wire protocol: `docs/SEAMLESS-APPS.md`. |
| `guest/deskvm-coherence` | Apps mode, guest side (replaces `guest/deskvm-apps`): systemd user service in the KDE Plasma Wayland session (KWin 6 and 5.27), wire protocol v2 over vsock 7100. `kwin.js` (KWin script: windows → our D-Bus service `org.deskvm.Coherence`, commands back by long poll), `kwin.rs`, `wl.rs` (zkde_screencast per window, fake input, ext/wlr data control), `pw.rs` (PipeWire SHM frames), `shot.rs` (Plasma 5.27: window pictures at 2× from KWin's ScreenShot2), `frame.rs` (diff → Frame), `main.rs` (mode, windows, input). `install.sh`, `.service`, `.desktop` (KWin authorization), `tools/fake_host.py` (TCP test host, run in the guest). |
| `guest/deskvm-apps` | Old guest side (a private Smithay compositor). Replaced by `deskvm-coherence`: single-instance apps (Firefox) crossed between the two sessions. |
| `tools/fake_guest.py` | Stand-in for the guest compositor (Python, vsock): one test window, logs input. Run it in a VM to test the Mac side alone. |
| `src/qcow2.rs` | Reading the Ubuntu cloud image (qcow2) into a raw disk. |
| `net/` | `deskvm-net`: Go replacement for gvproxy (same flags, plus `-mode none|warp|cloudflare|tailscale|wireguard`) with private networks run on the Mac. HTTP API on `<vm>/net.sock`: `/status`, `/status.txt`, `POST /pause`. Built by `build.sh` into `target/release/`; deskvm falls back to gvproxy when it is missing and no private network is set. |
| `net/third_party/gvisor-tap-vsock` | Patched copy: `forwarder.Dial` and `dns.Overlay` hooks. |
| `games/craterline/` | Craterline, the bundled game (Python + pygame). `build.rs` packs it into the binary. DeskVM installs it over SSH on the first Craterline launch in Debian and during the guest setup in Ubuntu and Fedora. It uses `/opt/craterline/.deskvm-version` to track updates. `games=0` in `vm.conf` turns it off. |
| `games/craterline/craterline/net.py`, `online.py` | Online play: stdlib WebSocket client on a thread (`net.Connection`, RFC 6455 codec shared with the local relay); `online.Session` = lobby + "shooter decides" sync (snapshots, leader, dropouts, reconnect + `welcome` snapshot for rejoins, turn timer / away seats); the saved seat for Rejoin is `store.save_online` (`~/.local/share/craterline/online.json`). `scenes.OnlineScene` is the Play Online menu and lobby. |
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
`menu` (the menu-bar menu as text), `select NAME`, `tab N`, `resize W H` (library window), `resize-vm NAME W H`, `popup KEY N`
(choose item N of a pane popup, as a click), `type KEY TEXT` (focus a pane field and type).
Apps mode: `apps NAME` (mirrored windows with frame), `appstats`, `point NAME WINDOW X Y` (move the guest
pointer in an app window, as the mouse would), `click`/`rclick NAME WINDOW X Y`, `key NAME WINDOW
EVDEV...` (a chord: pressed in order, released in reverse), `scroll NAME WINDOW X Y DY [1]` (a Mac
two-finger swipe of DY points with its phases at 120 Hz; `1` adds the Mac's momentum glide),
`close NAME WINDOW`, `wresize NAME
WINDOW W H` (as dragging the edge), `wpng NAME WINDOW` (the window's picture as
`.app-NAME-WINDOW.png`, in points), `cursor NAME` (the guest cursor as
`.cursor-NAME.png` with size and hot spot), `clipcheck TOKEN`.
Run a second, isolated deskvm for experiments with `DESKVM_ROOT=~/some-dir deskvm gui`.

## Gotchas (learned the hard way)

- macOS refuses notifications to an ad hoc signed app ("Notifications are not allowed for this application"), even launched through LaunchServices, so every preview build has no notifications. Owner decisions must never depend on them: `src/request_panel.rs` shows a non-activating panel instead, and `notify::allowed()` picks between them. The panel has no Return key equivalent and ignores clicks for 700 ms after a new request appears, so one key press or double click never answers two requests.

- The agent tool schema validator (`src/sandbox/sessions/agent/schema.rs` `valid()`) treats any `pattern` as "32 lowercase hex" (lease ids). A `pattern` on another field rejects every real value; use `minLength`/`maxLength` and check the value in the tool's handler.

- The control socket's UI test hooks (`workspace-ui`, `panel` actions, `popup`, `type`) press real buttons, Allow included, so they work only when DeskVM started with `DESKVM_UI_TEST=1`. Test launchers set it; a new hook that clicks or types must check `crate::ui_test_hooks()`.

- An `if let Some(x) = M.lock().unwrap().get(..)` keeps the guard for the whole body: locking `M` again inside deadlocks the thread (the OAuth monitor hung this way). Take what you need into a plain value first.

- A private network inside a Mac VPN: the VPN's utun (MTU 1300 on the owner's Mac) cannot carry WireGuard's full packets (1280 inner + 60 = 1340), and nothing reports the drop. Every response over about 1.2 KB then waited 4.3 s for the far end's TCP to give up on full-size segments. Quick check in the guest: `speed.cloudflare.com/cdn-cgi/trace` (790 B) against `/__down?bytes=0` (1.3 KB); the times should match. `routeMTU` in net/wireguard.go now fits the tunnel MTU to the carrying interface at start.

- The AppKit bordered state changes sidebar cell insets. Keep a stationary borderless button and place the highlight behind the selected row. Separate fresh disk creation time from the first observed window. The former can be below 100 ms while the latter still includes boot, desktop startup and application work.

- Keep the project review alert's Cancel and Grant access responses distinct from inline controls. Use separate response codes from 1002 for auxiliary actions, and only route a sender belonging to the current modal. Exercise cancel, selection and changes to files before accepting an access UI change.

- Use shared status probes for the local vault activation. An exclusive probe could look like an active owner to another reader. Check the live owner and the file identity as well. Run concurrent reads after closing the owner.
- Brokered authenticates one supported GET at a time. Test a metadata lookup and a tarball read. A lockfile pinned to the original URL may skip the configured registry. Never silently downgrade to Direct.

- Schedule AppKit consent via a run loop selector. A modal alert inside the main dispatch queue can prevent control socket events during approval. A missing local activation must fail the individual invocation, since an error escaping begin_tool can terminate the worker. In registry fixtures, hash and serve the same archive bytes to avoid different gzip timestamps.

- For Direct, test the explicit recipient header, an authenticated operator fixture and a real tool. A successful mediated read alone exercises none of the Direct delivery path. Keep placeholders and proxy substitution out of shipped claims until NET-02.
- Workspace labels can come from user data. Inspect a fresh empty state and populated state separately. Never rename a saved profile to remove an example from product copy.

- **Ordinary tool commands.** The base Debian image has no Yarn or Node. Verify the extracted ARM64 executable and standalone script separately. The private loopback exists only during a matching job. A lockfile with an external tarball URL will not automatically use a local registry. Test first use, cache reuse, failure and control transitions. Use the Deep Agents interpreter for the network regression check.

- **Resource names are profile-scoped.** Filter bindings when narrowing template destinations. Omit empty bindings from serialized policies to preserve pins. An approved URL and a valid provider identity are independent checks. Deploy the reader and its adapters together.

- **Restricted release downloads.** GitHub can show a release to an authenticated CLI while a first anonymous download returns 404. Never change visibility or inject credentials. Use the owner-only image import. Native `empty` requires the base image and `demo` requires desktop, even with the Firefox runtime bundled. Use a fresh test root for each.
- **Named resources.** A bare HTTPS host authorizes any path for one GET. Never mix it with a restricted alias on the same host. A rejected path does not consume an approved GET. Revoke the unused grant before requesting a new one. A local grant does not authenticate a principal to an operator service.
- The builder serial port can emit terminal reset sequences. Preserve full receipt line boundaries and check the file only after the builder stops and drops its attachments. Never accept an interrupted, incomplete, unrelated or duplicated record. The prepared recipe includes the source files, so a change requires a fresh build.

- **Repeat plugin installation.** Codex resolves macOS folder aliases such as `/var` to `/private/var`. Claude can keep the supplied path. Exercise both an alias and its target in installer tests, even under a custom temporary directory.

- **Personal shortcuts.** Create icons offscreen. AppKit drawing may abort during shortcut signing from the CLI. Test both a missing icon and a fresh one with the private root.
- **Firefox input tests.** A valid frame can arrive before the project page paints. Wait for the expected title and target pixels before sending input. Observe the result on that page without replaying clicks or keys.
- A skill can load without the MCP tools. Verify the actual Codex app-server tool list and Claude connection after installation in clean profiles. Check the plugin namespace, hook trust and the original conversation ID on reconnect. Never assume an unbound server can recover after it exits.
- Local CLI shortcut signing runs without an AppKit session. Keep icon rendering offscreen. After isolated Library shutdown check its exclusion lock and guest cleanup. A socket inode alone can remain after quit.

- **Skill and plugin releases.** Edit the shared skill first and run `cp skills/deskvm/SKILL.md plugins/deskvm/skills/deskvm/SKILL.md` in the same change. Plugin caches need their own copy. Check both manifests, mod and hook with `python3 tools/test_harness_plugins.py --hosts`. Codex CLI 0.163.0 installed a portable manifest but omitted its hook. Verify actual hook discovery with the supported `.codex-plugin` manifest. Review and trust remain user choices.
- **Light Firefox.** A ready command service does not imply a window. Recheck the lease after the first frame, fence the current controller before input, and preserve dormancy across restore. The browser pack belongs to the per-VM launch. Adding it or user data to a sealed builder breaks isolation. Keep browser and command recipes in separate cache directories.
- **Personal vaults.** The clean terminal image can lack the package lock directory. Create it before locking. Keeper ML-KEM 1.0.2 needs a verified source build on Linux ARM64. Browser use relies on Wayland primary selection being discarded by the Apps bridge. Keep this invariant when changing clipboard support.


- **Personal workspaces and decisions.** Names can be reused. Compare machine identity and template digest before acting on a saved row. Give each new record or target its own share name. Update the customer-run script before opening the console. Remote revocation requires the policy version, independent of the template revision. Treat an interrupted claimed operation as uncertain.

- **Combined skill installation.** Personal-only builds print the installed path. The multi-harness installer prints “Installed” before it. Verify the actual destination and contents. Keep both sets of instructions in the single bundled skill.

- **Recovery interruption testing.** The recovery folder and parent are synced before clonefile. Account for both in calibration. A timer alone cannot validate a trial. Require evidence on both sides of SIGKILL and never treat a missed timing window as a pass. The tested APFS volume finished the copy even though the broker was killed.

- **Template ownership.** Save and Grant access are independent. Never look up a connection by the current template name or change its policy when a catalog entry is removed. Keep the template field absent in legacy policy JSON, since serialized policy bytes participate in existing checkpoint checks. Disposable calls retain limits but must clear the project identity.

- **Guest observation during browser setup.** Run a one-shot log observer asynchronously. Waiting for the browser from cloud-final can block the display login. The managed bridge reports `clipboard=none`. The harness permission test must use a well-formed nested owner request so the real broker checks the client's authority.

- **Personal recovery UI test.** Selecting a suspended VM does not make the Library key. Bring the isolated app’s library forward and wait for its enabled Resume button before delivering Return to that process. A failed-restore marker alone cannot establish keyboard readiness.

- **Adoption replay** returns the bound workspace’s current status. Test exact replay immediately. After a command, assert the last observed outcome changed while every field of the original lease stayed fixed.

- **Workspace time limits.** The run and any earlier help deadline keep ticking through queueing and parking. Recheck the clock inside the control transaction before clearing a pending question. A parked checkpoint binds controller and question, so record the private stop separately until restore consumes that binding. Use the new version for owner input. A stopped run can only report its final outcome to the harness. A late agent command, Return, Extend or accepted offer cannot reopen it. Check both expiry and revocation after staging live exports. Saved results have a separate lifetime.

- **Interrupted-file recovery never boots the old disk:** its EFI/root identifiers can duplicate the clean template. Boot and verify the clean root before USB hotplug; do not substitute device ordering. Recovery preparation descendants intentionally inherit source/capacity exclusions until bootstrap finishes. On cancellation kill the owned process group, then reacquire a fresh source lock before publishing or deleting scratch. `cp -c` may fall back to copying; use `clonefile` for a strict CoW requirement. Persist directory parents before ledger reservations and handle orphan reservations whose parents are absent.

- **Root isolation evidence needs a connected control:** an invented dead gateway or guest loopback can produce false isolation passes. Use the identical routes/neighbor entries against actual host canaries through a connected disposable VM first. Confirm UDP delivery, bound the negative observation interval, count proxy ingress before parsing and propagate background-handler failures. A copied in-use ticket is insufficient by itself: assert scope denial and a simultaneous independent grant succeeds. Never promote these bounded probes to complete root-boundary certification.

- **Prepared boot and generated SSH:** systemd 257.13 mount-monitor throttling can defer otherwise-ready mounts for about one second. The prepared-only manager setting raises its burst to 32 while retaining the interval and boot dependencies; revalidate on a guest-image update. Mask `systemd-ssh-generator` as well as SSH service/socket units: it independently generates vsock and local SSH listeners. Cache recipes must include both changes. Existing live and parked clones preserve their previous configuration; test an actual old-build Park/new-build Resume rather than claiming retroactive hardening.

- **Prepared command images:** the pinned base's virtual disk is 8 GiB even though older launch code requests a 6 GiB minimum. Stop and runtime-mask random-seed/machine-ID writers before clearing generic-image state; clear the D-Bus ID and MAC-specific networking too. Require a fresh nonce-bound sealing receipt plus natural Stopped, close VZ attachments, then hash/publish. A host-forced stop is never successful sealing. Validate stopped-image absence checks as guest root so permissions cannot masquerade as missing files. Interruption fixtures must confirm the worker is stopped and check receipt presence before labeling the boundary.

- **Profiling cleanup and reporting:** do not let TemporaryDirectory remove VM disks after a failed quit or broker crash. Reap the exact fixture broker, acquire worker/capacity/owner exclusions before deletion, and preserve the root when retirement is uncertain. Persist overall running/completed/failed status and setup/cleanup errors as well as trial outcomes. A successful VZ start callback is not guest readiness; worker and caller timings have different origins, and a post-first attempt is not necessarily a cache hit after failure.

- **Saved-runtime durability:** sync the complete newly-created directory chain before allowing source retirement, and parent-sync deletion even when a retry finds a path already absent. Only then clear storage charges. A failed Park worker must retire without End/consumption so a checkpoint published just before an error can still be validated. Waiting-for-human browsers resume with a `nobody` input fence, preserving the pending question until explicit Take.

- **Native test clicks:** after an API handoff, wait for the authoritative session version in Activity. A deferred AppKit click may lose its monotonic tag on redraw. Retry only an opening form when there is no modal, its exact tag has retired and a fresh matching action is visible; bound by one deadline. Never retry a confirmation or an uncertain mutation. Bind form edits and confirmation to the captured window.
- **Stable worker retirement:** keep per-session lock in `.workspaces/worker-locks`, outside all live/attempt/checkpoint directories, and never unlink or replace its inode. Close the broker reference after spawn; retain the adopted worker and capacity FDs until process exit, including asynchronous VZ teardown and error reporting. Restore CLOEXEC before helpers. An acquired empty lock does not prove a legacy worker exited: retain admission plus both actual slot locks through cleanup, even when the live directory is missing. Only a new guarded launch writes the version marker. Nonblocking lock contention keeps durable cleanup pending.
- **Ended access is already committed:** cleanup errors after End/Release/Revoke must not report the access transition as failed or stop revocation of remaining sessions. Keep `cleanup_pending`, retry on the sweeper and display pending retirement/cleanup separately. Legacy cleanup can wait for unrelated VMs; the UI must not claim that this specific worker is still running. Stable lock files remain as tombstones because session IDs are not reused.

- **Command-service teardown:** the guest flushes its final result before exiting, so `MaxConnections=1` can close the next connection before hello. Retry only a closed/reset header read before any request write, under one deadline. A partial write can leave the cancellation `sent` flag false; never use that flag as retry proof. Check the actual shared cancellation flag and deadline during connect and immediately before the first request write. Unknown post-dispatch outcomes are never replayed. The controlled probe delays only its own runner after the final result and verifies exact execution counts and absent canceled/expired mutation markers.
- **Checkpoint publication and attempts:** exclusive rename plus file/staging/parent sync prevents replacement, but an error after rename can still leave a complete checkpoint. Preserve and reconcile that destination. Validate the exact cloned attempt bytes before opening writable VZ devices, reject attempts nested in their source checkpoint, and never restore writable disks directly from the original. The development probe's repeated restore is deliberate test behavior; public resume must atomically consume the generation at Ready. A timeout can leave VZ transitioning; close admission until its state or worker retirement is established.

- **Kept project results** are immutable owner-only capture manifests, not resumable VMs. Bind unique capture ID and patch digest to the captured baseline/identity/timestamps/outcome. Save the exact displayed capture; the confirmation discloses that later edits and runtime/browser state are discarded. Finalization persists the result, retires access and queues cleanup in one transaction, with deadline validation immediately before retirement. Return the saved result even if disk cleanup must retry.
- **Result lifetime and replay:** finalized is terminal everywhere, including client Release and acquisition/reconnect. Results have an owner-selected deadline independent of source expiry or harness revocation; deleted/expired replay tombstones cannot recreate or extend them. Purge temporary captures on loss/end/restart. Saved list summaries omit patch bodies so Activity does not reread 64 MiB. Revalidate after export staging and at deferred display, and distinguish a failed status query from a confirmed absent result. Result availability does not prove that an orphaned worker has exited; its inherited slot remains reserved until it does.

- **Human-origin copies** are private until explicit adoption. `human_origins` is separate from the connection supplying baseline/policy. Client `authorized()` rejects unadopted copies, and the ordinary Return path must never grant first access. The native creation preview discloses revocation's effect on these copies and the source's earlier deadline. Return committed creation IDs before scheduling; queue failures must not disguise a successful batch.
- **Adoption fences** use human → nobody → agent at increasing control versions. Persist `adopting`, acknowledge both guest fences, then atomically consume the offer, bind the chat and grant access. Any failure stays unavailable; restart interrupts adoption. Invalidate offers before admitted human commands/input. Replaying accepted offers after changed control is superseded, never a fresh grant. Acceptance shares current guest state, not a frozen baseline snapshot.

- **Shared capacity locks:** reserve VM/RAM before persisting `preparing` and spawning a worker. The worker inherits the same open-file-description lock and immediately restores close-on-exec. Release by closing references, never `LOCK_UN`, which would also unlock a surviving worker. Unknown locked-slot metadata counts as 4 GiB. Parallel test subprocesses can briefly inherit a close-on-exec lock before their `exec`; positive release assertions must allow bounded eventual availability while denial checks remain strict.
- **Queue recovery:** queued requests retain IDs and original deadlines across restart, but already-started work becomes lost and commands are never replayed automatically. Priority, queue positions and admission counts exclude expired/revoked clients. Sweep partially completed revocations after a crash. The Deep Agents readiness timeout exposes `WorkspacePending.workspace`; cancel explicitly or reconnect because waiting out the SDK timeout does not cancel admission.
- **Live comparison capacity:** two retained copies must both be ready and human-controlled. A command finishing or a human takeover does not release capacity. A queue alone does not implement consecutive comparison. Native harness adoption is a separate explicit offer/acceptance contract.

- **Native comparison snapshots** require distinct sessions, exact baseline equality and both current human leases. Capture prior harness results from stored public operation replies; review helpers have private replies and must not become a misleading successful test result. Revalidate after both captures and again before deferred display. Keep the displayed digest when saving; another review may have replaced the stored patch.
- **Native save-panel testing**: on current macOS, `NSSavePanel.ok(_:)` cannot be invoked programmatically ([Apple](https://developer.apple.com/documentation/appkit/nssavepanel/ok%28_%3A%29)). Direct OK/cancel attempts did not complete on this locked host. The comparison fixture tests native reviews, owner-API export of the displayed digest and opening the real chooser separately. It ends its test VMs, then terminates only its own UI with that chooser open. Acceptance/cancellation requires an unlocked UI walkthrough.

- **Native pairing dialogs** must enter AppKit's modal loop outside a main-dispatch callback. Keep the callback short and schedule the retained result through the delayed `pairingReply:` selector; otherwise the modal can starve owner UI requests. Keep the busy guard set through review and approval.
- **Pairing scope and defaults**: a selected subfolder captures its actual Git root, which must be visible in the review. Recheck the content digest and installed browser runtime before granting access. Resolve omitted command and VM durations at the authenticated broker using the paired limits; explicit excessive values still fail. Adapter setup must identify the originating chat.

- **MCP retained sessions** require `--project` and a paired key. Save request and operation IDs across reconnects. A cancellation intent permanently stops that command ID, including before admission. After canceling a file upload, restart with a new upload ID. Guest file scripts are part of operation fingerprints, so keep the shared `FILE` program byte-for-byte compatible for replay.
- **MCP handback** uses `workspace_decision`. A matching request and agent ownership alone are insufficient. The event version must equal the current version, with a ready workspace and no new pending request. Copy `deskvm_files.py` with either downloaded adapter and `deskvm_workspaces.py` with the retained MCP server.
- **MCP takeover fixture** delays upload and cleanup requests before the real CLI. Keep authorization in the unmodified broker and publish fixture result files with an atomic rename. The test proves that ordered race, not physical GUI delivery.

- **Managed viewer input** shares the personal modifier mapping. Ordinary admission is bounded, and an ordered release marker has reserved capacity. Keep input paused until releases are acknowledged. Bind every reset and callback to its original control version, window and generation. A closed viewer retains its queue until the session ends. Retire from session phase and expiry because terminal sessions remain in Activity history.
- **Native Save panels** can ignore a test process's requested starting directory. Check the exact folder and generated filename through the test app, reject existing names and only interact with that PID. A hidden panel can block graceful Quit.
- **Native Activity tests** use the owner-local `workspace-ui` hook alongside `dump` and `snap`. Buttons must come from the current render and control version. Synthetic AppKit input on a locked Mac verifies translation and ownership, while the real key-window shortcut guard rejects input without focus. Test physical dispatch separately on an unlocked Mac.
- **Scoped formatting** uses rustfmt on the files being changed. Running it across this legacy tree produces unrelated formatting churn.

- A VZ restore failure can leave a damaged backend. Release the failed VM and its view on the main queue. Calling stop on a failed restore produced a macOS virtualization service crash on this test host.

- Craterline enables SDL key repeat for aiming. A held Enter can cross the scene
  boundary from a menu into the field and fire immediately. Keep the action key
  guard in App across scene changes and test both key release and loss of focus.

- Check the running Dock tile after a full DeskVM exit. Directly spawning deskvm from
  a pinned stub can leave the manager owning the guest tile and add a second tile for
  the presenter. Start the exact host .app via Launch Services instead. After a cold
  launch verify one guest tile, an independent manager and activation of the app
  window by clicking the already-running tile. Spotlight metadata alone is insufficient.

- Keep Mac app identity tied to the machine identifier, never to the editable VM name.
  An app may be unhidden well before AppKit makes its window key. Match private IPC replies
  by request ID across animation delays. A modal alert inside a launch timer can block the
  next machine. Use a sheet for asynchronous launcher errors. Minimal Debian may have
  librsvg without the GdkPixbuf SVG loader.

- **Omarchy in Apple Virtualization**: the stock Try Omarchy factory boots but its
  kmscon wizard can stay black on VZ. The Desktop pilot verifies the exact ARM64
  factory before applying the small provisioning delta in `guest/omarchy/`. The
  unattended setup reaches a full Hyprland session using the VZ display. Omarchy
  enables UFW by default. Its initial setup must admit port 22 from the VM
  gateway in addition to enabling key-only SSH. Keep the factory digest, delta,
  and cache key in sync when updating the upstream image.

- **Craterline HUD fonts**: the Mac fallback font is narrower than Debian's DejaVu Sans. Size
  HUD controls from the active font and verify text in the guest as well as on the Mac.

- **Shared Git metadata**: the primary `work/deskvm` folder contains the Git database
  for the linked worktrees. Keep it in place when clearing test builds and VMs.

- **VM creation on stock macOS**: Apple's LibreSSL `openssl passwd` lacks `-6`. Generate guest
  password hashes in Rust. SHA-crypt salts are limited to 16 encoded characters, so supply 12
  random bytes to the encoder before hashing.

- **DMG verification on macOS 26**: use `codesign --display --xml --entitlements -` to get a
  plist for PlistBuddy. With `lipo`, put the binary path before `-verify_arch arm64`.

- **Debian Quick Apps**: standalone KWin needs `kwin-common` for its screencast plug-in and an
  XDG applications menu so the desktop service cache indexes the helper's restricted Wayland
  interfaces. Keep the authorization for the helper in its installed `.desktop` file. The
  IPv4-only DeskVM links should set Debian Netplan's `accept-ra: false`; the DHCPv6 failure
  otherwise kept the static address from being applied and delayed startup by two minutes.
  When installing graphics after SSH has started the user manager, reload its units and start the
  PipeWire sockets before greetd. Otherwise the agent sees KWin but cannot create a capture stream.

- **Fedora SELinux and the Rosetta share**: virtiofs files are `unlabeled_t`, so
  systemd-binfmt (init_t) may not execute `/mnt/rosetta/rosetta`: "Failed Units:
  systemd-binfmt.service" at every login. New Fedora VMs mount it with
  `context=system_u:object_r:bin_t:s0`; `ops::ROSETTA_SELINUX_FIX` (in ensure_guest_settings)
  fixes older ones (fstab; remount only when Rosetta is not registered: a registered
  interpreter keeps the share busy and a second mount would stack).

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
  compositing and animations are off for that reason. Exception: a Debian VM with `gpu=virgl`
  (Hardware → Graphics, macOS 27) draws on deskvm's own virtio-gpu through virglrenderer on the
  Mac GPU (`src/gpu.rs`, `src/virgl.rs`, docs/GPU.md "What was built"). Such a VM cannot suspend.
  KWin picks that card through `deskvm-session-loop`. The desktop login must be a `wayland`
  logind session (greetd drop-in `deskvm-session-type.conf`): with a `tty` one, logind can elect
  deskvm's long-lived SSH login as the display session and KWin then fails to activate its
  session after greetd starts the desktop again.
- **Mac keyboard**: ⌘ arrives in the guest as Meta, so ⌘V opened Klipper instead of pasting.
  The guest swaps Win and Ctrl (`ctrl:swap_lwin_lctl`).
- **Sound**: VirtIO sound needs a driver for the exact running kernel, then a real PipeWire
  sink. `/proc/asound/cards` must show `virtio-snd`; `wpctl status -n` should show a real
  default instead of `auto_null`. Ubuntu cloud's `linux-virtual` omits the driver. Install
  `linux-image-generic` in the retryable desktop transaction: cloud-init can mark a
  once-per-instance package module as run even when provisioning stops partway through.
  `linux-modules-extra-$(uname -r)` plus `modprobe virtio_snd` repairs a running Ubuntu guest.
  Fedora's ARM64 `kernel-modules` contains the driver. If its exact package has aged out of the
  mirror, install the current complete kernel before the first reboot. For prebuilt Debian,
  check that the installed ARM64 kernel has the module and that PipeWire and WirePlumber are present.
- **Clones on user networking keep the MAC**: the guest's netplan matches on it.
- **Suspend** needs free Mac disk space of about memory + 1 GB; deskvm refuses otherwise.
- **objc2**: callbacks can fire while an object is still being built (`windowDidResize` during
  `setFrameUsingName`); guard ivars with `get()`, never `unwrap()` there.
- **Curated Go proxies** can block very new module versions with 403.
  Pin older ones (Tailscale v1.104.2, `golang.org/x/crypto` v0.59.0 worked).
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
  deps off, `pipewire` itself. Wayland scales on its own, so the guest settings script only sets
  `AnimationDurationFactor` (font DPI or GDK_SCALE would double it). Plasma 6 ignores the ACPI power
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
- **Craterline tests over SSH**: `--selftest` needs `SDL_VIDEODRIVER=dummy SDL_AUDIODRIVER=dummy`
  ("No available video device" otherwise); `online_test.py` sets them for its bots. Tar from the
  Mac with `COPYFILE_DISABLE=1 tar --no-xattrs` or GNU tar warns about every file. Bots run in
  fast mode (a whole match in a few seconds), but turn and shop clocks are wall time.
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

- **deskvm-coherence (Apps mode agent)**:
  - KWin gives `zkde_screencast_unstable_v1` and `org_kde_kwin_fake_input` only to a client whose
    `/proc/PID/exe` equals the `Exec=` of an installed `.desktop` with
    `X-KDE-Wayland-Interfaces=` (works with `NoDisplay=true`; same on 5.27 and 6.7). Run the
    agent from `/usr/local/bin/deskvm-coherence` when testing, or the globals are missing.
  - Bind screencast at version ≤ 5: v6 replaces `created(node)` with an object serial. Cap
    every bind at the XML's version (`Interface::interface().version`): Ubuntu's XML is v3 and
    wayland-client panics on a higher bind range.
  - Plasma 6.7 has **no `zwlr_data_control`**, only `ext_data_control_v1`; 5.27 has only wlr.
    wl-clipboard then falls back to a 1×1 focus window (it showed up as a KDE window, and
    `wl-paste` hung). Test the clipboard through Klipper (`qdbus-qt6 org.kde.klipper /klipper
    …getClipboardContents / setClipboardContents`).
  - A **locked KDE screen** takes every injected key (focus goes to a full-screen `kwin_wayland`
    window). Plasma's idle lock fires even with autologin. SetMode(1) runs
    `loginctl unlock-session` for the user's Wayland session and holds
    `org.freedesktop.ScreenSaver.Inhibit` while Apps mode is on.
  - The guest's xkb swaps Win/Ctrl; the host sends ⌘ as KEY_LEFTCTRL, so the agent sends 125
    for 29 (and 126 for 97) when `kxkbrc` has the swap options, or every ⌘ shortcut is Meta.
  - KWin scripts: plain JS objects are accepted for rects (`w.frameGeometry = {x,y,width,height}`).
    Un-maximizing is a round trip with the app that ends at the app's old size: resize after the
    next `frameGeometryChanged`. `callDBus` with a callback never calls it on a D-Bus error or
    timeout (25 s), so the long poll answers within 10 s and the agent reloads the script when
    polls stop.
  - KWin 5.27 scripting has no `clientGeometry`/`clientPos`/`maximizeMode`: the content is
    frame ∩ `bufferGeometry` (SSD: buffer inside frame; CSD: frame inside buffer + shadow).
    5.27's window stream is the client area at **1×** (KWin 5.27 renders it with
    `setRenderTargetScale(1.0)`; blurry on Retina). So on 5.27 the stream only says "changed" and
    `shot.rs` takes the picture with `org.kde.KWin.ScreenShot2.CaptureWindow`
    (`native-resolution`): 2× pixels. ScreenShot2 is restricted like the Wayland globals:
    `X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2` in the same `.desktop`.
  - KWin 5.27 after a resize renegotiates the stream size (we get the new Format) but then never
    sends again: its renegotiation sets `m_streaming = false` and only a stream **state change**
    sets it back. The agent pauses and resumes its side (`pw_stream_set_active`) 30/100 ms after
    a new size and re-kicks if no picture came within 600 ms. (Earlier "the stream ends on
    resize" was our own retry tearing it down.)
  - KWin 6.7 window streams: client area at device pixels, first frame on connect, none while
    idle, a new size renegotiates in place. Popups/menus/tooltips are their own KWin windows
    (`popupWindow`, `transientFor` = parent), so they stream separately.
  - `pkill -f PATTERN` over SSH kills the SSH shell too when its command line contains PATTERN:
    use `pkill -f "[f]irefox"`.

- **First install, what the guest says**: `/var/lib/cloud/instances/*/sem/config_power_state_change`
  is cloud-init's last per-instance module (our reboot): written during this boot = install over,
  restarting; older = done. `/run/cloud-init/status.json` without `result.json` = cloud-init still
  running (`v1.stage`). The desktop's apt output is in `/var/log/deskvm-install.log`, the base
  packages' in `/var/log/cloud-init-output.log` (root:adm 640; use `sudo -n`). Markers:
  `/var/lib/deskvm/desktop-installed` or `desktop-install-failed` (VMs from 2026-12-09 on).
- **Console spam** ("Started session-NNN.scope" on the VM's screen during the first install) is
  systemd's boot status on tty1 (cmdline `console=tty1 console=ttyAMA0`): one line per SSH
  login, i.e. per monitor poll. `console.log` (hvc0) does not show it. Fixed twice: one shared
  ssh connection (ControlMaster, `<vm>/ssh.ctl`, ControlPersist 60) and `bootcmd` sends
  SIGRTMIN+21 to PID 1 (`systemctl show -p ShowStatus` → `no`).
- **ssh ControlMaster**: unix socket paths max 104 bytes and ssh adds 17 characters while it sets
  one up; `ssh_control_path` falls back to `/tmp/deskvm-<hash>.ctl`. The backgrounded master
  detaches from the caller's pipes, so `ssh_run` (piped stdout/stderr) does not hang. `deskvm
  ssh NAME` (CLI) builds its own ssh command and does not share the connection.
- **cloud-init `power_state.condition`**: use the list form (`[test, -e, FILE]`); a failed desktop
  install must not reboot (old runcmd rebooted into NetworkManager without NetworkManager
  installed: no network, no way back over SSH).

- **Plasma 5.27 on Wayland (Ubuntu 24.04) ignores the power button**: PowerDevil holds logind's
  handle-power-key inhibitor and then does nothing (`powerButtonAction=8` works on X11 only), so
  Shut down hung. `/etc/systemd/logind.conf.d/deskvm-power.conf` (`HandlePowerKey=poweroff`,
  `PowerKeyIgnoreInhibited=yes`) fixes it from the next boot (a logind SIGHUP was not enough).
- **The monitor's guest script must exit 0**: its last line was `pgrep plasmashell || pgrep
  gnome-shell && echo desktop=1`, which fails until the desktop runs, so `ssh_run` returned an
  error on every poll of the first install and the status stayed "starting the first boot" for
  the whole install (Ubuntu, 15 min). `GUEST_SCRIPT` now ends with `exit 0`.
- **The first-boot reboot is quick and stays in the same VZ run** (VM state stays Running; SSH
  is back ~10 s later, before Plasma). "Desktop ready" waits for `plasmashell`/`gnome-shell`
  (`desktop=1` in the stats script), or 5 minutes.
- **Ubuntu KDE is Plasma on Wayland since 2026-12-09** (`/etc/deskvm-wayland`); VMs made before stay
  on X11 and are not supported (no X11 code is left). Session file
  on 24.04: `/usr/share/wayland-sessions/plasmawayland.desktop`; Plasma 5.27's `kscreen-doctor`
  takes the same `output.NAME.mode.ID` / `output.NAME.scale.N` and `-j` as Plasma 6.

## Backlog

- `checked (2026-12-13)` MAINT-02. REL-12 pending remote receipt. Network helper dependency maintenance and package verification.
- `checked (2026-12-13)` SRC-01, SRC-02, SRC-03. REL-11 verified aa149c1. One source of truth, retained inputs and versioned review.
- `checked (2026-12-13)` DEF-01, DEF-02, DEF-03. REL-10 verified 9233786. Template and instance values, manifest review, provider selection and isolated validation.
- `checked (2026-12-13)` BASE-04, UX-12, BOOT-02. REL-09 verified ed27a99. Advanced VM origin view, isolated fast opening, private disk accounting.
- `checked (2026-12-13)` WS-01/02/03/04, UX-11, NET-04, VAULT-02. Workspace definitions and instances, handoff and local tool access. Track REL-08 via the WORK.md release receipt.
- `done (2026-12-12)` BOOT-01 and UX-10. Reuse clean prepared disks and keep navigation fixed. Follow with NET-04 and VAULT-02.
- `done (2026-12-12)` Task-first Library, access and agent journeys.
- `done (2026-12-12)` Local Brokered reads, owner history, setup reuse and vault status checks (NET-02/03, AUD-01, SET-01 and OPS-05). No hosted service.

- `done (2026-12-12)` OPS-02, OPS-03, OPS-04, DIR-04, DIR-06, DIR-07 and MAINT-01. Local Direct for one lease and network module refresh. Physical, staging and live overlay verification remain open.

- `done (2026-12-12)` OPS-01, DIR-05. Tested with synthetic inputs only. Run a paired multi-project workflow using separate on-demand resources. Make Direct setup usable without JSON.

- `done (2026-12-12)` UX-05, UX-06, UX-07 and PM-02. Physical review remains with UX-02 and UX-04. One Workspaces surface, stale navigation guards, release evidence on the board and native checks at two sizes.

- `done (2026-12-12)` Track requests through review and release in WORK.md. Simplify the native workspace list, creation, profiles and connection flow. Preserve shortcuts, advanced controls and authority checks.

- `done (2026-12-12)` Direct guest env and file delivery plus the scoped Brokered proxy design.

- `done (2026-12-12)` Run ordinary tool commands with lazy reads, owner-reviewed automatic or per-use access and pinned tool files. Follow up with staging identity, registry and lockfile compatibility.
- `done (2026-12-12)` Provider-neutral bindings in the paired workspace and self-hosted reader. Environment setup owns CLI sign-in. Validate the chosen connectors and identity layer in staging.
- `done (2026-12-12)` [Verified offline import](docs/DEBIAN-IMAGES.md) when anonymous GitHub downloads are unavailable. Preserve automatic first-use download when available.
- `done (2026-12-12)` [Development copies and named resource reads](docs/DEVELOPMENT.md). Pending separate validation of an authenticated staging gateway, live providers and a full registry install. General CLI credentials and production execution remain outside this preview.
- `implemented locally (2026-12-12)` Light receipt framing and verification. Watch for another missing builder receipt. Retain the sanitized builder evidence before cleaning an isolated failed test.
- `done (2026-12-12)` Repeat plugin installs recognize aliases of the same directory and preserve other marketplaces (`36110f7`).
- `done (2026-12-12)` [Personal profiles and guided workspace creation](docs/WORKSPACE-PROFILES.md), [delegated check consent](integrations/access/README.md) and [proposed organizational controls](docs/CLOUD-DESIGN.md).
- `done (2026-12-12)` [Agent profiles and paired discovery](docs/WORKSPACE-TEMPLATES.md) (`0275adc`).
- `done (2026-12-12)` Verified the local CLI shortcut creation crash fix from integration (`898f71f`) with two stopped VMs.
- `implemented locally (2026-12-12)` [DeskVM interface checklist](docs/INTERFACES.md), [agent setup](docs/AGENT-START.md), discovery, native MCP, bundled host plugins and owner API. Release owner handles integration. Still open: ordinary first launch from Applications, physical project consent and the real third-party chat handoff, handback and export.
- `done (2026-12-12)` [DeskVM plugins and human handoff in Claude Code and Codex](plugins/deskvm/README.md).
- `done (2026-12-12)` Personal vault picker, Keeper and Bitwarden clients, encrypted one-use handoff, workspace-first and record-first selection. Provider login and account lifecycle checks still require approved staging.
- `done (2026-12-12)` Light commands and on-demand Firefox with same-VM human handoff. See [Light workspaces](docs/GUIDE.md#light-workspaces).
- `done (2026-12-12)` Native personal workspace management, side-by-side revisions, self-hosted approvals, history, revocation, operator preflight and offline provider tests. Real vault enrollment and cross-device approvals need separate staging verification.
- `done (2026-12-12)` Published the combined personal workspaces and Phase 3 in dev.28 at `5322e78` after owner approval. Physical handoff and comparison still need manual verification.
- `done locally (2026-12-12)` Separate run and help deadlines, workspace retention and bounded owner actions.
- `done locally (2026-12-12)` Interrupted restore, clone cleanup, mount interruption and unsupported recovery volumes.
- `done locally (2026-12-12)` Live and recovered patch Save and Cancel in the integrated Library.
- `done locally (2026-12-12)` Personal VM recovery dialog, matched-copy preservation and explicit boot after failure.
- `done locally (2026-12-12)` Retained commands with bounded output pages, reconnectable cursors and ownership checks for CLI, MCP and Deep Agents.

- `done (2026-12-12)` Personal app preview, portable setup files, customer-run health checks, bundled skill and English workspace roadmap. See [the guide](docs/PERSONAL-WORKSPACES.md).

Status: `todo`, `in progress (date)`, `blocked (why)`, `done (date)`.

### Library and workspaces
- `done (2026-12-16, dev.54)` **Integration policy** ([doc](docs/INTEGRATION-POLICY.md)): per-VM and per-workspace settings for clipboard and file drag (per direction), keyboard language, SSH entry points, limited egress and OAuth accounts in the Library (Sharing), CLI (`deskvm policy`), API and MCP (`vm_policy`, `request_policy_change`, `policy_request_status`). Agents ask with a reason; the owner answers in DeskVM's request panel (a Mac notification once builds are properly signed). Left: a template VM run of limited egress with a real Allow (POL-02), clicking Allow/Deny (POL-03).
- `done (2026-12-16, dev.54)` **Keyboard language sync** (`src/keyboard_language.rs`): the guest layout follows the Mac input source over SSH. Left: typing check on a template VM in both modes (KBD-01).
- `blocked (2026-12-16: rebase onto OPS-07)` **File drag both ways**: built on branch `file-drag` (bd4d8a0) with its own guest-helper delivery and protocol ids 15/16, which collide with dev.51's WindowDecor/WindowDrag. Move it onto the bundled Debian agent (`DESKVM_DEBIAN_AGENT`) with new ids, then verify on a VM. The `file_drag` setting already exists; the Library shows it disabled.
- `done (2026-12-16, dev.54)` **OAuth accounts** (owner request): attach accounts once (Keychain), list allowed providers per VM or workspace, deskvm-net adds the token for the provider's API hosts; the token never enters the VM. Left: the owner registers provider apps (redirect `http://127.0.0.1:47823/callback`); delivery into a guest not yet run (OAUTH-01).
- `done locally (2026-12-12)` Portable DeskVM skill, CLI installation, and public project introduction. Verify the public install after the merge.
- `done locally (2026-12-11)` Direct workspace switching and handoff-first detail in the main Library.
- `done locally (2026-12-11)` Attributed task reports, freshness, owner review notices and native attention inbox.
- `done locally (2026-12-11)` **Integrated workspaces**: attention-first list, per-run details, separate connection setup and history, scoped deep links and personal VM navigation.

### Private networks (`net/`)
- `done (2026-12-10)` **Packaged networking defaults and NAT migration**: start new VMs with
  Cloudflare WARP via the bundled helper and offer migration from macOS NAT in the Network tab.
- `done (2026-12-08)` **deskvm-net**: Go helper replacing gvproxy; Tailscale (tsnet:
  outbound via `Dial`, inbound on any port via the fallback TCP handler, MagicDNS), NetBird
  (embed client: setup key, `ListenTCP` per guest port), WireGuard (wg-quick `.conf`, any
  provider, e.g. Surfshark, Mullvad, Proton; DNS through the tunnel).
- `done (2026-12-08)` deskvm side: `vm.conf` keys `overlay`, `overlay_url`; Network tab section
  (Join, Server, Key, WireGuard .conf…, Sign in…, Copy address, live status); Overview line;
  CLI `deskvm network NAME [off|tailscale|netbird|wireguard] [--url U] [--key K] [--conf FILE]`.
- `todo` Verify WARP+ with a real key and a Cloudflare One team.
- `todo` Verify end to end with real accounts: Tailscale sign-in (got the login URL, not signed
  in), a real WireGuard provider `.conf` (Surfshark). Needs the owner.
- `done (2026-12-09)` **Trusted certificates (all VMs)** (`src/certs.rs`): `.crt/.pem/.cer` (PEM
  bundle split per cert, DER converted with `/usr/bin/openssl`) kept in `<root>/certs/NAME.crt`;
  Network tab "Trusted certificates (all VMs)" (Add certificate…, Remove) and CLI
  `deskvm certs | cert add FILE | cert remove NAME`. The SSH monitor installs the set in each
  running guest, keyed by a hash in `/etc/deskvm/certs/.hash`: system store
  (`update-ca-certificates` or `update-ca-trust`) and Firefox policy
  `/etc/firefox/policies/policies.json` `Certificates.Install` (other entries kept). Verified in
  fed: a test CA → `curl https://localhost:8443` (openssl s_server, cert signed by it) = 200, policy
  written; removing it cleans the anchors and the policy. Not verified: Ubuntu, Firefox UI.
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
### Engines
- `done (2026-12-11)` **Omarchy Desktop pilot**: download the pinned ARM64 factory,
  provision the guest automatically, and open the Hyprland desktop in Apple Virtualization.
- `done (2026-12-15)` **GPU for Linux guests, VirGL**: Debian VMs can draw with the Mac GPU
  (`gpu` setting in Hardware, CLI, API). VirGL on Apple OpenGL 4.1, not ANGLE. See `docs/GPU.md`
  "What was built" and WORK.md GPU-01..03. `todo`: Venus (Vulkan), blob resources, cursor plane,
  suspend with GPU state, Omarchy.

### App
- `done locally (2026-12-12)` **Interrupt recovery during the APFS clone.** Verified the termination request between the new file metadata timestamp and directory write event, then confirmed restart cleanup, original disk preservation and a byte-exact retry.
- `done locally (2026-12-12)` **Reusable project templates and profiles**. Native save and reuse, named profile limits, reviewed pairings, fork and reconnect passed with isolated guests. See `docs/WORKSPACE-TEMPLATES.md`.
- `in progress (2026-12-11)` **Recover saved files from Interrupted workspaces**: local implementation and bounded verification complete: clean boot then USB hotplug of a strict CoW clone, Ready-disk receipts, owner-only patch export, retirement guards and preparation watchdog. Original hashes, unknown outcomes, repeated Resume source, rejection paths and access-ending races verified. Native Recover/Save, actual incomplete restore, FAT rejection and mount failure passed. The clone restart states were reconstructed; see docs/WORKSPACE-FILE-RECOVERY.md.
- `done (2026-12-11)` **Bounded guest-root network/file evidence**: unrestricted root probes pass for ordinary Offline, prepared Offline and narrow approved HTTPS. The identical static routes first reach real Mac loopback-alias/LAN TCP and acknowledged UDP canaries in a connected fixture VM. Workspace roots cannot; grants reject forged/wrong-host/sibling tickets while an independent approved request succeeds. Proxy truncation/unavailability fail closed. Host paths/environment/shared devices remain absent. The fixture propagates setup/proxy errors and confirms retirement. Clipboard/export/stale-control and the native walkthrough remain separate acceptance work. See `docs/WORKSPACE-ROOT-BOUNDARY.md`.
- `done (2026-12-11)` **Bounded direct Linux boot experiment**: a separate prototype using the same prepared disk/kernel/initrd completed 122 launches with single p50/p95 1.47/1.65 s and both-copy p50/p95 1.62/1.69 s, versus prepared EFI 1.97/2.05 s and 2.05/2.12 s. Repeated relocated same-VM restore, old EFI saves and narrow security probes passed. Trusted fixture parsing is not production provenance; no product binary changed. See `docs/DIRECT-BOOT-EXPERIMENT.md`.
- `in progress (2026-12-11)` **Phase 3 acceptance and completion gaps**: managed Firefox clipboard, export and stale-control checks passed locally on 2026-12-12. Complete the physical native pairing/handoff/export walkthrough. Interrupted-workspace file recovery passed the real APFS termination test. Templates and profile limits passed locally. Run and help deadlines and bounded extension passed locally. Preserve original scope; see `docs/PHASE-3-COMPLETION.md`.
- `optional experiment` **Further startup acceleration**: the production prepared command OS remains opt-in at 1.99 s single / 2.02 s both-copy median in its verified comparison. The direct-boot prototype is recorded separately. One-second commands, two-second Firefox and independent memory forks remain aspirational or inconclusive, not Stage 1/2 exit conditions. Any production direct-boot integration needs its own provenance and compatibility gates.
- `done (2026-12-11)` **Prepared-image boot delay and generated SSH correction**: a bounded mount-event burst removes the verified PID1 wait without bypassing security ordering. The SSH generator and generated sockets are masked for new clones. Runtime boot/reload checks, nine cache faults, old-build upgrade, personal/browser/workspace/MCP regressions and 59 Rust tests passed. Existing parked configuration is preserved. See `docs/PREPARED-BOOT.md`.
- `done (2026-12-11)` **Opt-in prepared command OS**: sanitized pinned-image construction under ordinary capacity, nonce-bound clean shutdown, atomic bounded cache publication, independent clones and strict per-launch policy/import readiness. Cache corruption, concurrent and interrupted construction, expiry, read-only policy and cache-independent Park/Resume passed. Personal suspend/resume and ordinary Firefox handoff remain intact. See `docs/PREPARED-COMMAND-OS.md`; default behavior is unchanged.
- `done (2026-12-11)` **Reproducible retained-workspace startup profiling**: opt-in private host timing, explicit fresh/restore stages, useful-command and confirmed Firefox-click endpoints, input hashes, first/subsequent separation and complete failure reporting. Five launches per kind passed; controlled quit/crash cleanup faults and personal/workspace resume regressions passed. See `docs/STARTUP-PROFILING.md`; no accelerated boot path is included.
- `done (2026-12-11)` **Resumable workspace parking (offline local preview)**: durable Park/Resume, generation consumption at Ready, bound immutable saves, private restore attempts, fresh FIFO admission, preserved deadlines/questions, storage reservations and guarded durable deletion. Native Activity, API, MCP and Deep Agents journeys passed. 59 Rust tests and 16 regression groups passed, including pre/post-Ready crashes, stopped survivors, cancellation, corrupt saves, partial cleanup across restart and personal suspend/resume. Independent memory forks, faster startup and additional profiles remain separate work. See `docs/WORKSPACE-PARKING.md`.
- `done (2026-12-11)` **Keep reviewed results for consecutive comparison**: exact displayed captures commit atomically with session retirement before VM cleanup. Owner-only results have separate retention/deletion and replay tombstones; one-slot A→B native compare/export, cleanup failure/restart, quota rollback, expiry and competing actions verified. Resumable offline parking is implemented separately; automatic harness retention remains open.
- `done (2026-12-11)` **Native human project copies and explicit harness adoption**: create one/two private copies from approved files and policy, then offer current state to one exact connection/project/chat. Increasing guest fences precede the durable agent grant. Native policy/deadline previews, two chats, held input, retries, restart and competing owner actions passed real-VM tests. Physical Mac input remains an unlocked-host acceptance check.
- `done (2026-12-11)` **Queue workspaces under a shared VM/RAM budget**: retained requests wait under the same reservations as disposable calls. Native limits and cancellation, RAM bounds, durable queued IDs/deadlines, FIFO priority, revocation, worker failures and broker restart verified. Personal VMs remain outside this per-library pool. Completing a command does not release a retained VM; single-slot comparison uses separately finalized owner reviews; resumable offline parking is implemented separately.
- `done (2026-12-11)` **Compare workspace copies in Activity**: compare compatible human-controlled copies, inspect separate patches and prior harness outcomes, preserve successful captures and reject stale results. Native dialogs, capture races and owner-API export passed; save-chooser acceptance/cancellation remains an unlocked-host check. Native creation/adoption and shared resource queues are implemented separately; durable owner reviews now support consecutive comparison; resumable offline parking is implemented separately.
- `done (2026-12-11)` **Connect a harness from Activity**: native Git-root and file review, policy limits, private key creation, chat-bound adapter settings, connection recovery and scoped revocation. The native fixture exercised real MCP and Deep Agents defaults under short limits. Actual chooser navigation remains an acceptance check.
- `done (2026-12-11)` **MCP upload cancellation during takeover**: real MCP cancellation stops a delayed chunk; the native broker rejects delayed cleanup after human takeover, preserves human edits, and still rejects the obsolete lease after handback. A fresh upload and VM teardown succeed.
- `done (2026-12-12)` **Craterline player experience from first launch through rematch**.
- `done (2026-12-12)` Personal Mac launchers, Dock and Command-Tab integration. See [Mac apps](docs/MAC-APPS.md).
- `done (2026-12-11)` **Debian Apps Mode lock recovery**: prevent automatic idle
  locking in Apps Mode and reveal the desktop if a lock needs to be cleared.
- `done (2026-12-11)` **Konsole in the default Plasma panel**.
- `done (2026-12-11)` **Remove the broken default Discover launcher on minimal Plasma**.
- `done (2026-12-11)` **Overview fits the library window without scrolling**.
- `done (2026-12-11)` **Sharp mode on the lightweight Debian desktop**.
- `done (2026-12-11)` **Debian lightweight default desktop, Quick Launch resources and terminal locale**.
- `done (2026-12-11)` **Chrome encrypted profile**: automatically unlock a private
  Chrome keyring and preserve the guest's standard Chrome profile.
- `done (2026-12-11)` **Craterline online CPU opponents and drop-in play**.
- `done (2026-12-11)` **Craterline Retina presentation**: use a high-DPI Cocoa renderer
  with nearest-neighbor sampling for the native macOS window. Map input through the
  pixel viewport and preserve the game's logical geometry.
- `done (2026-12-11)` **Google Chrome Quick Launch**: install official Chrome Stable for
  ARM64 in the Debian guest on first selection and reuse it on subsequent opens.
- `done (2026-12-11)` **Craterline tank destruction**: three distinct animated blast
  patterns with earth, metal, sparks, and smoke. Online results show missing wreck effects
  once even when the local replay misses an elimination.
- `done (2026-12-10)` **Missing macOS menu bar icon in Dev 10**: port the compact
  post-launch status item and the bundle identifier verified in Dev 11. Dev 12
  includes these fixes and the production multiplayer relay. See Progress.
- `done (2026-12-10)` **Debian Quick Launch installs apps on demand**:
  boot the 408 MB base, open Terminal over SSH, and install the selected graphical app
  in the same guest. KDE Plasma requires its own install action.
- `in progress (2026-12-11)` **Agent sandboxes** (owner asked to develop it): fork from saved
  memory, Sandbox switch (Mac localhost, two-way clipboard, read-write shares), vsock exec/files
  API + MCP server, `deskvm agent`, domain allowlist, secrets via the network layer. Plan and
  order in ROADMAP.md "Phase 3". The first local harness can run a command in a disposable offline VM. Retained sessions now support pairing, Activity and fenced command handoff. Reviewed project baselines, independent copies and patch export verified. Activity authorizes one named HTTPS read. The managed Firefox bridge and authenticated broker now preserve one window across handoffs. Native Activity rendering and two runs in one chat have been exercised. The prepared v2 runtime passed 20 single and 20 paired first-click trials. Disposable calls now have independent caller and invocation identities in Activity. Native chat-to-run links and current-access checks passed. Native Activity controls and synthetic AppKit events passed, including queue recovery and closed-viewer cleanup. Retained MCP now uses the same broker, including cancellation and decision-version validation. Physical input and live shortcut focus remain open.
- `done (2026-12-10)` **Status menu = programs + per-VM Controls; Debian downloaded on first
  Quick Launch**: the "VM Controls…" popover duplicated the menu, so it is gone (see the log).
- `done (2026-12-10)` **Craterline combat feedback**: keep weapon briefings, shot results and
  floating damage numbers clear of tanks. Review six recent shots with F2 or Shot log.
- `done (2026-12-10)` **Craterline maps and arsenal**: three new fields, three weapons, six
  training courses, Sunburst effects, optional horizontal wrap and unlimited rounds.
- `done (2026-12-10)` **Direct menu bar Quick Launch**: put Debian programs in the
  native status menu and center the icons beside the card labels in VM Controls.
- `done (2026-12-10)` **Menu bar panel**: Quick Launch, VM list and controls, and
  installed applications from the macOS status item.
- `done (2026-12-10)` **DMG command-line installation**: install the Terminal
  command from the app and use an absolute command in the SSH copy field.
- `done (2026-12-10)` **Retina desktop startup**: match the initial virtual display
  to the Mac window and apply the correct KDE scale during login and window resizes.
- `done (2026-12-10)` **KDE Plasma for Debian Quick Apps**: offer an optional
  Plasma Wayland session on an existing Debian VM while keeping the template compact.
- `done (2026-12-10)` **Fast Apps Mode on Retina**: fill the Mac window with the
  1× guest frame. The user reported that Konsole covered only a quarter of the window.
- `done (2026-12-10)` **Firefox scroll performance comparison**: reproduced the Apps Mode
  slowdown in an isolated Debian VM. Fast display quality brought the two modes close
  at the same window size. Improving the Sharp capture path remains open.
- `done (2026-12-10)` **Craterline recording-based sound**: package stereo recordings for
  cannon fire, impacts, explosions, debris and the energy beam.
- `done (2026-12-10)` **Desktop guest audio and Craterline refresh**: route Linux
  playback to macOS, fix Start Battle during name entry, and refresh battlefield art.
- `done (2026-12-10)` **Craterline arsenal and ranges**: four new weapons, shared starting
  ammo, an in-battle weapon gallery, impact feedback, and three target courses.
- `done (2026-12-10)` **Craterline Quick Launch and sound**: open the game as a Mac
  window, keep the Teams layout fixed, and verify guest audio output.
- `done (2026-12-10)` **Debian desktop and Quick Launch**: dedicated Quick Launch submenu, one
  Open app list per VM, and a small desktop launcher for Show Desktop.
- `done (2026-12-09)` **Template disk cache**: prepare a reusable raw Debian base disk and use
  APFS copies for new VMs. Other templates can opt in without changing their guest setup.
- `done (2026-12-09)` **Debian 13 quick start**: a prebuilt lightweight Wayland session and direct
  Firefox and Terminal launch in Mac app windows.
- `done (2026-12-09)` **Craterline polish and practice**: fitted team options, live terrain preview,
  a practice range, faster background rendering and dirt settling.
- `done (2026-12-09)` **VM creation on stock macOS**: generate the guest's password hash in Rust
  and clear failed creation entries.
- `blocked (Apple signing credentials)` **Developer ID and notarization**: the `v0.1.1` release
  script is ready for a Developer ID Application identity and an Apple notary profile in Keychain.
  Publish after the signed DMG passes notarization and Gatekeeper checks.
- `done (2026-12-09)` **macOS DMG releases**: the Apple silicon app and `deskvm-net` ship in a
  drag-to-Applications DMG with a SHA-256 checksum. The first prerelease, `v0.1.0`, was built
  locally because the initial hosted macOS job stayed queued.
- `done (2026-12-09)` **deskvm.app** bundle: `./build.sh` also makes `target/release/deskvm.app`
  (Info.plist `io.github.sofmase.deskvm.identity-preview`, AppIcon.icns from `assets/icon.png`, deskvm-net inside,
  signed with the virtualization entitlement); `./install.sh` copies it to /Applications (else
  ~/Applications) and links `deskvm` into the first writable of /opt/homebrew/bin, /usr/local/bin,
  ~/.local/bin. deskvm-net is found next to the resolved executable (symlinks followed).
  `tools/restart.sh VM…` = build, shut the VMs down cleanly, quit, install, reopen the app and
  start them. Verified: bundle launched with `open -n --env DESKVM_ROOT=…`, control socket and
  `list`/`quit` work; installed to ~/Applications, `deskvm list` from PATH.
- `done (2026-12-09)` Menu-bar icon menu (also the **VMs** menu in the menu bar): every VM; stopped →
  Start; running → mode, Show window, Apps mode switch, Shut down, Open app ▸ (guest programs);
  Open deskvm…. Control command `menu` prints it as text (verified).
- `on hold` Templates gallery for additional distros. Debian 13 ships as a Quick Apps template.
- `done (2026-12-09)` **Export / import**: ⋯ → Export… (stopped VMs), New VM → Import…, CLI
  `deskvm export NAME FILE.deskvm` / `deskvm import FILE.deskvm [NAME]`. Apple Archive (`aa`,
  LZFSE) of disk, efi-vars, ssh key, machine-id and vm.conf with the private network cleared
  (keys/state stay behind). Import: new SSH port (and MAC/IP on NAT), new machine identity,
  missing shared folders dropped, new hostname if renamed, disk made sparse again with
  `F_PUNCHHOLE` (rewriting with seeks is not enough: APFS fills small gaps). Verified with fed:
  4.5 GB used → 2.7 GB file in 74 s; import 24 s, 4.3 GB on disk, boots and answers SSH.
- `done (2026-12-09)` **Start at login**: "Open deskvm at login" (menu-bar menu, CLI `deskvm login
  on|off`) writes `~/Library/LaunchAgents/io.github.sofmase.deskvm.plist` (`open -a deskvm.app`);
  per VM "Start when deskvm opens" (`autostart=1` in vm.conf, menu, CLI `deskvm autostart NAME
  on|off`) starts it when deskvm opens. Verified: CLI toggles vm.conf; menu shows ✓ states. Not
  verified: an actual login.
- `done (2026-12-09)` **Suspend/resume verified end to end** in fed (8 GB, Fedora 43): save
  ~4 s (1.1 GB state file), resume ~4 s, guest uptime continues (4543 → 4544 s), WARP
  reconnects, internet works, deskvm-coherence reconnects by itself ~10-20 s later (vsock resets
  on save/restore). Also across quitting deskvm: `tools/restart.sh` now suspends each VM
  (falls back to a clean shutdown) so a rebuild keeps the guest session. The 02:40 "Internal
  Virtualization error" was the old restart.sh killing the VM mid-pause, not a suspend bug.
- `done (2026-12-09)` **Full screen remembered** (verified with the hidden control command
  `fullscreen NAME [on|off]`): through Apps mode and back (leaving full screen for Apps mode is
  quiet; Desktop mode returns to it), through suspend/resume, and across stop/start in one run
  (`start()` reads the saved config, not the copy from when the window was made). Transitions
  are logged in deskvm.log ("full screen: …").
- `done (2026-12-09)` **Clipboard in Desktop mode**: deskvm-coherence carries it in both modes
  (neither side gates on the mode). Verified guest → Mac in Desktop mode with klipper over
  D-Bus and the hidden control command `clipcheck TOKEN` (answers only true/false). Mac → guest
  is not tested by tools (the security policy blocks pbcopy; do not work around it).

### Guest
- `done (2026-12-09)` **Sound on existing Ubuntu VMs**: repair the active guest's missing VirtIO
  audio module and include the kernel dependencies in the retryable installer.
- `done (2026-12-09)` **First install visible**: progress in the VM window's status bar ("Installing
  the desktop… 6 min (step: setting up packages, 812 of 1530, 58%)"), sidebar, header, Overview
  ("First setup" bar + last output line), `deskvm status`; overlay over the console with spinner
  and bar until the reboot (click hides it); "Desktop ready" after. One shared SSH connection.
- `done (2026-12-09)` **Failed install is safe and visible**: `deskvm-install-desktop` switches to
  NetworkManager / graphical / sddm only after the packages installed, writes a marker, and
  power_state reboots only on success. "Desktop install failed — see Logs" + Overview "Retry
  install" (control command `retry-install NAME`): reinstalls over SSH in a transient unit
  `deskvm-install-retry` and reboots when it worked.
- `done (2026-12-09)` **Ubuntu KDE on Plasma Wayland** (`Session=plasmawayland`,
  `plasma-workspace-wayland`, `kscreen`; `deskvm-display` shared with Fedora; no spice-vdagent;
  `/etc/deskvm-wayland`).
- `done (2026-12-09)` **No X11** (owner: "I don't want X11"): GNOME (the last X11 desktop:
  `WaylandEnable=false`, xrandr, spice-vdagent, X11 scale tweaks) is gone from create, the
  New VM popup and cloud-init; `--desktop` other than kde is refused. Every VM is KDE Plasma
  on Wayland (Ubuntu 24.04 or Fedora 43). Clipboard comes from the Apps-mode guest agent, not
  SPICE. The VZ SPICE agent port stays on the host side (removing a device breaks resuming
  saved VM state). Do not add X11 paths back.
- `done (2026-12-09)` **Apps mode: deskvm-coherence in every KDE VM**: `build.rs` embeds the
  crate source (`deskvm-coherence.tar.gz`, `COHERENCE_VERSION`); `ops::ensure_apps` (SSH
  monitor, once per VM per run) installs the distro's Rust and headers (Fedora `rust cargo gcc
  clang-devel pipewire-devel plasma-wayland-protocols pkgconf-pkg-config`; Ubuntu
  `rustc-1.97 cargo-1.97` with `RUSTC=rustc-1.97`, Rust ≥ 1.89 for the lockfile), builds in
  `~/.cache/deskvm-coherence` and runs `install.sh` (retires deskvm-apps); marker
  `/usr/local/lib/deskvm-coherence/.version`. Verified in fed (Fedora 43): first install ~12 min,
  service connects (screencast, fake input, ext data control), `mode fed apps` + `app fed
  konsole` gave a Mac window at 1822×1104 px with content, `mode fed desktop` removed it.
- `in progress (2026-12-09)` **deskvm-coherence**: Fedora 25/25 and Ubuntu 24.04 (Plasma 5.27)
  25/25 with the TCP fake host; end to end with the Mac side on both. Ubuntu fixes on branch
  `coherence-ubuntu` (see Progress log). Open: Cursor shapes; images on the clipboard; windows
  bigger than the guest screen (input can only reach what is on screen); hover over a window
  covered by the Plasma panel; on 5.27 every change costs a 1× stream render plus a 2×
  screenshot (KWin ~195% CPU while scrolling Firefox); Fedora not re-tested live after the
  5.27 changes (they are behind `k6 == false`, and `.desktop` gained one key).
- `done (2026-12-09)` **Craterline multiplayer** (decided with Udi 2026-12-09): play anyone who installed
  deskvm, on any network, no player is the server.
  - **Relay:** a Cloudflare Worker + one Durable Object per game (`relay/`, Workers Free,
    Udi's Cloudflare account). Players dial out over WebSocket
    (`wss://…/game/CODE`), so any NAT/firewall works. The relay only forwards messages, keeps
    no game state, caps message size and players per game, drops idle games.
  - **Lobby:** "Host online" shows a 6-letter code; "Join online" takes one. Seats sorted by
    player id. Relay URL baked into the game, overridable by `CRATERLINE_RELAY`.
  - **Sync:** the shooter decides. Whoever's turn it is simulates the shot locally and sends the
    result (terrain/craters, HP, positions, money, next turn); others replay the animation and
    snap to it. No determinism needed (physics uses a frame-dependent `dt`, app.py:179).
    Later: lockstep (send only weapon/angle/power) with a fixed step and per-turn state hash.
  - A player who drops is taken over by `ai.py`. Hot-seat and Tailscale direct play stay.
  - `done (2026-12-10)` production relay deployed at `craterline-relay.udirom.workers.dev` and
    configured as the game's default. `done (2026-12-09)` rejoin after
    a drop (auto-reconnect with the same id, snapshot from the leader at the next turn, "Rejoin
    <CODE>" from a saved seat; branch `craterline-rejoin`); `done (2026-12-09)` turn timer
    (20/45/90 s/off, computer shot on timeout, away after 2, shop limit; same branch);
    `todo` lockstep later.
- `done (2026-12-08)` **Fedora 43** (`distro=fedora`, New VM menu, `--distro fedora`):
  `cloud_init_fedora` (wheel group, dnf, NetworkManager, KDE Plasma on Wayland, sddm autologin,
  `deskvm-display` sets the scale and follows resizes with `kscreen-doctor`). Verified: user, SSH,
  network, disk growth, Plasma session, scale 2, resize follows the window, sound, Craterline.
- `todo` Clipboard Mac ↔ guest in Desktop mode too (the Apps-mode agent carries it in Apps
  mode). More distros: on hold, the owner decides.
- `done (2026-12-08)` Craterline, an original artillery game, installed in the ubuntu VM
  (KDE menu Games → Craterline, `craterline`). Source now in this repo (`games/craterline/`),
  installed in every VM by default; headless `--selftest` passes. Second pass: 13 cheats (backquote console or typed codes,
  cheated rounds flagged), Kite / Cinderflow / Blink Flare / Lodestone, teams, day-dusk-night and
  weather, options screen, Hall of Fame. Known small issues: turn banner over the moon,
  banner says the weather in moon mode.

## Progress log (newest first)

- 2026-12-23 · Claude · main · NET-07. The owner closed the lid and Chrome in the VM had no network after opening it again. The helper there predates NET-06 and kept its dead local socket; the VM's clock was also 14.5 h behind, because the guest's counter stands still while the Mac sleeps and nothing corrected it (only a resume from suspend did). `net/sleep.go` sees a sleep as wall time running ahead of the monotonic clock (`mach_absolute_time` and Rust's `Instant` stop in sleep), which needs no macOS notification and covers dark wakes. On it, WARP and plain WireGuard start a fresh flow at once and again every 6 s; WARP stays on the port that last answered for about 20 s, then rotates. The VM monitor sets each guest's clock over SSH, up to 20 tries. Not covered: a peer without an endpoint (it dials us), and Omarchy's clock. Tests simulate the sleep through the clock; no real lid close was tried.
- 2026-12-22 · Claude · main · REL-21, NET-06 (dev.57). The owner installed dev.56 and got "virglrenderer not found": it was packaged in a fresh worktree, where `target/gpu/lib` does not exist, and build.sh only prints a line and skips the renderer. `tools/package-dmg.sh` now stops when the library is missing (`DESKVM_ALLOW_NO_GPU=1` allows it elsewhere; GitHub Actions only warns) and checks the finished disk image. In a new worktree run `tools/gpu/build-deps.sh` or copy `target/gpu/lib` from a checkout that built it for the same `tools/gpu`. WARP: when no server port answered, the retry kept the same local socket, so a dead local path (a VPN change on the Mac) kept the VM offline for 75 minutes until a restart; every retry now takes a new local port and handshake (`freshFlow`).
- 2026-12-16 · Claude · main · UX-16. The owner saw the page jump when moving the pointer during a trackpad glide. Two causes, both in the helper's virtual touchpad (`guest/deskvm-coherence/src/trackpad.rs`). (1) Touching the Mac trackpad to move the pointer cuts the momentum mid-glide, and the fingers lifted 100 ms later; Chromium flings on from the last 3 scroll frames unless the stop comes more than 200 ms after its previous pointer frame (`kFlingStartTimeoutMs`), so SETTLE is now 250 ms. (2) Chromium's "previous pointer frame" includes motion (`last_pointer_frame_time_`), so the Mac's moving mouse made every lift look fast: while the fingers are down the guest pointer is now held (no motion, no restacking, except during a drag); after the lift, plus 50 ms when a move or click waited so the lift lands first (uinput and fake input reach KWin by different paths; with the move sent at the lift Chrome still flung in about half the runs), the main thread moves the pointer the usual way, restacking included, and a waiting click goes. Only moves of 2 points or more count (the Mac sends its position with every scroll event; a first version counted those, so every back-to-back flick waited up to 210 ms and then burst, and the owner felt it). When the fingers touch again after such a move and move, the old gesture ends (at once in the same Mac window, where the new scroll cancels Chromium's fling; in another window once its last motion is 210 ms old) and the new one starts once the pointer is placed, with its gain from the Mac window under the Mac pointer and what queued meanwhile played over four frames. Verified: 9 helper tests, three independent reviews (findings fixed: clicks, drags, restacking, new gestures elsewhere, resting fingers, stale replays); the owner's Debian VM through the host's test hooks, a 300-point swipe cut at speed with the pointer moving: Chrome 887 → 300 px in nine runs on three windows, Firefox 300; flicks unchanged; three back-to-back flicks 1,142 and 1,144 px for 1,146 points with no stall; a click mid-glide lands where it was made; back-to-back swipes in two windows scroll each its own amount, Chrome and Firefox either way; the page saw no pointer motion during the glide and the pointer land at the Mac's last position after it. Not verified: real fingers, a Magic Mouse.
- 2026-12-16 · Claude · main · DND-01, DND-02 (dev.55). File drag from branch `file-drag` (bd4d8a0) moved onto main: guest ids 18 DropResult and 19 DragOut after the title-bar messages, Apps mode protocol 4 with a caps word in Hello, host 114 to 116, and the helper delivered by the bundled Debian agent (OPS-07) instead of a per-VM SSH update. Review 1 found that Apps mode windows are normally shown by each Linux app's own Mac process (mac_apps), which had no drag at all; that process now takes drops and starts drags out, DeskVM sends it the helper's caps (host-only 0x7f10) and forwards its DropFiles, DragProbe and DragOutEnd only for its own windows and probes and only while the policy allows the direction, and routes the guest's DragOut back to it once. The policy is read again at every step (drop, before the copy in, before the drop, drag-out answer, each promised file). Reviews 2 to 4 led to DeskVM's own tar reader (GNU format with hard links sent as files; cut-off, sparse, hard-link and malformed pax archives refused; every folder counted) for copies out of the VM (plain files and folders only, absolute or ".." refuses the copy, 100,000 entries, 2 GB free kept, poll-based one-minute stall limit, staging folder and exclusive rename, nothing left on failure), matching size limits that never end a window's input, and serials consumed once. Gotchas: the `drop-files` UI test hook splits paths on spaces; a VM from the Debian base template keeps its running agent until the next session, so restart the user service (or log out) to get protocol 4; deleting a file a test process holds open hides its output (read it through /proc/PID/fd). Checked: 194 Rust tests, 9 guest helper tests, a scratch Debian template VM where a file with a Hebrew name and a folder dropped through foot's own Mac app process arrived as a real Wayland drop and `file_drag=from-vm` refused the drop before any copy. VM to Mac was not dragged live (needs real mouse input and a Linux file manager; the template has neither).
- 2026-12-16 · Claude · main · POL-01, POL-02, POL-03, KBD-01, OAUTH-01 (dev.54). Owner request: control every integration per VM and per workspace, let agents ask for more with a reason, approve as it happens, sync the keyboard language, drag files both ways, and serve OAuth accounts through the proxy. Built: one setting model (`src/integrations.rs`: clipboard and file_drag per direction, keyboard_language, ssh, egress open/limited with an allow list and egress_ask, oauth) in vm.conf and the manifest's `integrations`, where a setup only narrows the personal defaults; grants on top (`policy-grants`); requests with a required one-line reason, from the CLI (`deskvm policy`), the socket, API and MCP, never answerable by an agent (`src/policy.rs`); limited egress in deskvm-net (`net/egress.go`: DNS gate with NXDOMAIN + EDE 15, address gate, learned addresses, refusals log, `/egress.txt` long poll, `/egress/reload`), followed by the app so a refused name becomes the VM's own request; the request panel (`src/request_panel.rs`) because ad hoc builds get no notifications; the Library's Sharing pane with Revoke and Refused destinations; keyboard language over SSH (`src/keyboard_language.rs`); OAuth accounts in the Keychain served by deskvm-net (`net/oauth.go`, `src/oauth*.rs`). An independent review found 13 defects (two-step widening through an open VM's list, a setup turning clipboard on, guest-chosen `*.com` becoming a request, request flooding, index-based buttons, a self-deadlock in the OAuth monitor, Return approving the next request, and others), all fixed with tests. Five more independent reviews followed; each found further defects, all fixed or written in the doc as limits: a reload queued before a narrowing could put back the older egress policy (reloads now run one at a time from the saved settings); the Mac's LAN and VPN addresses were reachable through an allowed network (exact `host.deskvm.internal` needed, addresses read at each check, failing closed); test hooks could press Allow (now only with `DESKVM_UI_TEST=1`); a folder holding `~/vms` could be shared into a VM from the CLI, or smuggled in through a path with vm.conf's `;`/`|` delimiters; snapshot restore brought back old settings (now merged as text and renamed into place in one step); Desktop mode's clipboard ignored the setting (now it switches the running VM's SPICE agent connection); and the keyboard script wrote kxkbrc in place, never created a missing one, and raced KDE (now one atomic write, under a lock, only if the file is unchanged since read, checked on the owner's VM). File drag is held on branch `file-drag` until it moves onto OPS-07's bundled agent. Evidence: 185 Rust tests, Go race tests with an end-to-end egress test over a userspace guest, check_interfaces, live CLI/socket/MCP/panel checks in an isolated DESKVM_ROOT. Not done: any check on a template VM (the disk had under 6 GB free).
- 2026-12-16 · Claude · main · UX-15. The owner wanted trackpad scrolling at Mac speed and chose a per-app correction ("Per-app: Mac speed in both") over one speed for every app. With pixel-exact finger motion Chrome scrolled 12 times and Firefox 4 times as far as on the Mac: Chromium multiplies every Wayland axis value by 12 (its `WaylandUnscaledTouchpadScrolling` feature has no chrome://flags entry or config file, so a flag would miss Chrome started by session restore), and Gecko scrolls 4 pixels per touchpad pixel. The helper now divides each trackpad scroll by the engine gain of the window under the guest pointer (`trackpad::engine_gain`: `icudtl.dat` beside the executable, looked up inside the process's root so Flatpak apps count, is Chromium, 12; `libxul.so` is Gecko, 4; otherwise 1, and always 1 for Xwayland windows), cached per process until its last window closes, so every app on those engines is covered however it was started. Verified: 6 helper tests, an independent review (its fixes: Xwayland, Flatpak, pointer target, pid reuse); the owner's Debian VM through the host's scroll test hook: a 577-point flick scrolls 576 px in Chrome 159 and Firefox ESR 153, a 300-point swipe 300 px in Firefox, and after the fixes a 382-point flick 381 and 382 px. Not verified: real fingers, Electron and Flatpak apps, the speed of GTK and Qt apps.
- 2026-12-16 · Claude · main · UX-14, OPS-07. Mac trackpad scrolling in Apps mode reached apps as fake-input axis events with no source, which toolkits take for a wheel (Chrome multiplied each by 12 and animated it; a 928-point swipe scrolled 11,126 px). The helper now drives a uinput two-finger touchpad, "DeskVM Mac trackpad" (`guest/deskvm-coherence/src/trackpad.rs`): fingers land with a 1.6 mm prime in two frames so the first Mac event already scrolls, move by the point deltas (10.516 units per mm on the adaptive profile, pixel-exact at KDE's default speed), keep moving through the Mac's momentum and lift 100 ms after it ends, so apps add no glide of their own. The host sends the gesture phases with each scroll (`src/apps.rs`); wheels, scrolls with no phases and helpers without the device keep fake input. `install.sh` and the Debian template add a udev rule for `/dev/uinput` and a libinput quirk that turns touch-jump detection off for the device. OPS-07: Debian VMs kept the agent their template shipped. The release app now bundles a Debian 13 arm64 build (`DESKVM_DEBIAN_AGENT`, built by `tools/build-debian-agent.sh` in any Debian 13 VM with Debian's Rust 1.85; `build.rs` checks it matches the sources' version, `tools/coherence_version.py` computes the same hash) and `ensure_apps` installs it over SSH when the VM's marker differs, base-template VMs included (Quick Launch installs it before it starts the session; an agent already serving a base VM's session is left running). Verified: 143 Rust tests, 5 helper tests, libinput replay (47 of 47 points; a flick 1773.9 of 1773.8); the owner's Debian VM after a DeskVM restart: the app installed its agent 8 s after boot, KWin enabled the pad, and through the host's scroll test hook Firefox ESR 153 tracked every event and stopped with the Mac's glide, Chrome 159 the same with a 4% tail. Apps scale the pixel-exact values as on any Linux laptop: Firefox 4 CSS px per Mac point, Chrome 12 (Chromium multiplies every Wayland axis value by 12 unless its WaylandUnscaledTouchpadScrolling feature is on); the speed is KDE's per-device setting, which the helper leaves alone. Not verified: real fingers; a base-template VM and a fresh VM (the Mac had about 5 GB free); KWin reads the quirk at login, so a VM that gets the agent while running drops the first two events of each gesture until its next login.
- 2026-12-16 · Claude · main · UX-13. Apps mode drops the Mac title bar over an app that draws its own (Firefox, Chrome, GTK apps); the owner saw a resize pointer on Firefox's Mac bar and asked for the app's own bar to be the only one. Guest (`deskvm-coherence`): a normal window or dialog with no KWin frame around its client area gets flag bit 0 in WindowNew, and WindowDecor (15) when it changes (KWin leaves `noBorder` false for apps that asked for client-side decoration; on Wayland it marks a border the user or a rule removed, which gets no flag). KWin drops the decoration before it reports full screen or a borderless maximize, so the flag is held while the frame fills the screen or that maximize area (Konsole through KWin full screen and back sent no WindowDecor); KWin's interactive move of a top-level window (the app's bar was dragged) sends WindowDrag (16); a full maximize of such a window sends WindowZoom (17), at most once a second. Host (`src/apps.rs`): such a window keeps a titled style with a full-size, transparent, hidden title bar and no traffic lights (rounded corners, shadow, edge resizing, Dock minimize and full screen stay); clicks under the old bar reach the guest; WindowDrag turns the next drag event into `performWindowDragWithEvent:` and sends the guest the button release, which ends KWin's move; WindowZoom zooms. Presenter processes route the new types. Protocol: docs/SEAMLESS-APPS.md. Checked on the owner's Debian VM: Firefox, Chrome and a throwaway Firefox under another app id get the flag, Konsole does not; real-mouse drags of the Firefox and Chrome tab strips logged the Mac drag and moved the Mac windows, with no KWin move left open; a KWin maximize zoomed the Mac window to 1512×875 and the next one restored 1074×718. 141 release Rust tests, the guest helper's 3 tests. Not checked: the `drag` control hook only reaches main-process windows (Firefox and Chrome open in their app-shortcut presenters), so the drag was not replayed by script; KWin 5.27 (no zoom there); Firefox and Chrome through full screen and back. Debian VMs keep their template's helper: DeskVM does not update it there yet (OPS-07), so only VMs with an updated helper get the guest side.
- 2026-12-16 · Claude · main · NET-05. The VM's network on Cloudflare WARP stalled. Three causes, all in net/. (1) Packets too big for the Mac's VPN: WARP's 1280-byte MTU made 1340-byte UDP packets, but the Mac routes them through a corporate utun with MTU 1300, which drops them without a word, so every web response over ~1.2 KB waited 4.3 s (TLS to google.com 4.5 s, a 2 MB download 5.1 s). `routeMTU` (net/wireguard.go) now sizes the netstack MTU to the carrying interface's MTU minus 80 at start (1220 here), for WARP and plain WireGuard. After: the 1.3 KB response 4.30 → 0.11 s to first byte, google.com 4.9 → 0.9 s total, the 2 MB download 5.1 → 0.9 s. (2) One lost DNS packet cost the 2 s UDP timeout, and a dead resolver up to 5 s: `hedgedExchange` (net/cloudflare.go) asks both WARP resolvers 400 ms apart, then TCP; a truncated answer goes to TCP with the server that sent it; a SERVFAIL waits for the other server. (3) A WARP path that died was noticed only at key expiry (3 min) plus 12 s: `rotateEndpoints` now probes (both resolvers, root SOA) when traffic goes out and nothing returns for 6 s (`stalledAt`, which allows for unanswered keepalives so an idle tunnel is never probed); two lost probes give the device a new local port (`listen_port=0`) and a fresh session (`restartPeer`: the peer removed and added again, so it shakes hands at once; moving a live session to another flow often got no answer, likely a Cloudflare server without the session), after which the not-connected branch moves to other WARP ports every 12 s until a handshake lands; the saved endpoint is the device's own. Verified: net tests under -race (TestHedgedExchange, TestPathDead, TestStalled, TestFitMTU), two independent reviews, the owner's Debian VM (log: "utun9 carries 1300-byte packets; tunnel MTU 1220"). Live: before the fix a 15-minute watch saw no stall, and a stall at 00:23 lasted ~20 s (waiting for key expiry, up to 3 min in the worst case). On the final build a 10-minute watch (521 queries) saw one: 162.159.192.8:4500 stopped answering at ~01:15:41, the verdict came at 01:15:51, the fresh session on the same port got no answer in 12 s, and :2408 answered at once, so DNS was back by 01:16:07 (22 s). Ports die after minutes and stay dead to new flows while other ports work; the Mac's VPN (utun9) carries this traffic, so it may be what blocks them. Not done: start the fresh session on the next port at once (about 12 s faster); the MTU is fixed at start (a VPN connected later needs a VM restart). The guest's apps did not reopen after the restart; the VM is back in Apps mode.
- 2026-12-16 · Claude · main · PERF-03. Apps mode past 60 frames a second. The GPU device now offers `VIRTIO_GPU_F_EDID` and answers `GET_EDID` (`src/virgl.rs` `edid`): an EDID 1.4 block plus a DisplayID Type I timing at the display's size and the fastest Mac screen's refresh rate (`fastest_screen_hz` in `src/main.rs`, clamped 60–240). Without it the guest kernel offers only 60 Hz modes, and KWin caps its output, frame callbacks and window captures by that rate. Measured on the owner's Debian VM (120 Hz screen): the guest output is 3024×1606@120, es2gears streams 58 → 105–110/s, Chrome's rAF counts 140 and streams ~106/s, Firefox CSS animation and the owner's animated page 96–110/s. Firefox's requestAnimationFrame stays at 60: its page refresh driver runs on Firefox's 60 Hz global timer although the window's Wayland vsync gets ~142 callbacks/s (Firefox behaviour; `layout.frame_rate` lifts it, not set by DeskVM). Limits outside DeskVM, in docs/GPU.md: virtio-gpu fake vblanks make KWin run ~25% fast, and KWin's 8 ms capture throttle delivers ~110/s. Cost roughly doubles with the frames (DeskVM 31%, VZ 66% with one page animating). 141 release Rust tests. Not done: an independent review; a display resize with the EDID (Desktop mode, mode switches) was not tested; Desktop mode cost at 120 Hz not measured.
- 2026-12-15 · Claude · main · PERF-02, APP lock. Apps mode on the Mac GPU stops moving pixels. Protocol v3 (docs/SEAMLESS-APPS.md): `deskvm-coherence` asks KWin for DMA-BUF window buffers and sends each buffer's virtio-gpu resource id (GpuFrame) after its GPU writes finish; DeskVM copies the crop on the GPU into one of three IOSurfaces per window (`src/virgl.rs` `present_window`, skipping a surface the window server still shows) and answers GpuDone, when the guest returns the buffer to KWin. Windows of Mac app shortcuts get the IOSurface as a Mach port (`src/apps/mac_apps/mach.rs`: random bootstrap name passed to the presenters DeskVM starts, hello carrying the presenter's port, sends only to those process ids from the audit trailer), with the old pixel path as the fallback. A latency-critical activity while a VM runs (App Nap), user-interactive QoS for the GPU queue and window stream threads, device counters in `appstats`, and in Apps mode the hidden desktop's picture is no longer copied on every guest flush (it is copied once when Desktop mode comes back). An independent review found, all fixed before commit: agent workspaces refused a version 3 Hello (they now accept 2 or 3 and answer 2), GPU copies of Mac app windows and their menus were never freed on close, a timed-out Mach send leaked port rights, a late GpuDone could hand KWin the wrong buffer (GpuFrame and GpuDone now carry a serial), crop checks could overflow, a failed buffer lookup was cached, and GpuFrames are honoured only from the VM with the GPU device. Also fixed: `deskvm start` while the app was busy started a second GUI that deleted the live control socket and then quit, so the CLI saw every VM as stopped; the GUI now takes a lock (`~/vms/.deskvm.lock`), a second instance waits for the socket and forwards, and the control socket serves each client on its own thread. Measured on the owner's Debian VM, Firefox animation in a Mac app window: shown 31/s → 52–55/s, vsock pixels 493 MB/s → 0, DeskVM 69% → 15–22%, VZ 129% → 26–36%, guest helper 22% → 1%. Checked by eye from window captures: orientation, crop, resize, context menu transparency. Verified: 138 release Rust tests, guest helper builds (rustc 1.100 via rustup in the guest). Not done: the Debian template still has the v2 helper (existing and new Debian VMs keep sending pixels until it is rebuilt; the owner's VM has the new helper installed by hand); the rest of the gap to 60 frames is in the guest (KWin hands over 46–55 a second, fences wait ~1.6 ms on the GPU).
- 2026-12-15 · Claude · main · GPU-01..03, PERF-01. Debian VMs can draw with the Mac GPU: a macOS 27 custom virtio-gpu device (`src/gpu.rs`) runs guest OpenGL through virglrenderer on Apple OpenGL 4.1 (`src/virgl.rs`). KWin's scanout is copied into an IOSurface over the VZ view, which keeps input. The setting is in Hardware → Display → Graphics, `deskvm gpu NAME on|off`, `deskvm api gpu …` and a capabilities row; it changes while the VM is shut down, and such a VM shuts down instead of suspending. virglrenderer and libepoxy are built from pinned sources with a macOS GLSL patch (`tools/gpu/build-deps.sh`) and bundled by `build.sh`. Guest: `deskvm-session-loop` selects the card; a greetd drop-in makes the desktop login a `wayland` session (fixes a boot race where logind elected deskvm's SSH login as the display session and KWin could not start). Fixed on the way: device calls off its queue (crash on Apps mode), backing freed before detach (crash), a reset losing the GL share group (black desktop after a guest reboot), the scanout upside down. Measured on the owner's Debian VM (authorized), M4 Pro: KWin 116% → 16–19% of a core with an animated window in Desktop mode, 82% → 13.5% streaming it in Apps mode; idle unchanged. PERF-01: shrinking the hidden desktop or DPMS did not lower llvmpipe's cost; the stream-rate cap was dropped unmeasured. An independent review found, and this fixes: queued device callbacks after a restart, toggling while running (a later suspend could not resume), the first-boot restart guard, a failed surface resize, and dependency staging. 138 release Rust tests, interface checks, cold boot, guest reboot, first boot after the loop update, Apps ↔ Desktop resize. Not verified: input and the live overlay by eye (no screen capture here), other Macs, a fresh VM from the template.
- 2026-12-15 · Claude · main · GPU-03 follow-up. The owner saw grey blotches and flicker on the KDE panel with the Mac GPU; they went away with blur and contrast unloaded. Cause: on macOS a GL context's commands are not visible to the rest of its share group until it flushes, and CGLSetCurrentContext does not flush (Linux drivers do on a switch), so virglrenderer's context switches read textures before the writes landed. `switch_context` in `src/virgl.rs` now flushes the outgoing context on every switch. Guest repro (GBM scanout buffer → glBlitFramebuffer into an RGBA8 texture, the copy KWin's blur does): every off-position copy failed before, 0 failures in 80 runs after; a GPU frame dump with blur on and the panel repainted shows an even panel. 138 release Rust tests.
- 2026-12-15 · Claude · main · MAINT-02. Removed NetBird at the owner's request: the `netbird` network mode, its setup-key UI and CLI choice, the per-port `POST /ports` API and `GuestPorts`, the STUN transport adapter and NetBird's module replacements (WireGuard now builds on upstream wireguard-go). A saved `overlay=netbird` starts with no private network. Verified: `go mod tidy`, `go vet`, `go test -race`, `cargo test` (138), `tools/check_net_build.py` through `build.sh`. Not verified: a WireGuard handshake against a real server on the upstream library.
- 2026-12-15 · Claude · main · GPU-04, APPS cursor. Firefox drew a transparent, stale toolbar on the Mac GPU. Cause: the guest only got OpenGL 2.1 and GLES 3.0 from virgl, so WebRender ran on a reduced path, and several Apple OpenGL 4.1 gaps broke its shaders. `tools/gpu/virglrenderer-macos.patch` is now deskvm's own set of changes against upstream virglrenderer (its header lists them): GLSL versions and directives macOS's core-profile compiler accepts; integer vertex inputs recorded on hosts without ARB_vertex_attrib_binding and declared as integers on Apple GL, with the bit-conversion builtins they need; multisample probing, sample-count queries and allocation without ARB_texture_storage_multisample; GL_POINT_SIZE_RANGE in core profiles (GL_ALIASED_POINT_SIZE_RANGE left a GL error that failed the 4-sample probe and capped the guest at 2 samples, below GL 3.0); CLEAR_TEXTURE refused when the host lacks it instead of aborting the process. The guest now gets OpenGL 4.1 core and compatibility with real 4x multisampling. Host probes found no need for other suspected workarounds (glCopyBufferSubData copies correctly, texture units above 64 sample correctly, depth-only framebuffers are complete). `src/virgl.rs`: each `with()` now flushes and leaves no context current, and destroying a context unsets it when it is current on the thread; the device queue moves between worker threads, and a context destroyed on one stayed current on another, where the next switch flushed it (crash seen once during these tests). Apps mode: the window forwards mouse moves over its title bar to the view; they reached the guest as a pointer just above the window, where KWin shows a resize cursor, which we then put over the Mac title bar. `mouseMoved` now ignores points outside the content. Verified on the owner's Debian VM: Firefox with default settings reports WebRender (not Software) on `virgl (Apple M4 Pro)` and draws its toolbar; guest checks for integer vertex input, 4x MSAA resolve, and instanced draws with a uniform block pass; the panel blur copy test passes 40/40; 138 release Rust tests, interface checks. Not verified: the title-bar cursor by hand (needs the owner's mouse in Apps mode). An independent review then found four issues in the patch, all fixed: GLES hosts keep the aliased point-size query, the GLSL version is raised after every requirement is known (also for the passthrough tessellation shader), constant integer vertex inputs use the integer entry points, and image views are made only for immutable textures.

- 2026-12-13 · Codex · main · MAINT-02 / REL-12 · b2d0417. Updated the helper to upstream STUN 3.1.7 with a version-specific transport adapter for NetBird 0.85.1. Check the adapter README when upgrading either upstream. The build checks the actual helper and its imports before bundling. Old helper and unexpected import fixtures rejected. Module verification, tidy diff, Go tests with and without race detection, vet, signed local build, interface checks and isolated template journeys passed, including a scoped request and replay. No live overlay or customer services. This changes dependency selection and packaging only. The network control, CLI, owner API, MCP, skill and both plugin contracts are unchanged. Verify the release through the board receipt.

- 2026-12-13 · Codex · 5ea3e4a · One local manifest per workspace. Visual, Code, instance values, owner CLI/API and owner-confirmed native MCP read/save target the same revision. Both skill copies and host hooks updated. Project-only Python clients stay redacted to preserve their scoped access. Legacy profile commands are adapters. Older resolved records cannot restore discarded inputs. Development builds passed interface checks, 131 Rust tests, AppKit edits through all three starters, canceled vault chooser, stale save rejection, stable app IDs, actual Light and standard guests with immutable read grants after edits, older profiles, workspace storage, clean forks, native pairing, Deep Agents, scoped MCP and both Direct and Brokered synthetic Yarn installs. Agent manifest consent was exercised with simulated decisions. No physical human decision, live accounts or production secrets. Recheck the exact clean package and release assets under REL-11.

- 2026-12-13 · Codex · 97db2e0 · Packaged build passed isolated manifest, navigation, handoff, agent skill, plugin and both Yarn delivery checks. Final publication preflight found one extra newline in the new test file. Trimming it changes no product source. Repackage for the exact release SHA.

- 2026-12-13 · Codex · a0f63a8 · Typed template + instance values, native review and JSON, command settings and vault provider pin. Isolated tests on the development builds passed 130 Rust tests, real Light and standard VM command environments, saved project reuse, provider filtering canceled before sign-in, read-only files, owner API, project-scoped discovery, native pairing, templates and Deep Agents. No production account, external provider sign-in or real person decision. Manifest show reconstructs reviewed settings. Keep the source for reuse. The owner applies a new agent version before granting separately. See docs/WORKSPACE-MANIFEST.md. REL-10 needs the final packaged checks and remote receipt.
- 2026-12-13 · Codex · ed27a99 · dev.44 verified at the same main and tag. Downloaded, compared and checked both archives, both hashes and embedded plugin skill.

- 2026-12-13 · Codex · 5ca2dfa · Prepared app starts, clean-base receipts and private disk usage under Advanced. Isolated dev build, 126 Rust tests, native Library, APFS desktop and Firefox forks, explicit clone, owner API and warm launch passed. One local trial took 51 ms to create the second copy, 8.1 s to a cold Firefox surface and 1.6 s after 6.2 s preparation. No live logins or shared memory. Old disks can share the definition without a known origin. REL-09 requires final packaged checks and download receipt. Template and instance values tracked under DEF-01 through DEF-03.

- **2026-12-13 · dev.43 verification on 7dbcf7e**. Replaced an obsolete prompt title in the native test with checks for both starter tasks. Verified opening secret and network setup directly from the basic form and cancelling with the selected files intact and no grant. The full isolated native suite passed, including the Light browser, client reconnect and selective revocation. Refreshed the README with the synthetic accounts journey. HAND-02 keeps trusted external sign-in separate from the local handoff.

- **2026-12-13 · 70b9d5e · dev.43 candidate**. Reusable workspace definitions, independent instances, a compact Library, named chat setup, explicitly granted workspace access and browser handoff. Updated both skills, client guidance, interfaces, onboarding and the local roadmap. Preserve Quick Launch and Advanced.
  - Isolated checks included 126 release Rust tests, native navigation, prepared app forks, chat reuse and a managed Firefox invoice task with simulated human input, refusal during human control, same-boot return and report completion. A synthetic vault and registry exercised the approved chat binding, Yarn installation and revocation. Offline provider tests covered the optional Bitwarden password flow.
  - The managed preview opens local pages. No external login, live vault, paid inference or physical user walkthrough was verified. See WORK.md for remaining reviews and the release receipt.

- **2026-12-12 · dev.42 candidate · ebd4c29 and 2dd7609**. UX-10 and BOOT-01. Stable selection background, reusable clean desktop and offline Firefox preparation on APFS. Personal apps and Quick Launch share verified publication and clone primitives with Light while preserving separate disks, runtime, identity and authority. The internal worker selects a fixed recipe only. Public CLI, owner API, MCP, hook and mod actions are unchanged. Both host plugins use the updated skill.
  - Verified isolated AppKit navigation at both sizes, both keyboard shortcuts, the two-tier offline cold build, overlapping cold requests, independent writes and refusal after corruption. A warm create including shortcut took 66 ms in one run. Two dedicated Firefox windows appeared about 8–10 s after opening on this Mac. A terminal and general Quick Launch Firefox opened too. 123 release Rust tests and interface validation passed. No production login, existing user VMs or physical walkthrough. Follow up on NET-04 and VAULT-02.

- **2026-12-12 · dev.41 test follow-up on d3928b6**. The last paired-client check expected obsolete Activity copy in the external connection dialog. Match Agent projects in the assertion and navigation test report, then repeat the native flow including same-name revocation on the release candidate. Product and plugin sources are unchanged.

- **2026-12-12 · fb37a52 · dev.41 candidate**. UX-08/09. The Library starts with browser, terminal or coding tasks. Returning users see one list, explicit review, project pairing, app and task vault paths, and separate setup management. Quick Launch, VM settings and owner decisions remain available. Updated docs, capability routes, skill, plugin mirror and mod wording. CLI, MCP and owner permissions are unchanged.
  - Local evidence includes 123 release Rust tests, both plugin hosts, installer repeat checks, interface inventory, native project review and isolated AppKit navigation. Private test windows covered 920 × 560 and 1120 × 720, keyboard switching, invalid site retry, cancellation and the vault route with synthetic data. No owner VM or account used.
  - See WORK.md for the release receipt and remaining human walkthroughs, live vault checks and organizational work.

- **2026-12-12 · a5f977e · dev.40 candidate**. NET-02/03, AUD-01, SET-01 and OPS-05. Added a per-command placeholder endpoint, per-read approval and TLS authentication inside the vault VM. Owners can review activity and draft, export and compare setup versions. Updated the native screens, CLI, owner API, scoped paired guidance, skills, Claude mod, Codex hook and docs. Agent access stays on profile and ordinary execution. No owner authority added to MCP.
  - Verified build and signature, 122 release Rust tests including concurrent receipt probes, Go checks, 51 interface rows, both plugin hosts, issuer, broker, vault, service and board tests. Isolated native pairing and two-VM synthetic integration verified dynamic Yarn metadata and archive, three header methods, refusal, transfer, history, reconnect boundaries, portable settings and stale pins. No production targets. A transient stale activation assertion prompted the lock change. Four consecutive suites passed afterward.
  - Evidence remaining under UX-02/04, HAND-01, VAULT-01 and SEC-01 requires people, provider test accounts or organizational decisions. ORG-01/02 stay deferred. Verify release files using the REL-05 receipt in WORK.md.

- 2026-12-12 · Codex · `6479a99` · MAINT-01. Rebuilt the macOS ARM64 helper with updated Go modules. Checked module selection, build and Go tests. No live overlay session. No interface change.
- 2026-12-12 · Codex · `0b5e02e` on `4c0e31c` · OPS-02/03/04, DIR-04/06/07. Local Direct uses a dedicated vault guest and a single live controller. Added owner setup, command review, disconnect, optional guest references and paired status. Updated both skill copies, plugin guidance, interfaces and docs. Checked 119 Rust tests, native pairing, both plugin hosts, synthetic guest issuer and personal terminal, two Debian guests and paired MCP Yarn with an authenticated local registry fixture. No live provider, manual handback or production assurance. Release under standing owner authorization.

- 2026-12-12 · Codex · `326118c` · DIR-05. The native Direct form supports a file path variable and guest executable digests without editing JSON. Final review shows workspace-wide executable pins, including those from Direct. Reuses the existing CLI, owner API, policy validation and MCP execution. Updated the interface catalog, docs, mirrored skills and the fixed notice shared by the Codex hook and Claude mod. Signed AppKit tests covered temporary file and variable modes, switching back, invalid path variable, bad digest, review and cancellation with no grant. Captured synthetic forms in an isolated copy. The real binary imports used CLI, not the physical Mac file picker. 117 Rust, Go, 32 service, 18 vault, 4 board and 10 plugin checks with hosts passed.
- 2026-12-12 · Codex · `15aa462` on `ce53f75` · OPS-01. Added `tools/test_development_direct.py`, combining two Git roots, a frozen lockfile, real Yarn Classic and Node in Debian, edits through paired MCP, ordinary tests and a second API requiring a separate owner decision. Verified no second credential fetch on denial or replay, source files unchanged and session removal. Python 3.13 rejected the first synthetic certificate. Added issuer and key-usage extensions to the fixture and kept TLS verification enabled. No production identity, provider vault, paid inference, manual handoff or system installation. Local operator setup remains OPS-02.

- 2026-12-12 · Codex · `ed5194a` on `cf99d49` · UX-05/06/07. One Library destination and one creation flow. Activity is inside Workspaces, with Connections under Setup. Scoped links hide owner navigation. View uses current session and run IDs and leaves control unchanged. The owner-facing index does not expand agent discovery. Updated the interface matrix, both skills, Claude mod and Codex hook. Verified with the signed build, 116 Rust tests, Go, 32 service checks, 18 synthetic vault checks, 47 interface entries, 10 plugin checks with both hosts, native navigation with two guests and VM settings tests. In a scratch AppKit copy checked 920×560 and 1120×720, keyboard navigation and scoped guards, direct project cancellation and first launch. No live credentials, person-to-person handoff, production deployment or host app installation. See UX-02/04, HAND-01 and VAULT-01.
- 2026-12-12 · Codex · `87c2ed0` · PM-02. Kept the source ledger immutable after tagging, added the Open filter and opt-in `--published` verifier. Four board tests cover missing, duplicate, wrong or unverified items and an isolated browser checked filtering, keyboard, search and widths from 320 to 1280. REL-02 is reconciled only after comparing downloaded assets. No additional app or harness interface for the engineering board.

- 2026-12-12 · Codex · `3c706de` on `abbbf0e` · dev.36. Added the [request ledger](WORK.md), validator, offline dashboard, compact workspace table and creation flow. Direct gives a trusted command an actual credential in the guest. The operator service explicitly opts in. Standard paired commands support env or file, per-launch approval, pinned executables and optional CONNECT destinations. Dedicated terminal delivery remains interactive. NET-01 is a design only. Updated the owner form, capabilities, both skill copies, shared hook, Claude mod behavior and documentation. Existing Quick Launch and advanced VM controls passed. Private AppKit views covered empty and populated screens. Verified native Add Direct and cancel, isolated real Debian Node and Yarn Classic through MCP with a synthetic TLS service, env delivery, cleanup, refusal, cancellation and replay. Also passed 116 release Rust tests, Go, 32 service tests, 18 vault tests, 10 plugin tests including both host installs, 3 ledger tests, 46 interface rows, native pairing, Light Firefox, Deep Agents and existing network regressions. Physical UI, real vaults, external identity and production assurance remain open. See the release record for packaging and download verification.

- 2026-12-12 · Codex · `2c3fe57` · Tool access on `11d310d`. Pinned Linux executables, profile-scoped loopback URLs, optional exact JSON links, automatic or per-read approval, owner Run command and paired MCP. Updated CLI/API, native review, both plugin hosts, shared skill and guides. Isolated signed build, 115 Rust tests, Go, 32 service checks, 17 personal vault tests, 10 plugin checks, 45 interface rows, native pairing including Light and Firefox, existing HTTPS and Deep Agents regressions passed. Real Debian, Node and Yarn Classic via packaged MCP with a synthetic registry verified cold install, module load and replay. The second tool verified denial and cancellation before lookup, approval and owner takeover through the API. Live credentials, arbitrary registries, external lockfiles, manual chat handoff and production use remain unverified.

- 2026-12-12 · Codex · `1ce21f3` · Named workspace resources on `603bd0a`. Native name and destination review, scoped CLI/API and paired MCP requests, Deep Agents, two plugin hosts, skill and guides. Operator v2 maps headers to registered readers and retains dev.33 definitions. Isolated release build and signature, 114 Rust, Go, 32 service, 17 personal vault, 10 plugin tests, 44 interface rows, skill install, native pairing, Light Firefox, paired template and retained MCP suites passed. Synthetic source replacement, denied scope, one approved read and replay verified. No live vault, external gateway, manual handoff, CLI login or production testing.

- 2026-12-12 · Codex · `44fa5e7` · Development workspaces on the dev.32 base. Reviewed multi-root Git copies, native resource editing, exact-path approval, self-hosted reads, pinned guest staging, verified Debian import and shared skill/plugin updates. Verified 113 Rust tests, the Go suite, 28 service checks, 17 personal vault checks, 10 plugin tests including both hosts, packaged skill setup, private app launch and SSH, native Library and pairing, isolated template and retained MCP runs, actual Debian base and desktop imports, offline Light commands and a Firefox observation. The synthetic gateway read one record on demand. Replaying the completed MCP operation did not fetch again. Physical folder selection, a full human chat round trip, actual vault records, gateway identity, external providers and production use were not tested. Preserve Mac trust assumptions and keep release visibility unchanged.

- 2026-12-12 · Codex · `e4b6456` aligned app labels, profile documentation, the organization design and the standing publication decision. Package checks passed on Apple silicon. GitHub denied creation of a new Actions workflow with the current authorization. Deferred that file, leaving existing public workflows unchanged. The interface check still runs inside `build.sh`. Rerun the package checks on the final release commit before publication.

- 2026-12-12 · Codex · `e9297af` adds optional employee consent before independent owner approval of a single service check. Tested expiry, denial, revocation and independent actors with synthetic data. Local integration includes the repeat installer fix `36110f7`, builder receipt fix `7e31032` and owner API checks `857963b`. Passed 110 Rust tests, Go, 17 vault tests, 20 broker tests, nine plugin tests, test-only native profile rendering, an isolated terminal SSH check and control-socket screenshots and an offline Light MCP run including on-demand Firefox. Real approvals, physical chat handoff and live providers remain unverified. The [profile guide](docs/WORKSPACE-PROFILES.md) and [cloud proposal](docs/CLOUD-DESIGN.md) distinguish local sharing from organization assignments.
- 2026-12-12 · Codex · Included the standing publication decision from `bb20cd9`. Normal coordinated releases retain their tests, exact source commit and public download checks.
### 2026-12-12 · Packaged first use and cold-start checks

- `6244e42` added native onboarding and the contributor protocol. `7e31032` hardened the Light builder after one cold demo failed to confirm sealing. The original failure did not preserve its serial file, so the cause is unconfirmed. Two unmodified reruns passed in 33.74 and 33.26 seconds. Unrelated terminal control sequences appeared in the builder log. This internal correction changes no command, policy, tool contract or skill. Rechecked installed discovery, guest operations and reconnect.
- Tested the signed local Apple silicon app with the pinned browser pack. 107 release-mode Rust tests, Go tests, 8 harness tests with both CLIs and app-server discovery, skill install checks and the isolated personal shortcut regression passed across the two builds. The DMG and mounted app passed verification. A busy mount needed a second normal detach before the SHA-256 check.
- Final cold ready times from new isolated roots with cached pinned Debian downloads were 26.30 seconds for empty and 35.17 and 46.17 seconds for demo. All three passed guest Linux checks, same-chat replay, cross-chat refusal, 80,000-byte atomic file readback and boot continuity. Empty passed stream and protocol cancellation. Both demos read the initial receipt with Firefox closed, then returned an image with no input sent. A separate disposable command returned Linux aarch64 and exit 0.
- `857963b` expanded the isolated AppKit test. Verified Connections controls, preferences, empty certificate and template lists, a new stopped Debian VM, invalid and valid hardware updates, forwarding, logs, display changes, audio and network state, snapshot listing, read-only temporary share and removal, disk clone, Mac app choices and idle settings. No personal VM, actual account or installation was modified.
- The integration checkout additionally maps personal profiles. Its interface check reported 40 journeys, 52 root commands, 32 owner actions, 20 native tools and 23 Python tools. This is static coverage. The ordinary first-run prompt, physical project consent and original chat handoff, handback and export remain open. No independent publication.

- **2026-12-12, installer aliases** (Codex, `36110f7` on `5d40f35`). Reproduced a false conflict when reinstalling on Codex. The existing owner setup action now compares resolved directories in the installer shared by the Library, CLI and API. No changes to permissions, commands, instructions, MCP tools, skill copies, hooks or mod behavior. Verified 108 Rust tests, the interface check, app build and strict signature, plus all nine plugin tests using isolated Codex and Claude Code profiles. Checked CLI and API retries, refusal to replace a different marketplace, MCP discovery and connection. No global installs or physical setup clicks. Release owner handles publication.

- 2026-12-12 · Codex · `00d10f8` added personal profiles and guidance. `5d40f35` integrated native setup `6244e42` and the owner API. The combined build passed 108 release tests, the personal two-VM test, and the interface catalog check covering 40 tasks. No personal login or live provider was used.

- 2026-12-12 · Codex · `898f71f` renders shortcut icons offscreen. After the previous CLI abort, the original stopped-VM check passed twice, including the affected sandbox. The release suite passed 102 tests with the local profile work. No real accounts used.

- **2026-12-12, agent profiles and paired discovery** (Codex, implementation `0275adc` on `cc2b79f`). Added versioned Purpose, Use when and Stop when guidance to native review and run details. The CLI, paired MCP and Deep Agents can read the current project's limits before launch. Guidance cannot grant access. Verified 98 Rust tests, app build and signature, isolated template, native pairing, retained MCP and Light VM suites including 1 GiB Firefox, and the coordinated plugin notice in isolation. Human input was automated. The release owner coordinates the shared skill, its mirror, the plugin changes from the onboarding session and publication.

### 2026-12-12 · Native agent setup and interface protocol

- Added the owner decision, contributor checklist, local interface checks, native feature guide, explicit host installer, self-contained MCP server, offline starter choices and owner JSON API. Both host plugins and skill copies share the same consent and handoff requirements. The built-in adapter has no project profile authority. The paired adapter provides the reviewed profile from `0275adc`.
- Verified with isolated Codex and Claude Code profiles, packaged skills, direct CLI and MCP calls, real Debian Light guests, a read-only Firefox observation and stopped VM settings. Checked host registration twice, chat isolation, cancellation, guest file round-trip and boot continuity. Owner consent, physical input, handback and final export remain unverified. Do not count the independent demo run as the user's collaboration test.
- The CLI shortcut crash matched a separate integration build. Confirmed the offscreen fix from `898f71f` with the stopped-VM test and strict signature checks. Keep the same implementation across CLI and GUI. The integration session owns release.

- **2026-12-12, Light workspaces** (Codex, implementation `e3afcc5` on `a971181`). Fast-forwarded through the vault and plugin changes. Added explicit offline Light pairing and `sandbox run --light`, 1 GiB accounting, separate sealed browser disk and lazy same-VM Firefox. The default and older saved policies retain their behavior. Synchronized both skill copies, the two tool descriptions and plugin docs. Checked 96 Rust tests, Go, offline vault and access tests, skill installation, both native host installs, native Light pairing through MCP from a command to a first Firefox image, real 1 GiB VM forks, first view during a command, cold and active parking, native viewer, handback, stale input and exact patch export. Compared 20 cached singles and 20 pairs per browser path. The pinned desktop download remains. Further work includes a smaller guest image, isolated host-memory measurements and real application benchmarks.

- **2026-12-12, Claude Code mod and Codex handoff hook** (Codex, implementation `7bdca5d`, dev.30 baseline `8fca105`). Both local marketplaces include the shared skill. The optional launcher connects the packaged MCP adapter for one chat. All six integration tests, five native mod tests, strict Claude validation, Codex runtime discovery, 93 Rust tests and the signed app build passed. A local simulated model drove a Claude Code MCP request and status command. Fresh Debian guests passed a disposable command and a retained handoff with a test-only headless broker, simulated owner decline and return, stale lease rejection, preserved boot and file state, Codex hook output and release. No real model account, manual desktop handoff, global installation or separate publication. The runtime session coordinates integration, skill refresh and the next tag.

- **2026-12-12, personal vaults** (Codex, implementation `b876317`). Added the vault guest, personal client setup, login search, per-use decisions, remembered pairing hashes and single-recipient encrypted delivery for browsers and terminals. The official Bitwarden CLI ran unauthenticated and the Keeper SDK loaded on Debian ARM64. Verified both synthetic journeys on disposable VM pairs, including terminal byte count, guest primary selection, a local Firefox form with simulated middle clicks and native chooser rendering. Verified 93 Rust tests, Go, 17 vault checks, 17 service tests, stopped VMs, skill validation and the installer. Real provider authentication, account revocation, physical Fn-click, and the complete interactive new-target dialog remain unverified. The shared skill covers human-only vault handoff. No new agent tool or harness contract. Incorporated the coordinated agent guidance rule from `6a75a68`. Plugin packaging is tracked separately.

- **2026-12-12, personal workspace management and owner review** (Codex, implementation `7dc869f`). Based on published dev.28 (`5322e78`). Added the Mac management window, template revisions and comparisons, draft policy form, requester history, independent owner inbox, versioned revocation, provider checks and bundled skill guidance. Verified 91 Rust tests, Go, 17 broker tests, skill validation and isolated installer checks, stopped VM identities and revision handling. Tested the native lists with synthetic fixtures, a requester through guest SSH and the owner operations in a separate disposable terminal using a separate local fixture. Keeper SDK 18.0.0 decoded a synthetic record. Checked bws 2.1.0 command syntax and a synthetic subprocess response. No real tenant, physical multi-device approval or production assurance. The native approval tests exercised the client logic without physical clicks.

- **2026-12-12, coordinated personal and agent integration** (Codex, parents `8150025` and `cf76cab`). The personal release session published dev.27. The private merge keeps both menus, VM identity setup, the pinned Debian images, one multi-harness installer, dedicated app guidance and both adapter sets. Verified 87 Rust tests, the Go suite, 13 synthetic service checks, three installer groups, both stopped personal VM identities, exported setup, local edits, bundled adapters and code signatures in isolated copies. Checked the remapped executables for local home paths. All tracked files matched the rehearsal before this entry. No installed app changes or combined public release. The physical handoff and final comparison Save dialog check remain open.

- **2026-12-12, personal workspaces** (Codex, implementation `d6062e3`). Added dedicated Debian browsers and terminals, reviewed template export and import, and a self-hosted one-record health check with separate actor identities, approval, expiry, revocation and audit. Added the offline DeskVM skill and workspace roadmap. Verified 33 Rust tests, the Go suite, 13 Python tests, skill validation, independent stopped VMs, repeated labels, rendered Firefox launch and reopen, guest terminal, and a synthetic SSH check through approval and audit on Apple silicon. Live controls used disposable VMs with independent roots and ports. The SSH test used one guest with a simulated owner. Live vaults, real tenant login, physical Dock dragging and independent approval hardware remain unverified.

- **2026-12-12, live APFS clone interruption** (Codex, app `94df734`). Added `--mode clone-interruption` to the isolated real-VM recovery fixture. Two trials on the packaged executable placed SIGKILL between the destination metadata timestamp and the observed directory write. Only the complete clone and its reservation remained. Restart cleared them, preserved the original bytes and unknown command result, and permitted an exact owner export on retry. A preliminary run without directory flush calibration missed the window and was excluded. The separate storage-fault suite passed again. No app code changed. A physical handoff from a third-party chat remains unverified.

- **2026-12-12, reviewed project templates** (Codex, on top of `aafccf6`). Added owner-only CLI preview, save, selection, pairing and removal, plus native Save template, Use template, copy review and Library attribution. Independent named profiles can reduce a project ceiling and select approved HTTPS hosts. A version pins project, image, optional Firefox pack and dependency hashes. The harness sees the effective limits on reconnect. All 82 Rust tests, five isolated template groups, seven native pairing groups and the six Firefox owner checks from `aafccf6` passed on the local app. Verified CLI and MCP, Deep Agents reconnect, a fresh-grant fork, denied runtime and policy changes, original pairing and per-client revocation. A dependency label is descriptive. No install scripts are executed. Physical input, third-party chat and publication remain open.

- **2026-12-12, Offline Firefox owner checks** (Codex, packaged app `255b0f5`). Added `tools/test_workspace_owner.py`. Two fresh temporary Libraries passed all six checks including guest-only clipboard behavior, root-created symlink rejection, byte-exact owner export, stale control across handoff and Keep, and clean retirement. The checks inspect the Mac pasteboard change counter only. Physical input and untested configurations remain outside this result. See `docs/WORKSPACE-ROOT-BOUNDARY.md`.

- **2026-12-12, combined main** (Codex, workspace checks on `323274f`, upstream `d0e4f46`). Integrated Dev 26 without changing its game sources. The updated instructions live in the user guide linked from the shorter README. The workspace DMG passed bundled installer checks for four targets, disposable Linux, streamed commands, deadlines, handoff, live and recovered patch Save and Cancel, and all personal recovery choices. The recovery fixture now waits for the selected Library’s enabled Resume button and key window before posting Return. Physical input from a third-party chat, remaining guest-root checks, reusable templates and richer profiles are still open.

- **2026-12-12, adoption replay and lifecycle checks** (Codex, app `75046db`). The old whole-response assertion ran after an agent command changed its observed result. Check the identical response before any command, then require exactly the observed read outcome to change while retaining the original session, control version, time limits and policy. All eight adoption groups passed in isolated VMs, including browser input, native grants, explicit chat binding, races and restart. All eight offline lifecycle groups passed on the same app.

- **2026-12-12, owner review after agent access ends** (Codex, follows `5a2a00b`). Added separate run and help deadlines across CLI, MCP and Deep Agents, bounded owner Extend and Keep, private continuation, imminent warnings, export verification and current skill guidance. The integrated handoff keeps the question beside Return. All 79 release Rust tests and eight isolated VM scenarios passed. Real help timers covered MCP and Deep Agents. Simulated clock changes covered queued expiration, cancellation, the private review window and restart. Inspected native screenshots during and after takeover. The current policy gives no grace past hard deletion. Background guest apps may continue until deletion. No public promotion or installation.

- **2026-12-12, Dev 25 integration** (Codex). Brought public main `33f8310` and the cold Dock launch fix into the local preview after `eeeb463`. Resolved only project-note overlaps. All 74 release-mode Rust tests passed on the merge. The public tag covers personal Mac apps. The combined build remains local.

- **2026-12-12, native patch recovery** (Codex, app `48a7d82`, storage fixture `14f3806`). The integrated Library and real macOS Save panels passed live review and interrupted recovery. Cancel left no export, both Save operations wrote the exact same 219-byte patch, the disk hash was unchanged and the host project never received the edit. Generated artifacts retired. This was automated input, with no third-party chat click.

- **2026-12-12, recovery fault coverage** (Codex, app `48a7d82`). All eight lifecycle groups passed, including rejection of a complete-looking disk from a real interrupted restore. The storage fixture passed reconstructed restart states on each side of clone creation, an actual clone permission failure, FAT rejection, an interruption after ext4 mount verification and exact export on a clean retry. Original hashes, no partial review and capacity cleanup passed. The kernel clone call itself was not interrupted.

- **2026-12-12, personal recovery** (Codex, app `48a7d82`). A private Debian fixture exercised two real restore failures. The native alert preserved all eight files on Cancel. Retry after reinstating the complete save restored the same boot and process-only draft. Starting from saved files restored the saved document on a new boot. Resuming a separate clone of the archive brought back the old boot and draft. The combined test also closed Firefox while a terminal finished a build. The test now allows the full networking startup interval. Input was app-targeted automation.

- **2026-12-12, retained output** (Codex). Added opt-in streamed commands, bounded cursor reads, cancellation and control-version checks for MCP, Deep Agents and the structured CLI. Blocking job fingerprints and existing operation replay are preserved. Passed 73 Rust tests and eight isolated guest suites including server reconnect, split UTF-8, timeout, over-limit output, broker crash, native takeover, retention, scoped pairing and Firefox handoff.

- **2026-12-12, self-contained harness setup** (Codex). The app includes its MCP and Deep Agents adapters alongside their shared helper. Native connection settings expose the installed MCP script path. The native pairing fixture launches that script from the displayed settings.

- **2026-12-12, combined Mac apps and agent workspaces** (Codex). Merged personal app identities and persistent shortcuts from `ec504b7` with the Library and portable skill at `5ea9da4`. The integration fixture passed 71 Rust tests and native handoff. The included CLI passed the four-target installer matrix, an interrupted install and retry, preservation of offline local edits and repeat installation into an isolated account.

### 2026-12-12
- **Craterline** (Codex, `0333e01`). Added a pixel-art title, one-round Quick Duel,
  per-seat aim recall, power dragging, optional faster local CPU turns, recent
  battlefields on the scoreboard and local stars and records on six range courses.
  Verified 32 Python tests, the four-round self-test on macOS and Debian, 28 Rust
  tests, a resized Retina duel and rematch, and Quick Launch with input and window
  captures in an isolated Debian guest. Automated play earned all 18 stars. All
  eight local relay scenarios agreed across 532 turns on the final run. Mixed
  Dev 25 games matched over 96 more turns with each version hosting. Production
  relay and physical audio output remain untested.
- **Dev 25 release scope** (Codex, `739b44a`, `b9d45e1`, acceptance notes `d4d78a2`).
  This Apple silicon development build adds personal Mac apps to Dev 24. The separate
  local integration build used for compatibility testing is excluded from the release.
- **Cold Dock launch** (Codex, `b9d45e1`). Tested Keep in Dock, relaunch, live
  Spotlight search and Return using a temporary Firefox shortcut in Applications
  and the combined build. Reproduced and fixed duplicate guest tiles and incorrect
  focus after a full manager exit. Rechecked cold resume, native tile count and
  repeated click focus. Standalone 28 and integrated 72 Rust tests passed. Raycast
  Search Files opened the app. Its root search did not list the new shortcut.
  Full host reboot remains untested.
- **Personal Mac apps** (Codex, `739b44a`). Added per-machine Mac presenters, optional
  Dock and Spotlight launchers, badged icons, custom names, Mac shortcuts and idle suspend.
  Tested on Apple silicon in a scratch library. The standalone suite passed 27 tests.
  An isolated integration with `5ea9da4` passed 71 tests, concurrent personal VMs, the
  Activity and browser handoff suites and the two-chat attention suite. Observed macOS
  Cmd-Tab between two guest apps and to Safari. Verified Firefox, Dolphin, Chrome, foot,
  Thunar, a canceled GTK save dialog, repeated opens, restart, suspended launch, renamed
  machine, desktop round trip, presenter recovery and actual ten-minute idle suspend.
  Spotlight's importer recognized the generated bundle. See the cold Dock launch entry
  above for live pinning and search results. Full Mac reboot and legacy v1 guest
  behavior remain unverified.

### 2026-12-11

- **Portable skill and public introduction** (Codex, local main). The README leads with a real handoff and a personal Debian quick start. The CLI optionally installs the bundled skill through the upstream harness picker or into a chosen offline directory. The skill validator and upstream project installs for Claude Code, Codex, Cursor and OpenCode passed. The combined build and packaged CLI checks are held until both sessions finish their source changes.

- **Switch workspaces in the Library sidebar** (Codex, local main). Switch directly between live runs by chat, harness and VM. Personal VMs retain their selection and tab. The detail view puts a pending question or review above VM status. A native click on an obsolete row cannot switch to another run or escape a scoped link. Verified with 66 Rust tests, native menu and sidebar interaction on two identically named real VMs, a 2,048-byte question at 920 × 560, scoped navigation, exact review acknowledgment and independent harness continuation. Captured the actual overview, review and handoff views. The separate launch build awaits coordination with the app-windows session.

- **Harness task status and review requests** (Codex, local main). Retained MCP and Deep Agents report task state, freshness and independent review notices. The Library and menu bar distinguish stale status, confirmed command results and human decisions. An isolated native walkthrough verified Take control to review, Return, continued execution and an independent sibling. All 66 Rust tests and the workspace attention, saved-results, navigation and retained MCP suites passed. End and revocation redact private report text from saved results. Dock presentation under individual system settings remains unverified.

- **One native library for daily personal and agent work** (Codex, local main). Replaced the separate Workspace Activity window with an attention-first list, run details, History and Connections. Preserve the personal VM/tab and unsaved modal input; restrict linked views and deferred results to their run. Keep every interrupted VM reachable and order History by terminal event. Verified on two real demo VMs, with native Take/Return, harness continuation, physical personal-form/link interruption, 65 Rust tests and isolated navigation, comparison, saved-result and Firefox handoff suites. Packaged and verified a local signed development DMG; no owner install or publication.

- **Codex — interrupted project file recovery (local implementation, acceptance still open).** Added Activity Recover saved files and owner `recover_review`, a clean offline recovery VM with post-boot USB attachment, private strict CoW clone, authoritative Ready-disk receipts, whole-capture rejection, separate Lost authorization and guarded exact patch export. Preparation has independent EOF/deadline enforcement and descendant-aware source/capacity ownership; durable scratch accounting handles crash orphans. Verification: `./build.sh`; 64 Rust tests; seven isolated VM scenarios covering held workers, original and twice-resumed sources, unchanged original hashes/startup markers, unknown outcomes, exact exports, broker EOF and End/revoke/expiry during blocked preparation, unreadable/symlink rejection; all roots retired. Final build repeats recovery/export/EOF and existing saved-results/comparison/finalization regressions; intentional missing-template setup also retires cleanly. Adversarial review found and helped resolve duplicate boot-ID, helper lifetime, CoW fallback and directory-durability hazards. Commit: `4cdf8b9025eb7dc6d4402a84def94acba6e81c21`. Native Recover/Save interaction, clone/mount interruption, real incomplete-restore source rejection and unsupported filesystem behavior remain unverified. Whole Phase 3 remains in progress. Local source/evidence only; no installation or public publishing.

- **Guest-root network/file boundary evidence** (this change; exact commit in the Root Boundary Study). Added fixture-only root observers and controlled IPv4 TCP/UDP canaries against the unchanged app. Ordinary and prepared Offline passed after the same root function reached both host targets in a separate connected personal fixture VM. Root changes guest routes and neighbor entries; host file/env/share and listed vsock checks still pass. The approved-HTTPS variant rejects forged, mismatched and live sibling tickets while the sibling's own granted GET succeeds; interrupted transfers and a stopped configured proxy fail closed. Adversarial review corrected a dead-gateway false positive, unpropagated proxy-thread failures, a confounded sibling check, UDP observation and setup cleanup. Missing-LAN, malformed-proxy and missing-template faults now fail/report/retire as intended. Final controlled runs retired every fixture root. Rebuilt with `./build.sh`; all 59 Rust tests passed and the executable remains SHA-256 `79af50069a8da76e76851f45dd633f48a1075cc90646c49ab4726baed3963ccc`, identical to the verified preview. No production code or owner VM changed. This closes only the documented IPv4/port/file/grant subset; clipboard/export/stale-control, physical native acceptance and the implementation gaps remain. Local evidence only.

- **Direct boot study and completion audit** (this documentation change). Recorded prototype `e1fc9f503892adf44906e94c77ea690526c2afd2`, based on the exact `c8608cb` tree, without altering the verified app. All 122 launches completed; private boot-file copies/hashes are included in timing. Median single readiness improved 1.97→1.47 s and both copies 2.05→1.62 s. Two relocated, flag/cache-independent Park/Resume cycles preserved live memory; actual previous-build EFI restore passed; corrupt boot components failed before restore. KASLR/AppArmor, SSH exclusion and restricted command behavior passed narrow fixture diagnostics. These are not a complete root-isolation certification or independent memory forks. Exact source, patch, binary/input hashes and evidence are in the Direct Boot Study. The requested adversarial completion audit found concrete recovery, streamed-output, attention, retention and profile/template gaps plus physical/root-boundary evidence still required. Updated the plan to preserve those commitments and distinguish optional acceleration. Main has documentation changes only; no additional runtime regressions are claimed or required for these edits. Local artifacts only.

- **Prepared-image boot delay and SSH exclusion** (this change; exact source commit recorded in the Prepared Boot Preview). A fixture-only root diagnostic and debug A/B confirmed mount-monitor throttling, with an approximately one-second pause before local filesystems became ready. Added a prepared-only manager burst of 32, retaining the one-second limit, dependencies, AppArmor and policy gates. Masked the SSH generator and its separate vsock/local sockets. Both edits invalidate the cache recipe. All 59 Rust tests and 122 non-debug benchmark guest launches passed: ordinary/prepared medians 3.31/1.99 s single and 3.42/2.02 s paired; prepared p95 2.04/2.12 s; first construction 13.29 s. Runtime inspection verified no generated SSH listeners after boot and daemon-reload, followed by five restricted commands. Read-only stopped-cache inspection as guest root confirmed that builder identity, random seed, SSH keys, network/cloud state and workspace data were still absent. All nine cache faults and seven regression groups passed, covering invalid seeds/imports, expiry, interrupted builders, retained lifecycle, explicit MCP, ordinary workspaces, personal suspend/resume and Firefox handoff. A real previous-build parked VM resumed with its original boot/files/configuration after the new cache replaced the old recipe. The adversarial reviewer found no actionable blocker. This affects new prepared clones only; old live/parked guest configuration is preserved. The one-second command target, faster Firefox and independent memory forks remain open. Local preview only.

- **Prepared command OS experiment** (this change; exact source commit recorded in the Prepared OS Preview). Added `DESKVM_PREPARED_OS=1` for isolated offline command workspaces and disposable calls. A pristine builder runs sequentially under the existing reservation, seals static services without tenant data, and publishes a verified copy-on-write disk. Per-launch identity, typed policy and approved import gate both command socket and supervisor. All 59 Rust tests passed. Real fixtures verified concurrent first builds, independent Linux/VZ identity and writes, same-size corruption rejection, read-only denial, duplicate seed, failed import, pre/post-receipt interruption with a concurrent waiter, expiry, and Park/Resume after cache deletion. Stopped-image inspection as guest root verified absent builder identity, random seed, SSH host keys, networking, cloud state, workspace and policy. Prepared lifecycle crash/queue/cancel tests, personal suspend/resume, ordinary workspace journeys and ordinary Firefox handoff passed. The MCP fixture explicitly passed the opt-in setting through the SDK and verified independent guest calls, deadlines, cancellation before initial preparation and after use, and server-crash cleanup. The reviewer accepted the product change; interruption evidence was tightened to confirm the stopped PID and receipt boundary. The corruption test's missing-identity check is a cleanup observation; source ordering establishes rejection before VM configuration. Twenty final-build single and pair trials per path all passed: ordinary/prepared medians were 3.32/2.83 s single and 3.47/2.96 s for both copies; prepared p95 was 2.98/3.12 s. First construction increased from 5.31 to 14.10 s. The mode remains opt-in; one-second commands, faster Firefox and independent memory forks are not claimed. Local development preview only.

- **Startup measurement and next acceleration experiment** (this change; exact source commit recorded in the Startup Study). Added opt-in private phase timings for retained workers and a reproducible profiler with input hashes and useful-work endpoints. Five launches each passed for commands and Firefox; four subsequent medians were 3.34 s and 6.56 s, with first-launch raw-cache preparation at 5.29 s and 10.96 s. Cached cloning took milliseconds; these are diagnostics, not new p95 claims. The adversarial reviewer found and accepted corrections for fixture deletion before confirmed worker retirement and incomplete runs appearing successful. Real subprocess/flock checks now cover failed quit, surviving workers, all End attempts and failed setup reporting. Rebuilt with `./build.sh`; all 59 Rust tests and five real-VM groups passed: profiler, personal suspend/resume, command and Firefox Park/Resume, and existing workspace journeys. The personal VM retained its file, live process and boot identity. The next documented experiment prepares static OS services from pristine pinned inputs while retaining fresh identity, per-launch project/policy and Park/Resume. No startup optimization, independent memory fork or new hardening profile is claimed. Local development artifact only.

- **Durable offline workspace Park/Resume** (this change; exact source commit recorded in the Parking Preview). Activity, API, MCP and external Deep Agents can save an idle workspace, release its VM slot and explicitly resume the same state. Capture binds session/run, policy, owner, question and original expiry. Resume gets a fresh FIFO position and unique attempt; Ready atomically consumes the generation before opening control. Old callbacks and leases cannot affect a newer attempt. Retirement precedes checkpoint validation and attempt deletion; parent-synced deletion precedes clearing storage charges. Failed saves retire without ending the generation; invalid saves settle Interrupted and retain files until End/expiry. Review corrections covered waiting-owner fences, ancestor sync, failed-save retirement, invalid-checkpoint settlement and deletion durability. Final read-only review found no remaining blocker. All 59 Rust tests and 16 regression groups passed: command/Firefox state, native pending-question handoff, MCP/Deep Agents replay and fresh leases, pre/post-Ready crashes, stopped survivors, active cancel, corrupt saves, partial cleanup across restart, older-worker migration, existing project/native/harness flows and personal suspend/resume preserving boot/file/process/Wayland state. The first command fixture assumed hidden `/proc/1/stat` was visible; it now checks boot/file state and Firefox memory without changing isolation. Physical input, actual save-picker acceptance, the personal failed-resume dialog, independent memory forks, faster startup and broader profiles remain. Local preview only; installed app and owner VMs were not replaced.
- **Stable worker retirement and guarded cleanup** (this change; exact source commit recorded in the Retirement Preview). Per-session exclusion lives outside the VM directory; the worker retains it and capacity until process exit, including error reporting, while helpers restore CLOEXEC. End/Release/Revoke/expiry/finalization use one guarded cleanup path and expose pending cleanup separately from ended access. Legacy workers require both slot locks plus admission held through deletion. Cleanup errors preserve committed End and do not interrupt multi-session revocation. 53 Rust tests and all 13 regression groups passed, including actual `a5055e3` worker migration across End and two broker crashes, stable inode/disk/capacity assertions, duplicate-worker denial, native pending status, corrupt-marker recovery and two-VM revocation. The first adoption fixture run selected stale native state and timed out; its focused rerun passed after waiting for the authoritative control version and reopening only a retired pre-confirmation tag. Confirmation is sent once to the captured window; production stale denial is unchanged. The adversarial review found no remaining blocker. Full parking remains in progress: durable generation consumption, checkpoint/attempt retirement and storage, queued restore and native/API controls. Local development preview only.
- **Workspace checkpoint foundation and guarded command reconnects** (this change; exact source commit recorded in the Checkpoint Preview). The development-gated probe saves a matched immutable offline VM set and restores only separately cloned, verified attempts. Real command and Firefox guests preserve boot identity/files, and Firefox preserves its memory-only page state while rejecting old input and clearing held Shift. Corrupt restore attempts, a rejected browser fence and missing components preserve the original. Filesystem tests cover malformed records, links, partial/corrupted copies, exclusive publication, nested attempts and post-rename sync failure. Rapid commands exposed a guest-supervisor teardown race, reproduced by delaying only the test runner after its final result. Typed pre-dispatch failures now permit bounded reconnects under one deadline; a shared guard checks cancellation/expiry through connect and immediately before the first write. Partial writes and uncertain post-dispatch outcomes never authorize replay. Exactly-once counters and absent canceled/expired mutation markers pass in forced command/browser VMs. The read-only adversarial reviewer accepted the final integrity and admission corrections. All 49 Rust tests and 13 regression groups passed: checkpoint, saved results, personal resume, adoption, queue, comparison, pairing, projects/export, retained/disposable MCP, native handoff, Deep Agents and takeover. Personal resume again preserved boot identity, a file and a live process. A single normal sample reached command readiness in 3.43 s and Firefox readiness in 6.47 s; these are not latency percentiles. Public Park/Resume, generation consumption, worker retirement/exclusion, storage reservations and queued resume remain unimplemented; see `docs/WORKSPACE-PARKING.md`. The broader speed, memory-fork and native acceptance gaps remain open. Local development preview only.

- **Durable reviewed results and one-slot comparison** (this change; exact source commit recorded in the Saved Results Preview). An owner can keep a uniquely identified project capture for one hour to 30 days before retiring its VM, then compare two saved results without either VM live. Capture metadata and patch bytes remain private to the owner, survive source expiry/revocation, and cannot be resurrected or extended by retries after deletion. Persistence, session retirement and cleanup intent commit atomically; failures preserve the live lease, and post-commit cleanup failures preserve the result. Current Activity distinguishes result availability from ended workspace access. Temporary capture and final result storage are bounded. All 39 Rust tests and 12 regression groups passed: saved results, personal resume, adoption, queue, live comparison, pairing, project/export, retained/disposable MCP, native handoff, Deep Agents and takeover. The queue fixture initially queried limits before the native modal continuation saved them; it now waits for the actual persisted values, and the full queue rerun passed. The saved-results fixture covered same-byte capture identity, active versus completed edits, real cleanup failure followed by broker crash, exact binary patch selection, revocation, deferred expiry, native deletion and lifecycle races. Normal personal Debian suspend/resume preserved boot identity, a file and a live process on the unlocked Mac. Physical input, native chooser acceptance/cancellation and failed-resume recovery-dialog interaction remain unverified. Resumable parking, automatic harness retention, startup acceleration and broader profiles remain roadmap work. Local development preview only.

- **Native human copies and explicit chat adoption** (this change; exact source commit recorded in the Adoption Preview). Activity creates one or two human-controlled baseline copies and shows their policy, starting files, capacity implications and deletion deadline. Unadopted copies remain private to the person. Offers bind the fixed policy connection, project, exact chat and control version; two acknowledged guest fences precede atomic adoption. MCP and Deep Agents continue with human edits preserved. Accepted-offer replay never re-grants a changed lease. The adversarial review corrected source-lifetime previews and post-commit scheduling responses, and requested held-input, crash and competing-action coverage. All 38 Rust tests and ten real-VM regression groups passed: adoption, queue/recovery, comparison, native pairing, projects/export, retained MCP, disposable MCP, native handoff, Deep Agents and takeover. The expanded adoption fixture covered held Shift, stale human input, lowercase agent typing, wrong-chat/client denial, short-parent and HTTPS-policy previews, either missing acknowledgment, broker death during adoption, queue privacy, expiry, revocation and acceptance races. Physical input, save-chooser acceptance/cancellation and unlocked personal resume remain open, as do parked/durable results for consecutive comparison. Local development preview only.

- **Shared VM/RAM capacity and retained queue** (this change; exact source commit recorded in the Queue Preview). Activity's native capacity form configures a per-library one/two-VM pool and total guest RAM budget. Retained admission reserves capacity before durable `preparing` and process launch; disposable calls share the pool and yield to eligible queued work. Queued requests preserve IDs/deadlines and parent-baseline identity, including a retry after source takeover. Cancel/expiry/revocation cannot later launch them. Worker-held locks survive broker death; idle worker failure releases its reservation. The adversarial review found a revocation crash gap, now covered by eligibility checks and interrupted-cleanup reconciliation, and corrected the single-slot comparison/adoption journeys. All 37 Rust tests and nine real-VM regression groups passed (queue, comparison, native pairing, project/export, retained MCP, disposable MCP, native handoff, Deep Agents and takeover). Ten repeated parallel Rust runs passed after bounding the tests' pre-exec descriptor-inheritance wait. Personal files in the fixtures remained unchanged. The native picker and physical input acceptance gaps remain; native creation/adoption and durable/parked reviews for consecutive comparison are separate work. Local development preview only.


- **Native comparison of existing project copies** (this change). Activity compares distinct, idle, human-controlled sessions under the same client/project and exact approved baseline. Each side shows identities, capture times, its diff and the prior recorded harness outcome. A failed side preserves the other; an unchanged side is successful and has no patch to save. Authorization is checked before capture, after both captures, before deferred display and at export. The selected digest is never silently replaced. Existing review and command-result dialogs now use a delayed AppKit selector outside main-dispatch callbacks. All 35 Rust tests and eight regression groups passed. The final native fixture also paused each of its own VM workers to verify control changes before and after capture, then delayed native presentation to verify redaction of stale patch bytes and identity. Other cases covered same-chat runs, failure/empty results, foreign clients and source preservation. Applying displayed B through the real owner export API reproduced only B's changes in a fresh checkout. The save chooser opens, but its acceptance/cancellation is not verified; Apple disallows programmatic OK, and unsupported test hooks were removed. The reviewer accepted the final corrections and coverage. The offline DMG passed mounted signature, virtualization-entitlement and executable-payload checks. Native copy creation, harness adoption, resource queues, physical input and unlocked personal resume remain open. Local development preview only.

- **Native harness setup and connection management** (`fd858a2`). Activity now pairs an external harness after reviewing captured Git files and CPU, RAM, file-access, command and lifetime limits. Connections expose saved adapter settings and individual revocation. The Firefox option requires the pinned runtime, which approval checks again. Review names the actual Git root and rejects changed content before creating a key. Omitted tool durations are capped by the authenticated policy. All 35 Rust tests and seven real-VM regression groups passed: native pairing, project/export, retained MCP, disposable MCP, native handoff, Deep Agents and cancellation during takeover. The native fixture covered cancellation without a grant, nested folders, same-size byte changes, key permissions, settings after restart, real defaults with short limits, read-only enforcement, runtime removal and same-name client revocation. The adversarial reviewer identified root disclosure, runtime availability, chat setup and duration-default gaps; corrections and the follow-up review passed. A native modal scheduling hang was fixed by deferring its entry beyond the main-dispatch callback. Personal Debian cold boot, a native Wayland app, saved files, a live process and suspend passed in an isolated library. The offline DMG passed mounted signature, entitlement and executable-payload checks. Actual chooser navigation, physical input, third-party chat clicks and unlocked personal resume remain acceptance checks. Local development preview only.

- **MCP cancellation across human takeover** (`79327f4`). A deterministic transport fixture gates the second upload chunk and its cancellation cleanup before the real CLI receives them. In an isolated Debian VM, protocol cancellation prevented the delayed chunk from executing. After human takeover and owner edits to both the destination and staging file, the original-lease cleanup was rejected and both edits survived. Returning control did not revive that lease. A new upload succeeded and release removed the workspace. Rebuilt the app and passed all 35 Rust tests. The read-only adversarial reviewer accepted the coverage and found a result-file publication race in the fixture; atomic publication and the rerun passed. Product behavior is unchanged. Physical input, live shortcut focus and unlocked personal resume remain open.

- **Retained workspaces over MCP** (`c6e66f5`). Trusted server configuration binds the paired key and project, and each tool checks the harness-supplied chat. Added persistent command cancellation, including requests arriving before execution, and a decision tool that returns a lease only for the current matching handback. A shared guest file program preserves existing Deep Agents replay fingerprints. Protocol cancellation removes upload staging when the current lease permits it, and canceled uploads restart with a new operation ID. All 35 Rust tests passed, including old-library migration. Official MCP SDK tests covered two chats, independent baseline forks, real Firefox images and input, reverse-order replies, obsolete handbacks, 4 MiB transfers, multipart cancellation, server death/reconnect, read-only policy, default deadlines and one approved HTTPS fetch. Existing Deep Agents and disposable MCP suites passed. The read-only reviewer accepted the focused corrections. Cancellation overlapping takeover was left for the dedicated transport fixture above. Physical input and unlocked personal resume remain open.

- **Native human handoff and input recovery** (`d1e5eec`). The managed Firefox view reuses the personal modifier translator, tracks held keys and releases them on blur or close. A reserved ordered recovery path releases keys after saturation and rejects stale acknowledgments. Closed viewers keep one queue and retire when the session ends. The adversarial reviewer found the dropped-release and cache-retirement defects, then accepted the corrections in a focused read-only pass. The native real-VM fixture passed Activity Take, Open Firefox, Return with a note and End, synthetic mouse and modifier input, stale events, failed reset across reopen, new-owner recovery and late reset rejection. All 34 Rust tests, Go tests, seven workspace regression groups, disposable SDK calls, run links, personal cold launch, autostart, saved data, live process and suspend passed. The local preview is ad-hoc signed. Physical Mac input, live shortcut focus, third-party chat clicks and unlocked personal resume remain open.

- **Run-specific links from an external chat** (`9c13296`). `activity_link`, `workspace.activity_url()` and successful `ask_human` results identify the retained session and run. The registered macOS URL scheme and CLI open a focused Activity row after owner-side lookup checks the current deadline, phase and revocation. Native tests covered same-chat requests, a second process forwarding to an existing library, cold foreign-library refusal, subsequent URL delivery, ordinary reopening, and clearing ended or revoked rows. The real Firefox graph followed independent links and returned answers in reverse order. 32 Rust tests, seven workspace regression groups and the disposable SDK fixture passed. Personal cold launch, terminal, saved data, suspend and ordinary app autostart passed. The independent read-only reviewer found no actionable defect. Physical Mac input, a third-party chat click and unlocked personal resume remain open.

- **Disposable VM calls in Activity** (`e4eb12b`). Paired MCP and LangChain harnesses used the same client display name and tool-call number in two real Debian VMs. The owner could distinguish the chats, stop one caller and revoke the other. The tests covered GUI restart, caller process death, retained history, guest exit 125, timeout, read-only access and the one-vCPU limit. The original owner activity response and unpaired headless tools still work. A concurrent first-open regression covers write-ahead journal initialization on a fresh library. Host history retains the last 100 completed calls and excludes command arguments and output. A physical Mac walkthrough remains pending.

- **Reusable Firefox runtime and startup verification** (`5d10d52`). DeskVM checks the pinned Debian browser pack and prepares one read-only UDF volume. Each workspace gets its own APFS clone, profile and guest identity. The v2 bridge requests a current picture of the managed window after it opens or its title changes. A newer streamed frame takes precedence. The v1 pack remains installable. On an Apple M5 with 24 GiB RAM, all 20 cached single launches and all 20 cached pairs confirmed the first click on the painted project page. The single-VM median was 6.37 s and p95 was 6.82 s. For both VMs in a pair the median was 6.79 s and p95 was 7.04 s. With the desktop image already available, runtime installation took 3.30 s once and the first launch without a cached raw disk took 10.91 s. Each VM had 2 vCPUs, 2 GiB RAM, a fresh Firefox profile and a 467-byte project. Timings exclude image download and model inference. Rust, Go, guest bridge, project, network, retained harness and MCP tests passed. The test library also exercised concurrent first preparation, corrupt cache repair, invalid source rejection and read-only clone isolation. Personal Debian opened a native Wayland application and suspended. Physical input and unlocked-host restore remain pending.
- **Harness selection after adversarial review.** The one-shot adapters now tell the harness the workspace starts empty. Use a retained project even for a single repository test. A self-contained command can use the disposable tool.

- **Visible target readiness and locked-host regression check** (`421c775`). The fixture waits for its actual button pixels before clicking and measures through the acknowledged page change. Three fresh graphical libraries took 11.93, 12.32 and 12.11 s. One earlier title-only probe sent the first click before the fixture registered it. Personal terminal launch succeeded. The previous and new development binaries both preserved saved memory after VZ restore failed on the locked Mac. The system logged errSecInteractionNotAllowed during key decryption. An unlocked-host resume retest is pending.

- **Firefox regression coverage** (`fb530a5`, integration `71375bc`). In a scripted Deep Agents graph all three browser tools received real guest responses. Two independent Firefox VMs in one chat received their own answers to identically named requests in reverse order. A delayed decision from an earlier control version was rejected. The native viewer rendered the guest test page. Activity actions wrap to a second row at narrow window sizes.

- **Managed Firefox for an external harness.** An opt-in offline runtime and dedicated screen account expose one Firefox window over vsock. The input endpoint fences controller changes in KWin. A real guest and paired broker rejected stale input and private observations and preserved the page. Two Firefox VMs shared one chat, returned answers in reverse order and produced Deep Agents PNG messages. Native viewer rendering was inspected. The owner API drove the test input. Physical keyboard, mouse and Activity buttons remain a separate acceptance pass.

- **Activity approval identity after a refresh.** A refreshed list retires all button identifiers from the previous render. A delayed action can no longer select a different workspace or grant after a row is replaced. A regression exercises an old and new approval in the same row.
- **MCP process lifetime and launch timings** (`7e5a27a`). Closing the MCP server's lifetime pipe stops the disposable VM even if the server is killed. The official MCP client exercised cancellation and a separate server-crash fixture verified disk cleanup. On the outbound-capable build, all 41 offline benchmark rounds completed on the M5. One cached project's p95 was 3.49 s, and both projects in a concurrent pair reached useful output by 3.96 s p95. Browser readiness remains open.
- **Disposable VM tool for MCP harnesses** (`6c5e676`). The official MCP Python 1.30.0 client discovered the tool over stdio, ran two independent Debian guests, distinguished guest exit 125 from host timeout, and canceled another call by protocol request ID. The canceled VM's disk was removed. The adapter requires only the MCP SDK and a configured DeskVM binary. Retained-session operations use the paired Deep Agents backend.
- **External harness HTTPS approvals** (`cdd65b8`). An opt-in project policy permits one GET at an approved public host via the owner-selected proxy. The Deep Agents graph yielded, resumed in the same VM and read the result. Real Debian guests exercised denial, fork isolation, replay, redirect refusal, revocation and expiry of active transfers, and a broker crash. Native Activity displayed the decision. The fixture served TLS locally after CONNECT. The graphical transfer and native button click-through remain open.
- **Cached sandbox template verification and personal desktop regression** (`11b79f9`). On cache creation the sandbox verifies the pinned input through the same open file used for conversion. A bad cached fixture was rejected before a disk was created. 28 Rust tests passed. In an isolated personal VM, the native Wayland terminal opened, and both the same Linux boot and a running process survived suspend/resume with the saved file intact. The personal-VM recovery dialog still needs an interaction test.
- **Workspace hardening** (`97e8fa6`). Pairing supports a read-only project, CPU and RAM settings, command timeouts and a hard session deadline. Verified on real Debian that a one-vCPU guest could read a reviewed file, rejected writes by the agent and human, and passed its limits to a fork. Writable Deep Agents handoff and project export still pass. Destination approval and same-window graphical handoff remain in progress.
- **Reviewed project copies and patch export** (`adbfeb7`). A revision or `WORKTREE` file preview pins bytes before import. Two VMs used the same starting files and kept independent edits. A reviewed export included binary content, an executable change, a deletion and a spaced name. The patch applied in a disposable checkout and the original uncommitted edit survived. Verified stale preview, denied export and no-overwrite. 27 Rust tests passed. The scripted Deep Agents model yielded to a real human-control operation and then read the chosen value in the same Linux VM. Benchmarked 20 cached single and 20 paired launches (p95 3.63 s for one and 4.07 s for both on this M5). A live browser handoff and approved guest egress remain open.
- **Retained external-harness workspaces** (`512c5b3`). A Deep Agents graph wrote and read a file and ran a shell command in a single offline Debian guest. Verified chunked binary file replay, authenticated two-conversation routing, privacy of human command output, active writer cancellation including a detached child, stale control rejection in both directions, continued execution in a second VM, broker restart with an unknown operation outcome, expiry, and native Activity rendering. 26 Rust tests passed. The deterministic model fixture exercised real SDK tools. Same-window graphical handoff and destination grants remain open.
- **Disposable workspace tool and fork experiment** (`49242b4`). The Mac-side CLI and LangChain adapter run one command in a clean Debian guest over vsock. Two concurrent calls returned Linux aarch64, distinct invocation IDs, separate disk writes, separate stderr and the original exit statuses. Timed-out and missing commands cleaned up their disks. Checked 25 Rust tests. The same-identity warm copy retained the fixture PID and boot ID. VZ failed restore with a fresh machine identity. Keep independent workspaces on the disk path.
- **Personal VM resume recovery** (`5b93a1d`). Failed restores preserve saved memory and defer a disk boot to a user choice. A live mismatched-identity fixture kept its saved-state checksum and its disk and EFI timestamps. The isolated library stayed responsive and then resumed a healthy VM with its original boot ID and in-memory marker. A filesystem test covered failed and successful preservation. The native recovery dialog buttons still need an end-to-end UI check.
- **Omarchy Desktop pilot** (Dev 24): added the ARM64 factory as a New VM choice
  and a CLI distro. The one-time 3.3 GB download is verified before unpacking.
  The sparse prepared disk is cloned for new VMs. In isolated QA, the factory
  download resumed from a partial file, unattended boot reached Hyprland on
  Wayland, key-only SSH worked through the guest firewall, and HTTPS from the
  guest reported `warp=on`. The disk grew to the requested 24 GB and a second
  VM cloned the cached base without downloading. The guest detected a PipeWire
  output. Audible playback was not tested. All 22 Rust tests passed.
- **Debian Apps Mode lock recovery** (`2b3538c`): wait for Plasma to register its
  screen locker before acquiring an idle-lock inhibitor, then release it on return
  to Desktop Mode. If the guest is locked, reveal the desktop and keep Quick Launch
  pending until the session is unlocked. The isolated Debian Plasma VM stayed
  unlocked past its one-minute idle timeout in Apps Mode, and a manual lock
  remained active while Quick Launch waited. The inhibitor was released in Desktop
  Mode, and all 22 Rust tests passed.
- **Konsole in Plasma** (Dev 22): include Konsole in Debian's optional Plasma
  install and pin it in the stock Debian and Fedora taskbars when present. Migrate
  Dev 21's known default pin list without changing other configured lists. Pinned
  Konsole on the owner's running Fedora session, verified the package and default
  pin at first login on isolated Debian, and opened a 2× Konsole window there.
  The launcher guards and all 22 Rust tests passed.
- **Plasma default taskbar** (Dev 21): omit Discover from the stock pins on
  Debian and Fedora when the application is absent. Preserve explicitly configured
  pins and retain the preferred browser and file manager. Verified the startup
  migration and custom pins in isolated Debian Plasma, and removed the broken pin
  in the owner's running Fedora session without restarting Plasma. Corrected the
  guest settings shell script and added a syntax regression check. All 22 Rust
  tests passed.
- **Overview layout** (Dev 20): fit the machine, usage and connection rows into the
  minimum 920×560 library window. Keep the Plasma action next to its status and retain
  the connection controls. Track the form's natural height separately so a height-only
  resize cannot leave an empty scroll range. Verified identical viewport and document
  heights in AppKit for stopped and running Debian, Ubuntu first setup, height-only
  resize and switching tabs. Full Ubuntu setup was outside this check.
- **Sharp browsers on the lightweight desktop** (Dev 19): the standalone KWin session ran
  at 1× when Qt Wayland was missing, even if DeskVM requested 2×. Include the Qt plugin in
  `debian-template-4` and install it on demand for older images. Apply display settings
  in the live Wayland session as soon as the plugin is available. Verified a fresh 2× boot
  before any app installation, Firefox at 1280×961 points with a 2560×1922 surface, and
  Chrome at 1018×961 points with a 2036×1922 surface. Verified the image checksum and
  `qemu-img check`, and passed 21 Rust tests.
- **Debian desktop template** (Dev 18): ship the graphical session and Craterline's
  dependencies in the separately downloaded `debian-template-3` image (895,156,224 bytes).
  A new VM boots into the lightweight Wayland desktop. Quick Launch uses 4 CPUs and
  4 GB. Filter the bare macOS `LC_CTYPE=UTF-8` from the terminal and the SSH CLI.
  Verified Debian's upstream checksum, `qemu-img check`, a fresh VM through Cloudflare WARP,
  the desktop panel, guest terminal and a Craterline window without an APT install,
  and UTF-8 in both SSH launch paths without the locale warning. Verified 21 Rust tests.
  Full Plasma provisioning was outside this check.
- **Chrome encrypted profile** (`a780e4b`): run Chrome with a dedicated Secret Service
  and an encrypted keyring unlocked by the VM's host-side key over the read-only metadata
  share. Verified Chrome's Mac window, a test secret encrypted on disk, and automatic
  unlock after a VM restart. Verified that an APFS clone and a VM export/import preserve the
  key with mode 0600. Existing Chrome profiles keep their original backend.
- **Craterline online CPU opponents** (Dev 16): start with one CPU by default and configure
  the number in the lobby. Drop-in spectators replay the current shot and take over a live
  CPU tank at a turn boundary, or keep watching if all tanks have players. Existing players
  retain leadership priority. Flush the final result before closing the WebSocket so viewers
  reach the scoreboard. Verified native headless matches through the local and production
  relays, including spectator-only, drop-in and leader reconnect, plus Rust and game tests.
  This verification used macOS game clients.
- **Craterline on Retina**: preserve the 1280×800 game surface and present it with
  nearest-neighbor sampling in a high-DPI Cocoa window. Verified a 2560×1600 drawable
  at 1280×800 points, exact sampled pixel colors, resizing, fullscreen, and mouse mapping
  including letterbox margins. Keep the existing presentation path in Linux guests.
  Verified the Rust and game suites, native launch, and arm64 DMG. Packaged for Dev 15.
- **Google Chrome on demand** (`fddebee`): add the Chrome shortcut to the status menu,
  Library and CLI. On a clean Debian VM, APT verified Google's repository and installed
  the ARM64 package. Chrome's first-run terms dialog requires `qt6-wayland` under KWin.
  With it installed, the dialog rendered in a Mac window and reopened without running APT.
  Verified all 21 Rust tests and an Apple silicon DMG. Browser use after accepting Google's
  terms was outside this check.
- **Craterline destruction and release workflow**: the original Scorched Earth developer's
  FAQ documents multiple ways to die in releases 1.1 and 1.2. Add original rupture, fountain,
  and staggered blast effects with palette-sampled dirt and rotating fragments. The existing
  chain blast still carves terrain and does damage. Cosmetic randomness is separate from
  battle state, and online snapshots do not replay old wrecks. The owner requested current
  `main` as the work baseline and a verified GitHub DMG after each completed change.
  Verified 21 Rust tests, 15 weapon tests, seven combat UI tests, offline self-test, a rendered
  crater for each style, and local and live multiplayer including rejoin. Packaged for Dev 13.

### 2026-12-10
- **Merge Debian on-demand Quick Launch** (`47a3815`): integrate the validated 408 MB Debian
  base with the production relay, current Craterline, and compact menu. Verify the published
  asset digest against `src/debian.rs`. The combined build passed 21 Rust tests and DMG
  verification, and showed Firefox, Terminal, Dolphin and Craterline in the native menu
  on the MacBook Air, using an isolated VM root. Guest provisioning was verified in the
  Debian session before integration. Full Plasma installation was not exercised.
- **Debian Quick Launch on demand** (`21d6f20`, `0bdbb85`, `d518501`):
  publish `debian-template-2` (408,223,744 bytes) after checking its upstream image
  against Debian's SHA-512 and the result with `qemu-img check`. Resumed the public
  download in DeskVM and verified its SHA-256. In an isolated VM, Terminal connected
  before KWin or any graphical package was installed. On a fresh guest, Firefox
  installed and opened as a Mac window with the PipeWire fix. In another isolated
  guest, reopening Firefox left the APT log untouched and queued Dolphin and
  Craterline both opened as Mac windows without installing Plasma. Verified the DMG,
  SSH, control-socket window output and all 21 Rust tests. The optional full Plasma
  installation was not run.
- **Permanent MacBook Air status item identifier** (`a12fa14`): build DeskVM with
  `io.github.sofmase.deskvm.identity-preview`. The login LaunchAgent continues to
  open the app by path. Built and verified the 21,001,557-byte development DMG,
  installed from it in `/Applications`, and quit the separate trial app. AppKit
  reported a visible status item on the built-in display and recorded a native
  menu open. Checked the Quick Launch entries and passed all 21 Rust tests.
  No guest was started in this check. Apple notarization remains pending.
- **MacBook Air status item identifier trial** (build `8636d19`): on macOS 26.6.2,
  launch the same DeskVM app at the same temporary path with each bundle identifier
  in turn, ad hoc signed in both cases and using empty, isolated VM roots. With the
  original identifier macOS parked the status item off-screen. With the preview
  identifier the icon appeared in the native menu bar, the menu-open counter advanced,
  and the owner confirmed seeing it. The trial did not change the installed identity.
- **MacBook Air status item investigation**: register the status item after AppKit
  finishes launching, keep its width fixed, and place the progress panel beside the
  menu bar if the item is off-screen. Add `panel inspect` for window placement and
  native menu-open events. Verified a 20,998,330-byte signed development DMG and
  21 Rust tests. A separate test identity received a visible menu bar window. The
  installed app recorded a native menu-open event, but the owner still could not
  see its icon. Both Apple Menu Bar entries for DeskVM were on. Keep the owner's
  display configuration. Unregistered inactive test apps, moved 51 confirmed
  temporary app and VM copies to the Trash, and relaunched only the installed
  copy. macOS still parked its status-item window outside the built-in display.
  Use a separate bundle identifier in temporary menu bar tests and remove those
  test registrations after the check.
- **Compact DMG, opt-in Plasma and library Quick Launch** (`8ce22ff`): integrate the
  on-demand Debian template download with the latest bundled Craterline. Serialize
  access to the partial download and verify it before use. Keep standalone KWin
  until the owner chooses Install KDE Plasma, and open the same status menu from
  Quick Launch next to New VM. Verified the 20,992,989-byte ad hoc DMG contains no
  QCOW2. On a fresh Apple silicon VM root, ran Quick Launch from the status menu
  and observed the library button's menu via accessibility. Downloaded and verified
  all 1,248,722,944 bytes, opened Craterline at 144.6 s from the cold click and
  checked its installed self-test. Firefox, Konsole and Dolphin also opened in Mac
  windows. Debian showed the enabled optional Plasma button and had no Plasma
  Desktop package. A second VM reused the download. Passed 21 Rust, 15 weapon and
  four combat UI tests. Menu Bar settings allowed DeskVM on the owner's Mac.
  The cause of the missing icon in the owner's menu bar remains unverified.
- **Integrate tested DeskVM session work** (`d31e683`, `d2b712d`): land the Dev 12 menu bar
  and production relay with Craterline's maps, weapons, match rules, and shot log. Keep
  `main`'s Debian desktop default, session recovery, RAM and CPU defaults, and power fixes.
  Live testing found a rejoin snapshot could erase an already-received shop receipt and
  stall the next round. Preserve current-round receipts and cover the race with a regression
  test. Verified 21 Rust tests, 15 weapon tests, five combat UI tests, the game self-test,
  six loopback scenarios, both Dev 12 hosting orders, and three live reconnects after the
  fix. Checked the package and native menu in an isolated VM root. A guest launch was
  outside this integration check. The on-demand Debian experiment is tracked in Working now.
- **MacBook Air menu bar diagnosis** (`deskvm-menu-bar-fix`, ported from `8636d19`): register
  a square status item after AppKit finishes launching and keep Quick Launch progress in its
  panel. On macOS 26.6.2, `panel inspect` showed the installed item's window at `(0,-5)`
  after a Finder launch despite both DeskVM toggles being on. Cycling those entries and
  enabling Codex Computer Use alone had no effect. Enabling ChatGPT in Menu Bar settings
  moved the native window to `(1058,1073)` and it stayed there with Codex Computer Use off.
  Verified native menu-open callbacks, the local arm64 DMG, and 21 Rust tests. The system
  preference is machine-specific and the app never changes it.
- **Dev 12 integration**: combine the menu-bar identity verified in `a12fa14` with the
  production relay from Dev 10 and the Debian session recovery from `c71dcce`. Passed all
  21 Rust tests and the native macOS DMG package checks. The bundled app with the Dev 11
  identity registered a visible status item in an isolated VM root on the built-in display.
- **Craterline production relay** (`craterline-cloudflare-relay`): deployed Worker version
  `f6781c8c-104f-450f-a9a4-bd4c0254a9a4` with a SQLite-backed Durable Object per room.
  `cloudflare.config.ts` and `npm run deploy` use `cf` 1.1.0 for production, while `wrangler dev`
  uses `wrangler.toml` locally. The installed global `cf` 0.15 expects build output v0 and
  current Wrangler emits v1. Verified the repo's deploy dry run, HTTPS health, 8/8 local
  and 7/7 live protocol checks (short idle timeout tested locally). Four live game scenarios
  matched on 326 turns, including leaving, reconnecting after a cut, and rejoining a saved seat.
  `v0.1.1-dev.10` packages commit `93e9ea3`: 21 Rust tests passed, `tools/package-dmg.sh`
  verified the development build locally, and the bundled game contains the production URL.
  The production matches were headless Mac tests. The packaged game's guest UI was not exercised.
- **Status menu redesign + Debian auto-download**: the status item is one native menu, no
  popover. Order: Quick Launch (Firefox/Terminal/Craterline, plus a progress row while it
  works), then per VM (running first) a header `vm · Apps mode|Desktop|Stopped|Suspended`,
  up to 6 recent programs (`~/vms/.recent-apps`), **All Apps ▸**, and **Controls ▸**
  (Apps Mode checkmark, Show Desktop in Desktop mode, Suspend (tooltip says why when it
  cannot), Restart, Shut Down with ⌥ → Force Stop, Start When DeskVM Opens, Show in Library);
  stopped VMs get Start/Resume and the same Controls tail; then Open Library and Quit DeskVM.
  While Quick Launch downloads or boots, the status item's title shows `NN%`/`…` beside the
  icon (`status_panel::StatusItem::update`, driven by the library tick). Apps mode with no
  windows opens this menu (was the popover). The Debian template is no longer bundled
  (`DESKVM_DEBIAN_TEMPLATE` removed from build.sh/package-dmg.sh): `debian::fetch_image`
  curls `IMAGE_URL` (release `debian-template-1`, 1,248,722,944 bytes, sha256 in
  `IMAGE_SHA256`) to `~/vms/.cache/….part` with `-C -` resume, checks sha256, renames.
  Control socket: `quickmenu` dumps the menu; `panel status TITLE` runs a top-level item;
  `panel menu` opens it. The popover hooks (`panel click|select|app`) are gone.
- **Apps mode survives suspend and Restart; KDE Plasma by default on Debian**: suspending in
  Apps mode writes `suspended.apps` next to `suspended.vzvmsave`; the next start resumes
  without the desktop window and `apps::resume_pending` (library tick) re-enters Apps mode
  once the helper reconnects (verified: Firefox + Konsole back as Mac windows 3 s after
  resume). Restart (Pending::Restart) also keeps the mode. Debian VMs now get Plasma without
  a click: `ops::ensure_plasma` starts the existing background installer on first boot
  (once per run; failures wait for the Overview's retry) and, once installed, restarts the
  VM into it only when it is in Apps mode with no windows and no Quick Launch pending,
  otherwise at the next start. Verified the install (about 2 min on the fresh VM); the
  idle restart was not observed because a Firefox crash-reporter window stayed open.
  The night branch had Plasma as an opt-in Overview button, so a fresh Quick Launch VM came
  up in the bare KWin session ("why it comes without kde desktop?").
- **Quick Launch progress window + session comes back after logout**: the user clicked
  Craterline and waited a minute with nothing on screen. A small non-activating panel under
  the status icon (`status_panel::Hud`) now shows "Opening Craterline", the step
  (downloading N% / unpacking / starting debian / preparing the game / opening in debian)
  and elapsed m:ss, with Cancel (`Manager::cancel_quick_launch`). It closes when the VM's
  window count grows (20 s cap) or when Quick Launch fails (its alert says why). `quickmenu`
  prints it as `[progress window] …`. Verified a cold launch in an isolated root: unpack →
  start → game → Craterline window at ~18 s. Root cause of that wait: the guest's Plasma
  session had been logged out, greetd fell back to `agreety` on tty7, and the helper never
  reconnected (90 s, then the alert). Debian's greetd `default_session` is now
  deskvm-session as the user (cloud-init), and `ops::ensure_autologin` fixes existing VMs
  once per run and restarts greetd only when agreety is what runs.
- **Focus for opened programs + Open leaves Apps mode**: macOS (cooperative activation)
  refuses `activate()` from an app the user is not using, so a window arriving seconds after a
  menu click opened behind the terminal. `perform_action` now activates DeskVM at click time
  for Launch/OpenApp/Quick; if the window still arrives while another app is active, the
  progress window turns into "NAME is open · Behind the app you are using · Show" for 10 s
  (Show = `front_newest`). Programs from the VM sections (recents/All Apps) also get the
  progress window (`status_panel::expect_window`). Verified from the control socket (no user
  click, so activation is refused): "Konsole is open — Behind the app you are using". The Show
  click itself was not exercised from a tool. Second bug: the library's Open (and `start` on a
  running VM) showed the desktop window while Apps mode stayed on, so every program opened
  inside the VM also got a Mac window. `start_vm_with_desktop` now calls
  `apps::show_desktop` (Desktop mode) in that case; verified a program launched in the guest
  afterwards stayed inside it (0 Mac windows).
- **Fix: the 15:25 "session comes back after logout" change broke Debian VMs**: making the
  desktop session greetd's `default_session` runs it as greetd's *greeter*; when the session
  ended (18:08 guest time), greetd failed 6 times ("greeter exited without creating a
  session"), hit systemd's start limit and stayed dead, so every Quick Launch waited 90 s and
  failed. Never put the desktop session in `default_session`. Now: stock agreety greeter as
  default_session, `initial_session` runs `/usr/local/bin/deskvm-session-loop`
  (`debian::SESSION_LOOP`), which restarts deskvm-session inside the same login after a logout
  or crash (backs off to 30 s after 5 quick failures). `ops::ensure_autologin` now runs before
  the stats (without a session they can fail, which had skipped the repair), rewrites the
  loop and config when they differ, and when greetd failed or agreety runs it removes
  `/run/greetd.run` (greetd runs initial_session once per boot) and restarts greetd. Verified on
  the owner's VM: repaired by itself ("the desktop session had stopped: started it again"),
  then a Plasma logout (`qdbus6 org.kde.Shutdown /Shutdown org.kde.Shutdown.logout`) came back
  as a new session with the helper reconnected. Note: `systemctl stop greetd` does not end
  a running session (it only killed the loop): do not use it to simulate a dead session.
- **Stuck desktop in the progress window**: Quick Launch into a running VM whose helper has
  not connected for 30 s shows "<vm>'s desktop is not answering · m:ss [Restart VM]"
  (`Manager::restart_for_quick_launch`, deadline +150 s); the failure alert offers
  "Restart <vm>". Immediate Quick Launches (VM already connected) now get the progress
  window too (`apps::quick_launch` → `expect_window`). `panel hud` presses the progress
  window's button; `quickmenu` shows `[button]`. Verified in an isolated root: killed the
  session, Terminal → stuck at 0:30 → Restart VM → Konsole window ~11 s later. Show from the
  socket is not a user click, so activation was refused (expected); a real click is untested.
- `tools/restart.sh` waits for `stopped|suspended` (a saved VM reports `suspended`). An old
  instance blocked in an NSAlert (`runModal`) cannot quit (the quit is a default-mode
  performSelector); suspend its VMs over the socket, then SIGTERM it.
- **Debian with Plasma: 3 GB was too little, and Shut Down/Restart did nothing**: with Plasma
  (default since 2026-12-10) plus three Firefox windows the 3 GB guest had 87 MB free and
  Firefox froze. Quick Launch VMs are now 4 CPUs / 6 GB (`debian::QUICK_RESOURCES`); the
  owner's VM was raised the same way. Plasma takes logind's power-key inhibitor and ignores the
  key, so the VM's power button (DeskVM's Shut Down and Restart) was a no-op;
  `debian::POWER_KEY_CONF` (`HandlePowerKey=poweroff`, `PowerKeyIgnoreInhibited=yes`) is written
  by install-plasma.sh and by `ops::ensure_autologin` for existing VMs, then
  `systemctl reload systemd-logind`. Verified: after the drop-in, Controls › Restart rebooted
  the owner's VM into 4 CPUs / 5.9 GB with Plasma and the session loop.
- **Plasma 5.27 (Ubuntu) Apps mode** (`a8a1c06`, `6285fa2`): at 2x the pictures come from
  ScreenShot2 window captures fired by KWin's `damaged` signal through the script (one call in
  flight per window, 30 fps cap) instead of a 1x stream used as a change signal; a 1 fps stream
  stays for the cursor only, and its 1x cursor is pixel-doubled to the host scale. Xwayland
  windows get their content rect from `xwininfo` (5.27 scripts report the whole frame).
  Verified on an Ubuntu test VM (deleted): Konsole sharp at 2x with the right content rect,
  xterm rect right; idle KWin ~1%; `top -d 0.1` in Konsole: KWin ~150% in Apps mode vs ~45% in
  Desktop mode (each change is a full 2x window capture; Plasma 6 needs no captures, ~76% both).
  1x Mac screen: cursor 32 px box at 1x as expected.
- **Craterline combat feedback and shot log** (`78f254b`): move weapon and shot feedback away
  from the ground and clear visible equipment and crew labels. Keep six settled shots per
  round, including shots made by CPUs and remote crews. Verify feedback on both screen edges,
  a high tank with a parachute, on-screen damage numbers and authoritative online results.
  Four focused UI tests, 15 weapon tests, the complete offline self-test on macOS and Debian,
  and six loopback multiplayer scenarios with 413 matching turn digests passed. Built and
  checked the ad hoc DMG. Launched the packaged game through Quick Launch on a fresh Debian VM,
  checked SSH and the low-tank scene in Apps Mode, and opened and closed the log in the Mac
  window. The development build is local.
- **Craterline fields, weapons, and match rules** (`9130c9f`): add Glass Basin, Twin Summits and
  Tidal Steps, Sunburst's crater, shockwaves and smoke, Pinwheel's impact fragments and Rampart
  dirt cover. Add Wrap to local setup and compatible lobbies, and Endless and uncapped finite
  round counts. Use the Scorched Earth 1.5 shareware executable's option strings and bundled
  manual as research. Verified 15 focused tests, the four-round self-test on macOS and from the
  installed Debian game, all six loopback multiplayer scenarios, a full 13-round match with
  200 matching turn digests, and the local Endless transition into round 14. Built and verified
  the development DMG and launched the bundled game as a Mac window from a fresh Debian VM.
- **Direct status menu shortcuts** (`e1ff3d1`): the native `NSStatusItem` menu puts
  Firefox, Terminal and Craterline first, followed by VM Controls and Open Library.
  The status item keeps its menu bar position with an autosave name. Within VM Controls
  the three card icons sit next to their labels with room above and below. From the
  compact DMG, verified all three native menu actions produced live Mac app windows,
  the Terminal action still worked with the library closed, and VM Controls opened
  from the status menu with visibly centered icons. All 21 Rust tests passed.
- **Menu bar panel** (`153dbfc`): the status icon opens an AppKit popover with Debian
  shortcuts, a VM picker, power and mode controls, and installed guest apps. It shares
  the existing VMs menu's actions and keeps the VM list and status up to date while open.
  From the packaged arm64 build, verified selecting a Debian VM and leaving the other VM
  stopped, Firefox, Konsole, Dolphin and Craterline with live Mac windows, switching Apps
  and Desktop modes, and graceful shutdown. Verified the installed-app picker by clicking
  Konsole in the visible macOS popover. All 21 Rust tests passed.
- **DMG CLI setup** (`fca54c2`): **VMs → Install Terminal Command** links the installed
  app into `~/.local/bin` and adds it to zsh or Bash startup when needed. An existing
  command is kept. The SSH field uses the quoted executable path. Verified the signed
  compact DMG, the menu action in an isolated app, login with clean zsh and Bash homes,
  repeat installs, an existing-command collision, and rejection from the mounted disk
  image. Ran the exact Overview SSH command from an app path with spaces and an apostrophe
  while DeskVM was absent from PATH. All 21 Rust tests passed.
- **Retina desktop size** (`bcaa121`): a new 1280×800-point window now boots with a
  2560×1600 scanout in Sharp. Apply scale as soon as KWin exposes the output. On a resize,
  KScreen may keep the old mode first in its preferred list, so match the virtual DRM
  connector's current dimensions. Verified a fresh Debian guest reached 2560×1600 at 2×,
  and Plasma followed 1152×720, 1300×752 and 960×620 point windows at 2×. Upgraded the
  live Debian guest's display service without restarting it and checked 2960×1824 at 2×.
  All 21 Rust tests passed. Other distributions were not booted for this change.
- **Optional Plasma and Fast app rendering** (`36ba896`): the Debian Overview can install
  a minimal Plasma Wayland session from the Debian repository and restart into it with the
  existing greetd autologin and standalone KWin fallback. Keep the template unchanged.
  Installed about 142 MB of packages that add 434 MB on the guest disk. Verified the Plasma
  panel, System Settings, Wayland session and DeskVM display and Apps services after a
  reboot of an existing Debian guest. Guard both the Debian Waybar systemd unit and the two
  DeskVM launcher units, since systemd still starts a skipped unit's dependencies. Confirmed
  Fast Quick Launch sends a 793×423 guest surface to the 793×423-point Mac window and that
  Konsole's content fills it on a Retina Mac. All 21 Rust tests and compact arm64 DMG passed.
- **Craterline sampled combat effects** (`913f95a`): the owner reported that the same
  audio fixture sounded similar directly on the Mac and through Debian. Added six edited
  CC0 recordings, credited in the game package, and set the game mixer to 48 kHz stereo.
  Built and verified the compact arm64 DMG, launched its game in an isolated Debian VM,
  matched all six installed files by SHA-256 and loaded and played each event with SDL's
  dummy output. The four-round self-test and missing-file fallback passed. The updated
  recordings still need the owner's listening feedback.
- **Firefox scrolling**: a local text-and-graphics page in Debian 13 used the same
  1332×871-point Firefox window on the same 2-vCPU guest in both modes. At 2× scale,
  Firefox's timed `requestAnimationFrame` scroll ran at about 10 updates/s in Apps Mode
  and 13–15 in Desktop. Apps Mode transferred 116–126 MB/s over the measurement interval.
  At 1× scale the same-size window reached about 33 updates/s in both modes. These are
  browser callback rates for this test page. The owner's display settings were kept.
- **Audio after a pause**: the owner's installed build produced an opening click and then
  went quiet. A 760 Hz diagnostic still reached the guest's playback monitor. Keep the
  Mac hardware queue fed while the guest is silent and refill a small PCM buffer before
  resuming playback. The owner heard both beeps through the buffered route and a game
  explosion in the sound test. Reworked Craterline's firing, impact, bounce and landing
  samples to carry more energy in the midrange.
- **Linux playback and Craterline refresh** (`7d48aa5`, `5bf2c5e`, `b6bd146`): the
  owner's Mac played a native tone but was silent on the VirtIO tone. A transient PipeWire
  playback sink now sends stereo PCM through DeskVM's existing guest SSH session and plays
  directly on the default Mac output. The owner heard the two-tone test. Verified Firefox
  streaming to Mac Speakers on an isolated Debian VM, the running host Core Audio stream,
  and on/off switching without a restart. Native playback was not checked on Ubuntu or Fedora.
  Craterline samples pixel-art skies and draws the latest shot trail (V toggles it). A Mac
  app window opened too large for the Linux work area could swallow clicks near the bottom.
  Limit its initial size and pass clicks through after closing the crew name editor. Verified
  a click from the active editor starts round one in the final Mac window, and all four
  self-test rounds passed.
- **DeskVM development preview** (`v0.1.1-dev.1`, `722e739`): published the ad hoc Apple silicon
  DMG with the bundled Debian image. The release tag resolves to the build commit. Both uploaded
  SHA-256 digests match the local files.
- **Craterline arsenal and target ranges** (`5b73f8e`, `9e0f6d6`, `bea2161`): Comet dives at
  the apex, Echo Bell bursts twice, Faultline cuts a trench, and Prism Ward shields friendly
  crews. The selectable weapon chip displays the equipped icon and opens the Arsenal with E.
  Arrows or hover preview the focus, Enter or click equips, and the aim guide previews Comet
  and Needle Beam using their flight logic. Added damage and shield cues, shot results, three
  target courses, and a four-row Supply Depot. Verified the four-round game self-test, nine
  focused weapon tests, six current-version relay scenarios covering 538 matched turn states,
  and an older client as host and joiner covering 26 matched turn states with classic ammo.
  Apple silicon QA checked Quick Launch, the picker, a Comet shot, stereo output at the
  guest VirtIO sink, and fractional scaling after a window resize. The Mac's physical
  speakers were not measured.
- **Craterline Quick Launch** (`04a1820`, `21a60bf`): open Craterline in a Mac window with
  VMs → Quick Launch. Create the Debian Quick Apps VM when necessary and hold its game launch
  until the bundle's version is installed. Render the title before building the demo and start
  the audio mixer on the first effect. The Teams value fits between the drawn arrows, and M
  shows the game mute state. Verified from an empty VM root on Apple silicon: 21.94 s to the
  first rendered game window, 0.48 s to reopen it on the running VM, Teams screenshot, Practice
  input, and nonzero 48 kHz stereo PCM captured at the game VM's active VirtIO output. Also
  verified all 20 Rust tests, the four-round offline game suite, a two-player loopback round,
  and the developer DMG checksum. Physical speaker output was not measured.
- **Default Cloudflare WARP and Debian desktop** (`a6a48ad`): new VMs detect the bundled
  `deskvm-net`; migrate existing macOS NAT VMs from Network while preserving their guest
  address and disk. WARP DNS handles all record types through the tunnel, and external ICMP
  does not use the host directly. Added a separate Quick Launch submenu and a small Debian
  desktop with Waybar, swaybg, and Fuzzel. Verified migration and SSH on the isolated builder,
  a fresh bundled Debian VM with `warp=on`, a tunneled TXT response, the two Mac app windows,
  Desktop mode, and the background installation on an older Debian template. All 20 Rust
  tests and the Go networking tests passed. Other providers' account sign-in was not tested.

### 2026-12-09
- **Debian 13 Quick Apps** (`e33d410`, `8b8cd40`): a 1.24 GB ARM64 template with standalone KWin,
  Firefox ESR, Konsole, Dolphin, and preinstalled Craterline dependencies. Existing DeskVM
  Apps mode presents them in Mac windows without boot-time package installation. A new VM
  rendered Konsole 21.6 s after Quick Launch, then Firefox in 2.1 s, followed by Dolphin and
  Craterline. An additional VM's disk cloned in 0.33 s with a separate VM identity. Verified
  SSH, the active VirtIO stereo sink, 20 Rust tests, and the developer DMG. A Developer ID
  and Apple notarization are still required for a signed GitHub release.
- **Template disk cache** (`28e3d02`, integrated in `0233b52` and `8d31743`): reuse the existing
  APFS copy helper for cached pristine disks. Serialize cache preparation and cloning across CLI
  and GUI processes, refresh an updated source, and use direct conversion if the cache is
  unavailable. Verified a signed native build and 20 Rust tests. Created three Debian VMs from
  the same 1.1 GB image. The initial creation took 10.97 s, and two warm creations took 0.31 s
  each, including separate VM identities and disks at 12 and 18 GiB. These measure creation
  through the CLI before boot. The release check covers app launch from the packaged image.
- **VirtIO sound recovery** (`13f1667`): the Apple silicon MacBook Air's Ubuntu guest had a
  VirtIO audio device but no driver after a partial cloud-init run. Installed its signed
  matching package and loaded the module without restarting. The game's existing stream moved
  from Dummy Output to the real 48 kHz stereo PCM device and its hardware pointer advanced.
  Ubuntu's installer now retries the generic kernel and PipeWire packages with the desktop.
  Fedora retries with the current complete kernel when it cannot install the running
  kernel's sound modules. The Mac monitor checks existing guests after setup and can install
  the running kernel's module on Ubuntu and Fedora. Verified the signed build, 17 Rust tests,
  six mock audio recovery cases, and the Fedora ARM64 module in the official package header.
  Physical speaker output and a fresh Fedora boot were not tested.
- **Craterline practice and menu layout** (`e601f20`): keep selector values between their arrows,
  preview terrain in setup and practice with three targets, wind controls, full aim arc and last
  shot recall. Precompute background gradients and vectorize dirt settling. Verified the menu
  screenshot, headless self-tests on macOS and Ubuntu, six local multiplayer scenarios, and
  exact output hashes across 138 backgrounds and 1,516 terrain checkpoints. Paired Ubuntu
  medians improved 15–24% for backgrounds and 56% for 30 dirt-settling steps.
- **Apps mode: open menus no longer change their window's picture.** KWin draws a window's
  popups into its stream, which grows to hold them (Firefox ☰ menu: 1280x843 → 1280x902), and
  the crop found no matching rect, so the whole stream went out (a menu above or left of the
  window would have shifted the picture). The store now knows the union of its popups' rects
  and crops the window out of the larger stream. Verified: Firefox with the menu open stays
  2560x1686 px; the menu is its own child window at the right place.
- **VM creation on stock macOS** (`785fab5`): the `v0.1.0` bundle failed creating Ubuntu and
  Fedora because system `openssl passwd` rejects `-6`. Generate the same Linux-compatible
  SHA-512-crypt hash in Rust and clear creation state before surfacing errors. Built the
  development DMG and ran 17 Rust tests. Created Ubuntu and Fedora from the bundled app with
  only system directories on `PATH` and validated both cloud-init hashes against OpenSSL 3.
  The fix is ready for the next release. The original `v0.1.0` release can create a VM via its
  CLI with OpenSSL 3 on `PATH` for that invocation.
- **Apps mode: the guest screen fits any Mac window.** The guest display stayed at the hidden
  desktop window's size (1280x800 pt), so a bigger Mac app window (zoom, full screen, a drag)
  reached past the guest screen or under the Plasma panel, where input cannot reach it. Apps mode
  now sizes the display to the largest Mac screen plus 80 pt for the panel (`fit_display`,
  `apps_display_target`; not saved as the boot size); Desktop mode goes back to the window size.
  Verified: 1512x982 Mac screen → guest 3024x2124 px at scale 2, back to 2560x1600 in Desktop
  mode, again in Apps mode; a 1500x843 app window fits the guest work area.
- **Apps mode: an app minimizing its own window no longer loses it.** A guest-side minimize
  (a GTK app's title-bar button) unannounced the window, so its Mac window vanished until the
  next mode switch. Now the guest sends WindowMinimize (type 12) and restores the KDE window;
  the Mac window goes to the Dock. Verified with a KWin-script minimize: Mac `(minimized)`,
  guest restored, frames still arriving.
- **Apps mode: Mac windows follow guest size changes.** Nothing told the Mac when a guest window
  changed size by itself (app resizes, KWin moves, a Configure not followed), so the Mac window
  kept its size and stretched the picture (seen once: a shrink KWin did not apply). New
  WindowSize (type 11) with a Configure count so stale reports are dropped. Verified on the
  Fedora test VM: a KWin-side resize to 640x420 frame → Mac 640x392, top-left kept; 5 rapid Mac
  resizes end at the last one, no stray reports; grow/shrink cycles 6/6. After a reconnect the guest kept its Configure count while the new Mac
  window started at 0, so reports were dropped (Firefox shown 1280x754 of 843): the count now
  resets on announce; a window grown by the guest is kept on screen. Also checked with the
  new hooks: right-click menu as a child window at the click point, Configure dialog (Ctrl+Shift+,)
  centred and key, closed by Escape and by close request, second Konsole window cascaded and
  key, guest-side close removes the Mac window.
- **Notarized DMG packaging** (`d3f7427` and follow-up): release builds require Developer ID
  signing with Hardened Runtime, an accepted Apple submission, a stapled ticket and Gatekeeper
  checks. Signing credentials stay in Keychain and GitHub Actions builds development artifacts.
  Verified the development DMG, 16 Rust tests, Go tests and actionlint. Missing credentials and
  a simulated notary rejection stop packaging. The `v0.1.1` tag is pending Apple credentials and
  the first real notarization submission.
- **Apps mode: real guest cursors.** The window streams ask for the cursor as PipeWire
  metadata (pointer mode 4, SPA_META_Cursor); the guest sends each new image as CursorImage
  (type 10, BGRA, deduped by hash, resent after a reconnect) and the Mac makes an NSCursor
  (pixels / HostHello scale), shown while the pointer is over that VM's windows (move/enter),
  arrow again on exit. Verified on a Fedora 43 / Plasma 6 test VM with `point` + `cursor`:
  I-beam over the terminal (hot 16.5,15.5 pt), arrow over the toolbar (hot 4,4 pt, 20 pt
  tall, size-24 Breeze), again after a suspend/resume. Plasma 5.27 cursor scale not checked yet.
- **Apple silicon DMG releases** (`cd1fc11`, tag `v0.1.0`): `tools/package-dmg.sh` builds and
  verifies the DMG and `.github/workflows/macos-release.yml` builds branch artifacts and publishes
  tagged prereleases. Rust and Go tests and actionlint passed locally. GitHub reported Apple
  silicon runner capacity delays, so the queued run was canceled and the local image published
  to the same tag. Re-downloaded the released DMG, checked its SHA-256, mounted it, verified the
  app signature, and opened the library window with an isolated `DESKVM_ROOT`. The app answered
  `list` and quit. Guest boot and SSH were outside this packaging check.
- **Fedora re-check + leaks fixed** (fresh Fedora test VMs, `DESKVM_ROOT=~/vms-fedt`, deleted):
  Plasma 6 Apps mode unchanged (Konsole `surface 1822x1104 px`), no failed units, Rosetta
  registered (bin_t mount). Installers (certs, games, apps) fired in the window between the
  end of the install and the reboot and were cut ("exit status 255"); now they wait for
  `firstboot::settling` to end (install seen, desktop not ready yet). Verified on a third
  fresh VM: all three ran after "desktop ready", none cut. EventTap crash reports (48 so far)
  came with full screen/mode switches: `layout()` set capturesSystemKeys on every layout; now
  only on a change; 3 full-screen cycles + an Apps-mode round trip: no new report. A forced
  stop (`kill`, quit deadline) never ran `after_stop` (VZ sends no delegate call for a stop it
  was asked for), so deskvm-net outlived the VM; the stop completion now runs it, and
  deskvm-net exits by itself 2 s after deskvm is gone (verified). Scripted `start` with an
  error logs it and answers instead of a modal (a `cargo build` binary is unsigned: "no
  com.apple.security.virtualization entitlement"; use `./build.sh` for anything that runs VMs).
- **GPU research spike** (branch `gpu-spike`): `docs/GPU.md` compares VZ as is, an own
  virtio-gpu as a VZ custom device (macOS 27), libkrun and QEMU, with versions, dates and
  sources. Nothing built, installed or run; findings come from Apple's docs, the projects'
  source and release data. Left: the device probe described there.
- **`mode NAME apps` from a script no longer opens a modal** when the guest agent is not
  connected (it blocked the control socket until clicked); it answers "not available yet".
  Verified with the installed app (fed stopped): answer in 14 ms.
- **gVisor security request** `done (2026-12-09)`: deskvm-net uses only gVisor's netstack
  (`pkg/tcpip`). Updated from v0.0.0-20260915211658 to `gvisor.dev/gvisor
  v0.0.0-20261203234649-79e94b173005`, the go-branch build of release-20261130.0 (first release with
  the systrap/DirectFS escape-chain fixes; the escape code is not compiled in either way). Curation
  waiver #152 approved. The release tag's main-branch commit (v0.0.0-20261201001855-9ad4efe6c12e)
  does not build as a Go module (Bazel templates clash); always use the go-branch build.
  release-20261207.2 (v0.0.0-20261209100924-541f1178b41f) is flagged by Artifactory's
  "Malicious package" policy: do not use it. Built, `go test ./...` passes, installed.
- **Craterline rejoin + turn timer** (branch `craterline-rejoin`; relay unchanged). Rejoin:
  `net.Connection` reports the close code; `Session` reconnects with the same id (0.5, 1, 2, 4,
  8, 10 s… for 120 s, then plays on alone; not after 4000/4001/404/409) and freezes its game
  meanwhile ("Connection lost / Reconnecting"). Back on the relay it sends `status {sync}`;
  others answer with their own `status`, keep its seat on the computer, and the leader (lowest
  live id) sends `welcome` (seats, cfg, round, history, players, flags, timeouts, shopped,
  battle seed/style/tod/weather + `capture` at turn n) at the next turn boundary or between
  rounds; the returner rebuilds the match from it. If nobody live is left (relay restart), the
  lowest returning id with a game goes on (`selfsync`) and welcomes the rest. The seat is saved
  in `~/.local/share/craterline/online.json` (`store.save_online`, refreshed every 30 s, cleared
  when the match ends); Play Online shows "Rejoin <CODE>" for an hour (typing the same code also
  rejoins). `settled()` now prefers a result that already arrived over the leader's own (a
  shooter that drops right after sending it). Timer: host picks 20/45/90 s/off (default 45);
  countdown pill under the HUD + the HUD's coloured line runs down, for everyone. The player's
  own machine yields at 0 (`idle {r,n,seat}`), then the leader fires a computer shot (chosen over
  a skip: same path as dropped seats, and it never hands an AFK player a free turn); the leader
  yields for a silent machine 20 s late. Two timeouts in a row → `away` ("You're away" bar);
  a key or click sends `active`, the leader returns the seat at the next turn (`seat`). Shopping
  limit 40/60/90 s (auto Ready; the leader starts 20 s later without a silent shopper).
  Verified in fed: `--selftest` passes (new `online_rejoin` screen); `tools/online_test.py` two
  full runs, all 6 scenarios pass each time (1, 2 as before; a: the leader's link cut mid-game,
  welcomed back, its welcome digest equals the leader's; b: a crew quits via the pause menu, a
  new process rejoins from the saved seat and plays to the end; c: 2 s turns, idle crew times
  out twice, away, computer shot, key press, seat back, own shots after; d: relay killed and
  restarted, everyone reconnects, one `selfsync`, others welcomed), every turn digest seen by two
  machines equal. Screens checked from headless PNGs: Rejoin button, lobby Turn time row, both
  clocks (0:20 and urgent 0:02), away bar, Connection lost overlay, Rejoining screen, shop
  READY IN. Not verified: `wrangler dev` / a deployed Worker (relay code unchanged, so its
  tests were not rerun), two humans on real screens, a real network blip (cut via socket
  shutdown), the Ubuntu VM.

- **Apps mode on Ubuntu 24.04 (Plasma 5.27 Wayland)**, branch `coherence-ubuntu`. Fixes:
  (1) window streams stall after a resize: pause/resume our side so KWin 5.27 streams again
  (`Ev::Renegotiated`, `Win::kick`); (2) 1× pictures: `shot.rs`, ScreenShot2 `CaptureWindow`
  at native resolution, triggered by the stream; (3) first-install progress never showed
  (`GUEST_SCRIPT` exit status, see Gotchas); (4) with progress working, certs/games/apps
  installers started during the install and were cut by its sshd restart: the monitor now runs
  them only once the first install is over. KDE scale 2 and Firefox started from KDE (snap)
  already worked on a fresh VM; the earlier failures came from the hand-converted test VM.
  Verified in two fresh VMs (`DESKVM_ROOT=~/vms-ubu`, `--distro ubuntu`, both deleted):
  first install 14-15 min; with fix (3) the status showed every step ("downloading packages,
  350 of 880, 22%") from 5 s after start; `ensure_apps` built and installed the agent by itself
  in 3 min 49 s (first VM) and 5 min 7 s (second, with fixes, after games) after the desktop;
  `deskvm-display` set scale 2 at 2560×1600. Fix (4) built and unit-tested, not watched live. `tools/fake_host.py` 25/25: Konsole first Frame 1560×1000 px for 780×500 pt,
  Firefox 2560×1512, Configure 1000×700 → 2000×1400 in 0.55 s, six Configure resizes in a row
  each followed by typing (all 2× frames), typing loads the page, scroll, menu kind 2 at
  (499,232), clipboard both ways + no echo, Ctrl+C, SetMode 0/1, snap Firefox from
  `kioclient exec` appears in 4.9 s, CloseRequest. Traffic/CPU: idle 0 frames, agent 0%,
  KWin 1%; typing in Firefox 1.25 MB/frame (URL dropdown), agent 5%, KWin 256%; scrolling
  4 MB/frame, KWin 195%. PNGs checked: text sharp at 2×. Real Mac side: `mode ubu apps`,
  `app ubu konsole` → `apps ubu` shows `surface 1560x1000 px`, Firefox `2560x1512 px`; on the
  second fresh VM (agent from `ensure_apps`) Konsole `911x524` → `surface 1822x1048 px`.
  Craterline (Xwayland) came at 2560×1456 for a 1280×756 window: Xwayland client rect on 5.27
  is still off.
  Fedora: not re-tested live (fed was shut down).
- **deskvm-coherence**, Apps mode guest agent (merged to main; installed by `ensure_apps`). Every KDE window, including ones opened inside KDE, is a
  Mac window: KWin script → D-Bus (windows, stacking, commands), zkde_screencast per window →
  PipeWire SHM → diff → Frame, fake input, data-control clipboard, Launch via `systemd-run
  --user --scope`. Wire protocol v2 (WindowNew parent/x/y/kind, WindowMove, Clipboard, SetMode).
  Verified in a throwaway Fedora 43 VM (`DESKVM_ROOT=~/vms-coh`, VM `coh`, Plasma 6.7.6; deleted afterwards) with
  `tools/fake_host.py` over TCP, 25/25: Konsole and Firefox stream with titles, typing a URL
  loads the page, scroll, Configure 1000×700 (also from maximized), right-click menu as kind 2
  with parent and position, Konsole settings as kind 1 with
  parent, a tooltip as kind 2, clipboard both ways with no echo, Ctrl+C in Firefox reaches the
  host, SetMode 0/1, Firefox started from KDE (`kioclient exec`) appears, CloseRequest; PNGs
  checked by eye. Locked screen + SetMode 1 → unlocked and typing works. Traffic: idle 0;
  Konsole typing ~4.6 KB/frame; Firefox URL typing ~0.9 MB/frame (dropdown); scrolling a
  2000×1400 px page 2–4 MB/frame. CPU: agent 0% idle, 3–11% busy; KWin 1% idle, ~290% while
  scrolling with streams vs ~140% without (llvmpipe renders each stream). Ubuntu 24.04 (Plasma
  5.27 Wayland, VM `ubu`, since deleted by the owner): builds with apt `rustc-1.97`, KWin 5.27
  authorizes both interfaces the same way, clipboard both ways, mode switch, typing and the
  page load, a right-click menu (kind 2, parent, 500,233) passed; resize/scroll frames after a
  resize and the KDE-launched Firefox did not (see Backlog).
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
- First install made visible, safe on failure, Ubuntu KDE on Wayland (branch
  `first-install-progress`). New `src/firstboot.rs`; small hooks in `ops.rs` (stats script,
  ControlMaster), `library.rs` (sidebar, header, Overview "First setup" + Retry, `status`,
  `dump NAME` dumps a VM window, `retry-install NAME`), `main.rs` (`mod`, 3 lines in `tick`,
  cloud-init). Verified live on a throwaway Ubuntu VM (`DESKVM_ROOT=~/vms-test`, deleted after):
  overlay + status bar + Overview showed each step (base system, downloading, unpacking/setting up
  N of 880, %) for the 12-minute install, then "Desktop ready" after the reboot; one logind
  session for all polls, `ShowStatus=no`; tty ssh through the shared connection; Craterline
  installed through it. After the install: session Type=wayland (plasmawayland), scale 2,
  `resize-vm` → desktop 1000x700 logical, virtio-snd card + PipeWire sink, NetworkManager owns
  eth0, DNS + HTTP out. Simulated failure (marker) → "Desktop install failed — see Logs",
  overlay, Retry button (`dump`); `retry-install` ran the unit, rebooted, "Desktop ready". Shut
  down hung on Wayland → logind drop-in, verified after a reboot. Not verified: a real apt
  failure, clicking the overlay (no mouse; `hitTest`/`mouseDown` untested), Fedora live (its
  generated user-data diffed against the old one: only the intended changes; YAML checked with
  ruby), GNOME, sound actually audible, the apt "unpacking" label fix live (unit-tested).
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
