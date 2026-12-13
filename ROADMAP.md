# deskvm roadmap

[Local templates and instance values](docs/WORKSPACE-MANIFEST.md) are part of the open source workflow. [Track verification](WORK.md).

**Local delivery.** The [workspace model](docs/WORKSPACES.md) separates reusable definitions from instances. The Mac app, declarative files and chat share this language. A central catalog, group assignments and independent approvals require a separate design and remain deferred.

[Delivery board](WORK.md) · Requests, acceptance checks and remaining work

DeskVM runs Linux workspaces on Apple silicon Macs. The [workspace roadmap](docs/WORKSPACE-ROADMAP.md) tracks what a person or agent can do today, the tests still needed and the proposed [organization service](docs/CLOUD-DESIGN.md). The platform comparison below records the original desktop roadmap.

## Personal workspaces and shared access

[Local profiles](docs/WORKSPACE-PROFILES.md), [chat onboarding](docs/AGENT-START.md), [personal vaults](docs/PERSONAL-VAULTS.md) and [self-hosted checks](integrations/access/README.md) work without a DeskVM cloud account. The optional service can ask for employee consent before owner approval of a delegated check. Team assignment and broader policies remain proposals.

## Development workspaces

Current work covers a shared workspace list, [local vault activation](docs/LOCAL-VAULT.md), [Direct delivery](docs/DIRECT.md) and [local Brokered reads](docs/BROKERED.md). Owners can review per-run access and [share or compare setups](docs/PORTABLE-SETUPS.md).

The [local development flow](docs/DEVELOPMENT.md) covers one feature across several reviewed commits, approval of an exact HTTPS resource, and optional operator-run reads. Each new resource is requested at the step that needs it. Keep regular publishing in CI/CD.

A paired workspace can run an ordinary command with [on-demand tool access](docs/TOOL-ACCESS.md). A real Yarn Classic install passed with a synthetic package. Next, validate existing lockfiles, larger dependency graphs, revocation during use, caching and real staging sign-in with independent review. Keep connector choices in the environment. [Organization design](docs/CLOUD-DESIGN.md)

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

## Phase 3: agent sandboxes

A DeskVM guest is a candidate sandbox for an agent because
the network lives outside the guest. The VPN or tunnel runs on the Mac in `deskvm-net`, so
nothing the agent does as root inside can switch it off or route around it, and with the
tunnel down the guest has no internet. The goal: agents spawn sandboxes fast, drive them
through an API, and run unattended because the blast radius is a disposable VM.

An existing harness can call a disposable Debian VM over stdio MCP or CLI for a self-contained command. If a task needs project files, further tool calls on the same state, or a human handoff, the harness pairs with the Mac library and acquires a retained workspace before starting. Offline is the default. Activity can approve one guest HTTPS GET through an owner-configured proxy. The Deep Agents adapter routes file and shell operations into the guest. Workspace Activity supports a human taking and returning command control. Preview a Git revision or working tree, start two VMs from its approved baseline, and export a reviewed patch. With the outbound feature present and Offline selected, 20 cached launches reached useful command output in 3.37 s p50 and 3.49 s p95 on an Apple M5 with 24 GiB RAM. In 20 paired launches both returned useful output in 3.74 s p50 and 3.96 s p95. The 256 KiB project had 64 files. The opt-in external-harness browser profile now preserves a Firefox window through an agent–human–agent transfer, rejects old controller input inside the guest and pauses agent observation during the human turn. One traced fresh workspace presented the interactive project page in 11.63 seconds. Collect repeated graphical samples before choosing a faster boot path. The native Activity actions and synthetic AppKit events now pass a real Firefox handoff fixture. Queue saturation releases held keys through an ordered recovery path. Physical Mac input and live shortcut focus need an unlocked-host acceptance pass.

On an Apple M5 with 24 GiB RAM, all 20 cached single launches and all 20 cached pairs confirmed the first click on the painted project page. The single-VM median was 6.37 s and p95 was 6.82 s. For both VMs in a pair the median was 6.79 s and p95 was 7.04 s. With the desktop image already available, runtime installation took 3.30 s once and the first launch without a cached raw disk took 10.91 s. Each VM had 2 vCPUs, 2 GiB RAM, a fresh Firefox profile and a 467-byte project. Timings exclude image download and model inference. The managed browser still exceeds the proposed two-second warm median target.

Retained workspaces are now available through the same MCP stdio adapter when a paired project is configured. Tools cover lifecycle, baseline forks, commands, files, Firefox input and observations, matching human decisions, and destination requests. Cancellation preserves the workspace and prevents an early canceled command from starting later. The MCP SDK tests exercised two chats, reverse-order handoffs, obsolete-answer rejection, multipart file cancellation, server restart, and owner-approved HTTPS. Normal personal suspend/resume now passes on the unlocked Mac; physical input remains an acceptance check.

**Native onboarding now available in the local preview.** Activity's **Add project…** reviews the actual Git root and captured files, applies CPU/RAM, file-access and duration limits, then creates a private local key and displays chat-bound MCP or Deep Agents settings. Saved connections can be inspected and revoked individually. Firefox requires the pinned runtime. Native controls, stale previews, short-policy defaults, reconnect and scoped revocation passed real-VM tests. Actual file-picker navigation remains an acceptance check. This pairs the external harness; installing an agent CLI inside the guest is optional.

The local comparison UI now reviews two existing independent copies against their identical approved baseline. It requires human control of both and exports only the selected captured patch. One-sided failures preserve the other result. Native creation and explicit chat adoption are now available in the local preview; broader retention and warm acceleration remain separate work. Live comparison needs capacity for both copies. For one-slot operation, a person can now keep each exact reviewed result before stopping its VM, then compare and export the two retained results. The local preview also supports parking and explicitly resuming the same offline VM under its original deadline.

**Shared agent capacity now available in the local preview.** Activity's **VM capacity…** sets one or two concurrent agent VMs and a total guest RAM budget (default half physical RAM, capped at 8 GiB). Retained requests queue in FIFO order, preserving their IDs and deadlines. Disposable calls use the same pool and yield to queued retained work. The budget is per library; personal VMs and host overhead are outside it. Queue time consumes the session lifetime. Native cancellation, expiry, revocation, RAM accounting, fork retries after source takeover, worker failure and broker restart passed the isolated real-VM fixture. A worker surviving the broker keeps its capacity reservation until it exits. A readiness timeout preserves the pending handle and does not cancel the request. Completing a command does not free a retained VM's slot.

**Native delegation is now available in the local preview.** Activity’s **New copies…** creates one or two human-controlled copies from a connection’s approved project baseline and policy. **Try on a copy…** preserves the source and shows its inherited deadline, network scope and command limits. Initial client workspace access is denied. **Offer to harness…** binds the selected connection, project, exact chat and control version; MCP or Deep Agents must explicitly accept before control is granted. Two acknowledged input fences precede the durable grant. Human commands/input cancel pending offers, and acceptance replay never re-grants control. Current files and browser state become available on acceptance, as the native consent explains. Revoking the selected connection ends its unadopted copies too. Native controls, two chats, held input, crash/retry and competing owner actions passed the isolated real-VM fixture.

**Follow a running command.** Retained MCP, Deep Agents and the structured CLI can stream separate stdout and stderr pages. Resume from a saved cursor after a client disconnect, or cancel the operation while keeping the VM available. A human takeover closes the old stream. [Usage and limits](docs/GUIDE.md#follow-a-long-command)

**Time for owner review.** Harnesses can set an earlier run or help deadline and leave a ready VM for its owner. A person can extend time within the original grant or keep the VM privately. Deletion still closes access and retires storage. [Deadlines and examples](docs/GUIDE.md#leave-time-for-a-person-to-finish) · [VM checks](tools/test_workspace_deadlines.py)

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

Start independent workspaces from fresh identities and copy-on-write template disks. In a
three-VM trial on Apple silicon, DeskVM restored a pre-existing process in the original VM
and a separate copy with the same machine identifier. VZ rejected the restore after changing
that identifier. Treat memory forks as an experiment until independent guest identity,
entropy, reconnects and window readiness pass. Measure from the tool request to its first
useful result, including preparation and policy activation.

The retained-worker startup profiler now separates image preparation, disk cloning,
VZ startup and restricted guest readiness, alongside the external useful-output and
Firefox-click endpoints. A five-launch diagnostic per kind found subsequent medians
of 3.34 s for commands and 6.56 s for Firefox, with no failed trials. Cached cloning
took milliseconds. These small samples do not replace the larger benchmarks above.
An opt-in pristine prepared command OS now moves static guest services out of each
launch while retaining per-launch policy, project import, fresh identity and
same-VM Park/Resume. Twenty alternating final-build trials per path measured a
single-command median of 3.31 → 1.99 s and both independent command copies at
3.42 → 2.02 s (prepared p95: 2.04 s single, 2.12 s pair). This includes removal
of a confirmed systemd mount-monitor delay. First preparation costs 13.29 s versus
5.34 s, so the ordinary path remains the default. New prepared clones also suppress
the generated SSH listeners that separate service masks did not cover. No running VM is
prewarmed, and Firefox and independent memory forks are not accelerated by this
change. See [prepared OS behavior and evidence](docs/PREPARED-COMMAND-OS.md) and
[boot correction and upgrade scope](docs/PREPARED-BOOT.md), alongside
[startup profiling](docs/STARTUP-PROFILING.md).

### Features, by value
1. **An existing harness uses DeskVM as a tool.** The harness keeps its conversation and model
   credentials. For a one-shot task it calls `run_in_vm(["uname", "-sm"])`. The CLI primitive
   `deskvm sandbox run -- uname -sm` creates and removes the guest and returns the command
   output and exit code. For work that spans multiple calls, the harness explicitly acquires
   a retained session for a project, runs file and command tools in Linux,
   then requests a person when the task needs a decision. Activity groups runs by project and
   VM and shows which agent or person holds control. The harness can return a run-specific
   link that opens its current Activity row after a fresh local access check.
   After the person finishes, the harness
   continues the same conversation against the same VM. Start with one local Deep Agents
   client. A guest-hosted agent CLI is an optional compatibility path. Personal VMs keep
   their own entry points. Disposable calls also appear in Activity. Each has a host-issued invocation ID, a caller derived from pairing, and an optional chat reference supplied by the harness. The owner can stop a single invocation. [LangChain sandbox backends](https://docs.langchain.com/oss/python/deepagents/sandboxes)
2. **Network as the boundary**: an allowlist for guest traffic (GitHub, package
   registries), fail-closed; a log of every connection the sandbox made; **ask to allow**: a new
   domain raises a Mac notification with Allow once / Always / Deny.
3. **Credentials for guest services.** Keep model calls and model credentials in the external
   harness. For a separately approved guest integration, bind any credential added by the
   host to its service, operation, run and expiry. A permitted authenticated request can
   still affect the service and belongs in the run history.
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
1. Measure baseline startup and test warm-fork compatibility alongside work on guest execution.
2. Ship one paired local harness against a policy-bound guest. Include Activity, same-window
   human handoff, reconnect, a scoped network decision and reviewed export.
3. Fork one captured project revision into independent workspaces and compare the results.
4. Use the same session contract through the structured CLI, MCP and Deep Agents.
   [Reusable templates and profiles](docs/WORKSPACE-TEMPLATES.md) now pin project files
   and guest versions, restrict resources and require fresh network approvals.

The competitor to watch is Apple's `container` (macOS 26): Linux containers in lightweight VMs
with sub-second start. deskvm wins on the full desktop, the network outside the guest and the
agent workflow, not on raw start time.

### Saved reviewed results

In the local development preview, **Review patch… → Keep reviewed result & stop…** preserves a specific captured project patch and provenance before retiring its VM. A person chooses retention from one hour to 30 days. **Saved results…** supports review, comparison, selected export and deletion after VM exit, expiry or harness revocation. This enables consecutive approaches with one VM slot. It deliberately preserves the displayed capture; later edits, installed packages, browser state and running processes are discarded as the native confirmation explains. Owner-only results are bounded to 32 and 64 MiB. Failed persistence keeps the VM running; retries do not recreate deleted/expired results. A normal personal Debian suspend/resume now passes on the unlocked Mac. Resumable parking is available in the local preview; automatic harness result retention remains follow-on work.

The development-gated checkpoint primitive now preserves the same offline command or browser VM across processes. It saves a matched memory/disk/EFI/identity set, validates disposable restore copies and reconnects Firefox under a fresh control fence. Failed attempts preserve the original. The probe also exposed a command-service teardown race: guarded connection retries now handle a close before dispatch without replaying partial writes or uncertain outcomes. The local preview now wires this into durable Park/Resume: a generation is consumed atomically at Ready, each resume gets fresh FIFO admission, cleanup and storage accounting wait for worker retirement, and Activity/MCP/Deep Agents expose explicit progress and cancellation. Pending human questions and original deadlines survive. A post-Ready crash cannot restore a consumed generation. [Parking journeys and lifecycle contract](docs/WORKSPACE-PARKING.md)
