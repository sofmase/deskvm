# DeskVM guide

[Share a setup](PORTABLE-SETUPS.md) with a colleague and review it against your own files. For a local vault, choose [Brokered](BROKERED.md) for authenticated GETs or [Direct](DIRECT.md) when a trusted command needs the value. Check **Run details → Access history…** to review local access decisions.

If release downloads require sign-in, [install the verified Debian image](DEBIAN-IMAGES.md) before first use.

**Start in Workspaces.** Open a dedicated app or view a run in the same list. Use the first-launch choices or **New Workspace…** to set up a [browser or terminal](PERSONAL-WORKSPACES.md), connect an [agent project](AGENT-START.md), enroll a [service check](../integrations/access/README.md) or browse [profiles](WORKSPACE-PROFILES.md). Choose **Virtual machines** for disks, networking and advanced settings.

Install and run personal VMs, configure connections and use the workspace tools from your own harness.

## Work from a chat

Choose **Settings → Agent connections → Install plugin…** to install for a supported chat app. Open a fresh chat and ask for the DeskVM handoff demo. The [native setup guide](AGENT-START.md) covers empty guests, local previews and sharing a reviewed commit. For other hosts, launch `deskvm mcp` once per conversation. See `deskvm capabilities` for the full list of controls and permissions.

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

A VPN on the Mac carries WARP's packets inside its own, often smaller ones. When the VM starts,
DeskVM sizes the tunnel to fit the Mac's route to the WARP server (the VM's `gvproxy.log` says
so), so pages do not stall on packets that are too big to pass. Restart the VM after connecting
a Mac VPN with a smaller MTU. DNS asks both of WARP's resolvers a moment apart. When a WARP path
stops answering, DeskVM starts a fresh session from a new local port within seconds, and tries
other WARP ports if that one gets no answer.

You can close the Mac's lid with VMs running. When the Mac wakes, DeskVM reconnects WARP and
WireGuard at once, and sets each VM's clock, which stands still while the Mac sleeps. Allow a few
seconds after the Mac's own Wi-Fi and VPN are back. Omarchy corrects its own clock.

### Omarchy Desktop pilot

Choose **Virtual machines → New VM → Omarchy · Desktop Pilot**. The first use downloads and verifies about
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
**Advanced → Virtual machines → New VM** in the Library. Both open the same menu with Firefox, Google Chrome, Terminal, Dolphin and Craterline at the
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
The packaged app prepares Firefox ESR offline for fresh browser VMs. Existing VMs and lean builds can install Firefox through Debian, as they do for Dolphin. Google Chrome Stable comes from Google's signed ARM64 repository and is
installed on first selection. Chrome Quick Launch uses a persistent DeskVM profile and an
automatically unlocked, encrypted keyring. Google's terms appear when that profile first opens.
An existing Chrome profile is available from the guest's application launcher. The VM's Chrome
keyring key lives on the Mac outside the guest disk and accompanies VM clones and exports.
You can install additional Debian software with APT from the terminal.
DeskVM caches `deskvm-debian13-desktop-v2-arm64.qcow2` in the VM root's `.cache`.
Each VM gets its own cloud-init identity, user, and SSH keys.
Dedicated apps and fresh Quick Launch VMs use [prepared app disks](PREPARED-APPS.md) on APFS. For ordinary Debian VM creation, DeskVM unpacks the Debian image into `.cache/template-disks-v1` on first use and clones that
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
checksum go in `target/release/`. To include the Apps mode agent that DeskVM installs in Debian
VMs, first run `./tools/build-debian-agent.sh VM DIR` with any running Debian 13 VM, then set
`DESKVM_DEBIAN_AGENT=DIR`. The script stops without it unless you set
`DESKVM_ALLOW_NO_DEBIAN_AGENT=1`; published releases always include it. This development build uses ad hoc signing. The **macOS DMG**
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
deskvm sandbox run [--light] [--json] [--timeout SECONDS] -- PROGRAM [ARG ...]
deskvm list | start | stop | kill | status | ip | ssh NAME
deskvm grow NAME GB               grow the disk (shuts down and restarts a running VM)
deskvm snapshot NAME [label] | snapshots NAME | restore NAME ID
deskvm clone NAME NEW
deskvm share NAME FOLDER [--ro] | unshare NAME SHARE
deskvm suspend NAME
deskvm display NAME sharp|fast
deskvm network NAME [off|warp|tailscale|cloudflare|wireguard] [--url URL] [--key KEY] [--conf FILE]
deskvm network NAME enable-private  switch an existing stopped NAT VM to private-capable networking
deskvm network NAME pause|resume  turn the private network off or on, at once
deskvm app NAME COMMAND…          run a guest app as its own Mac window (seamless apps, stage 1)
deskvm apps NAME                  list the guest app windows open on the Mac
deskvm certs | cert add FILE      CA certificates trusted in every VM (TLS inspection roots)
deskvm mode NAME apps|desktop     Apps mode hides the VM desktop (also ⌃⌘C, the Apps menu, the menu-bar icon)
deskvm quit
```

VMs live in `~/vms/<name>/` (`vm.conf`, `disk`, `efi-vars`, logs, snapshots).

### Run a command in a disposable workspace

A harness on the Mac can call `deskvm sandbox run -- uname -s` and receive `Linux`.
By default each call boots a fresh Debian disk with 2 CPUs and 2 GiB of memory. The command runs
as an unprivileged user in `/workspace`. DeskVM returns stdout, stderr, and the guest
exit code over vsock. The VM has no external network path, Mac folders, or clipboard.
Model credentials stay with the calling harness. Use an explicit shell argument for
shell syntax, for example `deskvm sandbox run -- sh -c 'echo hello > result && cat result'`.

Pass `--json` for a final UTF-8 text result with a unique `invocation_id`.
An `exited` result includes stdout, stderr and the guest's exit code. A
`runtime_error` result includes the failure reason. The plain CLI streams raw bytes.
The Python adapter in [deskvm_tool.py](../integrations/langchain/deskvm_tool.py) accepts
a trusted executable path and returns a LangChain tool. Register that tool with the
calling harness. Every invocation produces a ToolMessage carrying the original
tool-call ID and the complete DeskVM result in its artifact.

The Debian template downloads on first use. A command gets 60 seconds by default,
with an optional limit of 1–600 seconds and up to 16 MiB of output. DeskVM accepts
two concurrent sandbox VMs per VM root. On completion it removes the disposable
disk. A later call reclaims a slot left by an interrupted process. Runtime errors and
timeouts return 125. Choose a retained workspace whenever the command needs project files or a later tool call needs its changes. For example, `uname -sm` fits the disposable tool. Running a repository test once still needs an approved project baseline and the test dependencies.

### Light workspaces

For a short offline command, run `deskvm sandbox run --light -- uname -sm`. Each run gets one CPU, 1 GiB and an independent disk. A paired client keeps its file and time restrictions.

For a project, open **Settings → Agent connections → Add project…**. Under **Advanced… → Tools**, choose **Light · Commands** or **Light · Firefox on demand**. Automatic memory selects 1 GiB for Light and 2 GiB otherwise. Choose 2–4 GiB explicitly for a larger workload. Review the files and limits before granting access. An existing connection keeps its settings.

| Choose | What happens when the VM is ready |
| --- | --- |
| Light · Commands | Commands and file tools work. The VM has no display or browser pack. |
| Light · Firefox on demand | Commands and file tools work. The first **Open Firefox** or window observation starts Firefox inside the same VM. |
| Commands, files and Firefox | The VM waits for the Firefox window before announcing readiness. |

Install the [Firefox runtime](#share-a-local-firefox-preview-with-the-harness) before choosing either browser option. For CLI pairing, use an approved baseline with `index.html` and a policy file like this one.

```json
{"lightweight":true,"browser":true,"memory_gib":1,"cpus":2,"max_command_seconds":60,"max_ttl_seconds":3600}
```

An agent can edit the working copy and ask you to check the result. Choose **Take control**, then **Open Firefox**. Make your choice and return control. The agent needs a new lease and a fresh observation. Closing the viewer leaves the page in the guest. You can park before the first view or after Firefox has opened. A fork always starts from the reviewed project with a new identity and empty browser state.

Light works offline. The preview serves the project on guest loopback. No personal profile, vault or external browsing is connected. Use a separate connection for an approved HTTPS route. For everyday desktop apps or persistent sign-ins, keep using your personal workspace.

The first launch per image builds and verifies a clean Debian disk. Allow 10 GiB of free headroom for preparation in addition to the downloaded files. Command and browser caches are separate. The browser variant still downloads the pinned desktop base and attaches the verified read-only pack. Only the graphical session waits for the first view. Later launches clone the disk on APFS and still boot a fresh kernel. [How preparation works](PREPARED-COMMAND-OS.md)

### Use the disposable tool from an MCP harness

The native plugin includes `run_in_vm`. For the optional Python adapter, install the official Python MCP SDK on the Mac (`python3 -m pip install 'mcp==1.30.0'` in a dedicated environment). Configure the harness to launch [deskvm_mcp.py](../integrations/mcp/deskvm_mcp.py) over stdio. Set the Python path to that environment. The example uses the adapters bundled with DeskVM in Applications. Adjust both app paths if you installed it elsewhere.

```json
{
  "mcpServers": {
    "deskvm": {
      "command": "/path/to/venv/bin/python",
      "args": ["-B", "/Applications/deskvm.app/Contents/Resources/integrations/mcp/deskvm_mcp.py", "--binary", "/Applications/deskvm.app/Contents/MacOS/deskvm"]
    }
  }
}
```

The server offers `run_in_vm(argv, timeout)` to the local process that launches it. This stdio setup needs no listener or pairing key. Guest VMs boot offline and have no shared Mac directories. The calling harness receives the output and may pass it to its model provider. Ask the harness “What does `uname -sm` print on ARM Linux?” It receives an invocation ID, stdout, stderr and a guest exit status or a runtime error. It can cancel an active call. If the MCP server exits unexpectedly, DeskVM detects the closed control pipe and stops the disposable VM. Each output stream is capped at 8,192 characters in the MCP reply, with a truncation flag. Each call gets a fresh offline VM. For work that needs the same files or a human handoff across turns, choose a retained workspace before the first command.

**Navigate the Library.** Press ⌘1 for **Workspaces** and ⌘2 for **Virtual machines**. A link limited to one run hides the sidebar and disables these shortcuts. On an empty list choose a starting point directly. Once a workspace exists use **New Workspace…**. **Agent** opens connection review. Cancel to leave permissions unchanged.

**Respond to a request.** In **Workspaces → Needs attention**, choose **Review** on the matching run. Confirm the connection and run ID before deciding. Return with **‹ Workspaces** to keep your filter and page. **Settings → Activity → Live** shows open requests, tasks and one-off jobs. **Settings → Activity → History** holds ended runs and saved results. Use **Settings → Agent connections** to review or revoke access. Open **Advanced…** there for the browser runtime, VM capacity and storage limits. A chat link opens only its run until the owner explicitly leaves that view.

For named calls, pair the installed harness once and configure its adapter with the key file. Unpaired calls appear as **Unpaired local caller**. The Mac derives the caller identity from the key. A harness supplies the conversation reference. Two harnesses may use the same display name and call IDs.

```sh
deskvm workspace pair "Build agent" demo ./build-agent.key
python deskvm_mcp.py --binary /path/to/deskvm --client-key ./build-agent.key --conversation build-chat
```

A shared MCP server accepts a per-request conversation reference in `_meta["io.deskvm/conversation"]`. LangChain callers can use `make_run_in_vm(binary, client_key=key, conversation=chat)`. The model-facing schema remains `argv` and `timeout`. A paired disposable VM honors the client's CPU, RAM, workspace write, command timeout and lifetime limits. It starts offline with an empty workspace. Revoking its key stops live calls for that client. The local owner API accepts `{"action":"activity","include_disposable":true}` to return both workspaces and disposable calls. Its existing `{"action":"activity"}` response stays a list of retained sessions.


### Keep a workspace for an external harness

Open **Settings → Agent connections → Add project…** to pair a local harness with a reviewed Git project. Choose saved tracked files or `HEAD`, file access, CPU/RAM limits, and command and VM deadlines. The review shows the actual repository root and all included and skipped paths. A subfolder selection still captures the repository's tracked files. Unsaved editor changes and untracked files are excluded. If the files change before approval, DeskVM asks for a new review.

To keep a reusable starting point, select **Save template** in the review. Saving issues no key. To connect from the saved files, choose **Add project… → Use template…**, select a version and profile, then review the limits before granting access. The [template guide](WORKSPACE-TEMPLATES.md) covers restricted profiles, dependency hashes, one-use HTTPS approvals and removal.

After **Grant access**, choose **Connection settings…** for the key path and adapter arguments. Launch Python with `-B`, the displayed `mcp_script` path and `mcp_args`, replacing `YOUR_CHAT_ID` with the chat's stable ID. A server shared by several chats instead supplies `io.deskvm/conversation` metadata on each call. For Deep Agents, pass the binary, key path, project and chat ID to `Client(binary, key_file, project, conversation)`. **Settings…** reopens the configuration after an app restart. **Revoke…** invalidates that key and stops only its workspaces and disposable calls. New native connections are offline. Install the matching Firefox runtime from Activity before selecting browser tools.

CLI pairing remains available. The command creates a new owner-readable key file. Keep its path in the harness configuration.

```sh
deskvm workspace pair "My coding agent" demo ./demo.key
deskvm activity
```

For Deep Agents, install `deepagents` in the harness environment (tested with 0.7.49) and import [deskvm_backend.py](../integrations/langchain/deskvm_backend.py). Set `binary` and `key_file` to absolute paths. Save the acquisition ID with the conversation. Reusing it reconnects to the same run.

```python
from deepagents import create_deep_agent
from deskvm_backend import Client, DeskVMToolCalls

client = Client(binary, key_file, project="demo", conversation="chat-42")
workspace = client.acquire(request_id="chat-42-first-task")
agent = create_deep_agent(
    model=model, backend=workspace,
    middleware=[DeskVMToolCalls()], tools=[workspace.human_help_tool()],
)
```

Use `/workspace` for project files. Shell commands and file operations run inside Debian. The harness can supply bytes and retrieve results. File transfers support up to 4 MiB per file. The paired harness is trusted Mac software and can forward results to its model provider. Keep its local filesystem and command tools out of the workspace tool set.

A one-shot disk expires when its command exits. Acquire a retained workspace before issuing the first command that produces state you need to revisit.

### Retained workspaces over MCP

With the native plugin, call `acquire_workspace` directly and select a [source](AGENT-START.md#choosing-a-source). For a Mac-paired project choose [Use in chat…](WORKSPACES.md) or use the Python adapter below.

Add `--project` to the Python MCP server's trusted configuration to expose retained workspace tools. Keep `deskvm_mcp.py`, `deskvm_workspaces.py` and the common `deskvm_files.py` available to Python. The app supplies these files under `Contents/Resources/integrations/`. A source checkout also includes them in `integrations/`.

```sh
python -B /Applications/deskvm.app/Contents/Resources/integrations/mcp/deskvm_mcp.py \
  --binary /absolute/path/to/deskvm \
  --client-key /absolute/path/to/paired.key \
  --project demo --conversation chat-42
```

The owner pairs that project and policy before the harness starts. A server used by several chats can supply `io.deskvm/conversation` in each MCP call's metadata. The adapter checks that every workspace reference belongs to the configured project and requesting chat. Model-facing tools carry workspace references and operations. The trusted server configuration holds the key path and project.

Call `acquire_workspace` with a stable request ID and store `session` and `run`. Poll `workspace_status` through `queued` and `preparing`. Use the current `version` only when the phase is `ready` and the owner is `agent`. `execute_in_workspace`, file tools, browser tools and `ask_workspace_human` accept these fields as a `lease`. Reuse an operation ID with identical arguments to recover a recorded result. `cancel_workspace_command` requests cancellation of that command while retaining the guest. MCP cancellation notifications also cancel an active retained command. A cancellation that arrives before execution prevents that operation ID from starting later.

Use `report_workspace_task` when the harness can describe the task. The Library shows the agent, chat, VM, latest report and host-observed command separately. Reports can arrive while a guest command runs. Send a fresh revision at least once every two minutes while reporting live progress. After that interval DeskVM shows **Status unknown** and the last confirmed command result, when available. The Deep Agents adapter offers the same operation through `workspace.task_status_tool()`.

Start with revision 1. Each new report increments the revision by one. Replaying the same report is safe and preserves its original timestamp. For example, report `working` at revision 1, then `ready_for_review` at revision 2 with `review_revision=2`. A heartbeat at revision 3 can keep `review_revision=2`. A different result at revision 4 uses `review_revision=4` to alert the owner again. The menu bar identifies the request type and VM. Opening it brings that run into view. **Take control to review** starts a handoff. **Dismiss review notice** clears only that result’s notice. The owner must answer any separate question before a waiting agent can continue.

Present the `activity_url` from `ask_workspace_human` in the originating chat and yield that run. Poll `workspace_decision` for its request ID, saving `next_cursor`. Continue only when the outcome is `ready`, using the returned lease and decision. The adapter checks the answer's control version against the current workspace. A superseded answer supplies no lease. Re-observe the window before the next input.

Use `read_workspace_file` and `write_workspace_file` for base64 transfers up to 4 MiB under `/workspace`. Writes publish atomically. After cancellation, restart an upload with a new operation ID. The adapter attempts to remove its staging file under the current lease. If a takeover or library failure prevents cleanup, the remaining guest file can be reviewed before export or removed when the workspace ends. A lost response can be recovered using the original operation and bytes. An MCP process restart preserves retained sessions owned by the running library. Check their status and recorded result before retrying work. `release_workspace` ends access to the run and schedules its disk for deletion after required results have been reviewed and exported.

A person opens **Workspaces → Open or Review** in the Library or chooses a request from the DeskVM menu bar to find the conversation, take control, run a private guest command, and return a decision. The harness host can poll `workspace.status(after=cursor)` for events. A standalone `ask_human` tool call yields the graph. The host can use `workspace.await_decision(request_id)` to receive a fresh backend and the matching decision, then supply that backend, the prior messages, and the decision to the next graph turn in the same conversation. `workspace.release()` ends access and schedules disk deletion. When omitted, the VM lifetime is the smaller of 30 minutes and the paired limit. Omitted command timeouts also fit the paired limits (up to 60 seconds). Explicit values exceeding the grant are rejected. An app restart marks unfinished work as interrupted. A recorded command can be replayed while the run still permits access. A result with an unknown outcome requires inspection before retrying.


**Ended access and cleanup are separate.** Session status includes `cleanup_pending`. After End, release, expiry or revocation, a surviving worker or filesystem error can delay disk deletion. Activity shows **VM retirement or disk cleanup pending** while the broker retries. A successful End does not promise immediate capacity release. Workers keep their VM/RAM reservations until they exit. An upgrade from a build without per-workspace locks can defer legacy cleanup until this library's entire agent VM pool is idle. Saved project results keep their separate owner-selected retention.

### Leave time for a person to finish

Suppose an agent has ten minutes to prepare a change. You want the rest of the hour to try it in Firefox and save a patch. Pass these arguments to `acquire_workspace` on a connection that permits an hour.

```json
{"request_id":"receipt-preview","run_seconds":600,"ttl_seconds":3600}
```

The same options work on Deep Agents `Client.acquire`. The clocks start when the Library accepts the request, including time in the queue. Read the returned Unix timestamps. **Settings → Activity → Live** shows the corresponding local times and warns during the last minute.

| Deadline | What happens |
| --- | --- |
| `run_expires` | The harness loses control. DeskVM stops the managed agent command and closes its grants. You can still use a ready VM until deletion. |
| `help_expires` | Set `help_seconds` on `ask_workspace_human` to limit one question. If the question remains open at that time, the whole run stops, even if you have taken control. Returning a decision in time clears this deadline. |
| `expires` | Access ends and DeskVM retires the VM and its working disk. Exported files and independently saved reviews keep their own lifetimes. |

By default the VM lasts 30 minutes or the connection limit, whichever is shorter. The run lasts until deletion and a question lasts until the run ends unless you set shorter times. Set `ttl_seconds` to 10–86,400 seconds within the grant and `run_seconds` to 1 through that lifetime. A help window can be 1–86,400 seconds and always ends by the run deadline. A fork inherits the parent’s current time limits as upper bounds.

**As the owner**, take control and wait for the current command to settle. **Extend…** adds up to 15 minutes to the open question, otherwise to the run. The confirmation shows any resulting change to deletion. The original connection and parent limits still apply. Existing network approvals keep their original deadlines. **Keep workspace…** ends harness access permanently and leaves you in the same VM. You can extend a private workspace’s deletion time if the grant permits. Running apps and guest background processes can continue. Revoking the connection still ends the VM.

**As the harness**, treat `phase: retained` as final. Report `run_stopped` and stop polling. A matching `workspace_decision` can return `kept`, `help_expired` or `run_expired` without a lease. Deep Agents raises `RunStopped` when awaiting the decision or reacquiring the workspace. Earlier leases, links, streams and retries cannot restore access. If the run expires before a VM has ever become ready, DeskVM cancels startup. Only the owner can resume a parked workspace after the run stops.

**To keep a patch**, select **Review patch…** and choose a new file in the Save panel before deletion, or keep a reviewed result separately. DeskVM verifies the staged bytes and checks access again before publishing the file. If control changes while saving, review again while the VM is available. There is no grace period past deletion or revocation. The original project stays untouched.

### Follow a long command

Set `stream=true` on `execute_in_workspace` to return as soon as the Library accepts a command. Use the same lease and operation ID with `workspace_command_output`. The first call omits the cursor. Consume both `stdout` and `stderr`, then save the returned `next_cursor` with the lease and operation. Pass that cursor on the next read. An empty page with `done=false` means the command may still be running. Wait briefly before polling again. An exited command can have several pages left. Read through `done=true` and check `outcome` and `exit_code`. Cancellation before admission returns `canceled` immediately.

The structured CLI uses `exec` with `"stream":true`, followed by `command_output` with the same `session`, `run`, `version`, `operation` and optional `cursor`. Use `cancel` or MCP’s `cancel_workspace_command` to stop a managed job. The Deep Agents backend exposes the same controls.

```python
import sys
import time

operation = "build-42"
start = workspace.start_command(operation, ["sh", "-c", "echo building && sleep 2 && echo done"])
if start["outcome"] in ("pending", "exited"):
    cursor = None
    while True:
        page = workspace.command_output(operation, cursor)
        print(page["stdout"], end="", flush=True)
        print(page["stderr"], end="", file=sys.stderr, flush=True)
        cursor = page["next_cursor"]
        if page["done"]:
            print(page["outcome"], page["exit_code"])
            break
        if not page["stdout"] and not page["stderr"]:
            time.sleep(0.25)
```

Each page reads up to 8 KiB of source bytes per channel, preserving split UTF-8 characters. The guest’s 16 MiB combined output limit and the existing journal quota apply. An MCP restart can resume reading from the last consumed cursor while the Library and original control lease remain active. Repeating the start with the same operation, arguments, timeout and streaming mode retrieves status without rerunning the command. A takeover, changed lease, expiry, End, revocation or VM loss closes the stream. Private human commands have no stream. After an interruption, use `workspace_status` and check the original operation. An unknown outcome requires inspection before starting new work.

### Park and resume the same workspace

In the local development preview, **Park workspace** saves an idle offline VM and
releases its capacity after the worker exits. **Resume workspace** joins the shared
FIFO queue and reconnects the same files, processes and Firefox state under a fresh
control version. Time keeps running while parked. An open question survives until its deadline.
**Cancel resume** retains the unconsumed save after retiring any restore attempt.

MCP provides `park_workspace`, `resume_workspace` and `cancel_workspace_resume`.
Poll `workspace_status`; acceptance is not readiness. Reuse the exact lifecycle
request ID and original lease after a lost reply. After Ready, use the new current
lease. Deep Agents provides `workspace.parking_tool()` and explicit harness-side
resume methods. Keep the updated Python adapters alongside the new application.
The agent and its model credentials can remain in the external harness.

**Saved VM storage…** configures this library's conservative saved-state budget,
separate from its VM/RAM limits. A crash after successful resume never restores a
consumed save and silently rolls back later work. [Journeys, failure behavior and
API contract](WORKSPACE-PARKING.md).

For startup measurements, the opt-in [workspace profiler](STARTUP-PROFILING.md)
records host phases and verifies useful command output or a real Firefox click in
isolated test libraries. It does not prewarm VMs or change normal startup behavior.

The [prepared command OS experiment](PREPARED-COMMAND-OS.md) is available with
`DESKVM_PREPARED_OS=1` in an isolated library. It prepares static guest services once
and then clones that clean disk. The first build costs more time; later command
launches are faster. The ordinary path remains the default while warm-start work continues.


### Open a retained run from its chat

The trusted harness can get `workspace.activity_url()`. A successful `ask_human` response also contains `activity_url`. Present it as an **Open in DeskVM** action in the originating chat. The URL has the form `deskvm://workspace/SESSION_ID/RUN_ID`. Chat clients vary in how they expose custom URL schemes. The CLI accepts the same reference.

```sh
deskvm open-workspace "deskvm://workspace/SESSION_ID/RUN_ID"
```

Opening a link displays that run's current Activity row. The person can inspect its question and choose **Take control**. The URL contains session and run references. Access comes from the Mac owner's local library. DeskVM checks the session, run, client revocation, state and deadline when opening and refreshing the view. An ended, expired, revoked or foreign-library run shows an unavailable view. A live link always shows the current question and controller. Decisions require the current request and control version.

The app bundle registers the `deskvm` URL scheme. A native URL launch forwards to the existing library when one is running. A cold URL launch opens the focused Activity view. **All activity** returns to the full list. To target a particular development bundle, use `open -a /path/to/deskvm.app "deskvm://workspace/SESSION_ID/RUN_ID"`. Use the same configured VM root for the app and harness.


### Give a harness a reviewed project copy

Use a Git commit for a reproducible copy, or `WORKTREE` for current tracked files. Optional path arguments select exact files. Explicit selection also admits untracked, unignored files in `WORKTREE` mode. The preview lists regular files and omissions. Review this list, especially tracked configuration files. Copy the returned baseline ID into the save and pairing commands. A change between preview and save requires a fresh review.

```sh
deskvm project preview ./my-project HEAD src/main.rs README.md
deskvm project save ./my-project HEAD REVIEWED_BASELINE_ID src/main.rs README.md
deskvm workspace pair "Build agent" demo ./build.key REVIEWED_BASELINE_ID
```

The host stores the approved baseline under the DeskVM root until the owner removes it. Acquisition copies it into the guest. `workspace.fork_baseline("second-chat", "try-layout-b")` starts another VM using those same approved starting files. It gets a fresh Linux boot and its own writable disk, run and control version. Writes and running processes in the first VM stay there. Each VM uses two virtual CPUs and 2 GiB of RAM. Two sandboxes can run concurrently.

Take control in **Workspaces → Open or Review** and select **Review patch…** to compare the workspace to its approved starting files, including additions, deletions, executable bits and binary changes. **Save patch…** writes a new file. Check it against a checkout with `git apply --check path/to/result.patch`. Applying a patch to a source checkout is a separate user decision. CLI integrations on the trusted Mac can use the owner actions `review` and `export` with the session, version and reviewed digest. File reviews support up to 4096 regular files, 4 MiB per file and 32 MiB total, with a 6 MiB compressed guest result and a 16 MiB patch ceiling.

To compare two existing workspace copies, take control of both and choose **Compare copies…** from either Activity row. Both must be idle, belong to the same paired harness/project and have the exact same approved baseline. Choose the other VM to see two separately captured diffs, their session/run identities, capture times and latest recorded harness operation outcomes. An operation's exit code is not a test verdict. Background guest services can still change files; review again after later edits.

**Save A patch…** or **Save B patch…** exports only that displayed review. An unchanged copy is a successful empty result. If one capture fails, the other remains available. Changed ownership, expiry or a replaced review prevents saving stale content. Existing destination files are never overwritten. The owner API exposes `compare` with `left`, `left_version`, `right` and `right_version`; its response has separate `left`/`right` reviews or errors and a `complete` flag. This comparison UI does not create a new agent or branch the external conversation. Native copy creation, harness adoption and resource queues remain in development.

An owner can set limits while pairing. Add a JSON policy file after the baseline ID, or use `-` for an empty workspace. For example, `deskvm workspace pair Reviewer demo ./review.key REVIEWED_BASELINE_ID ./limits.json` can use the following limits.

```json
{"cpus":1,"memory_gib":2,"read_only":true,"max_command_seconds":30,"max_ttl_seconds":900}
```

The Mac applies the CPU, memory, command and session limits. The guest mounts the project read-only for each command if requested. Takeover and baseline forks inherit these restrictions. Unknown policy fields or invalid limits reject pairing. Existing clients keep the default writable offline configuration.

### Develop across repositories

[Development workspaces](DEVELOPMENT.md) combine the reviewed commits of several folders. The development source is offline. A saved workspace can request its previously reviewed HTTPS policy after Mac confirmation. Standard paired projects can also request a pinned package or a development metric. You can review resources and code together, then decide each read separately.

### Run a configured tool

Choose **Tool access… → Add Direct…** for [one command with a real credential](DIRECT.md). When using a temporary file, set **File path variable** if the tool needs its path. Choose **Guest tools…** for additional executables and import each matching file after adding the rule. Use **Tool access… → Access gateway → Advanced… → Tool rules** for mediated reads when pairing a standard workspace. A matching command receives local endpoint URLs for the selected inputs. Preauthorize exact reads or require approval on first use. [Setup and limits](TOOL-ACCESS.md)

For a [local vault](LOCAL-VAULT.md) choose **Tool access… → Local vault**. In each run open **Connect vault…** to select records and see which commands can use them. The main Library shows connection state. Command approval remains separate.

### Approve a guest HTTPS request from Activity

Use **Tool access…** to map a name such as `packages=ui-kit`. For `deskvm workspace call` with `action` set to `request_network`, supply exactly one of `resource` (for example `packages`) or `host` alongside the usual lease, request and operation fields. Both use the same owner review.

A destination like `gateway.example.org/deskvm/v1/ui-kit` allows only that path. An entry such as `example.com` allows any path on the host. Never use a whole-host entry for a resource gateway. Use the [named resource flow](DEVELOPMENT.md) to stage a verified artifact in guest storage. Named resources are available under **Review files → Tool access…** for standard paired VMs.

Offline is the default. To give a retained workspace the option to request an outbound read, pair its client with a policy listing exact public hostnames and your designated loopback HTTP CONNECT proxy. Replace the example address with the port of your own configured proxy.

```json
{"outbound":{"hosts":["example.com"],"proxy":"127.0.0.1:8080"}}
```

Acquire with `profile="approved_https"` and register `tools=[workspace.human_help_tool(), *workspace.https_tools()]` on the Deep Agents graph. When it calls `request_https_access`, the graph yields. Show the request in **Settings → Activity → Live**. The person sees the conversation, VM, host, method, operation and expiry. **Allow GET once** authorizes one read on that host, on port 443, for the named command. The harness waits with `workspace.await_https_decision(request_id)` and returns the decision to the originating conversation. The agent can then call `fetch_approved_text(request_id, path)`. Denial, revocation and expiry have distinct states.

The proxy is mandatory for this profile's outbound reads. DeskVM checks all DNS answers on the Mac, asks the proxy for a single numeric address, and verifies TLS for the approved hostname. It rejects local destinations, redirects and responses over 4 MiB. An owner can supply a public PEM root certificate in `outbound.trusted_ca` for the chosen route. The guest gets a scoped `deskvm-get` helper. General network access, credentials and browser traffic require separate integrations. A grant expires within 300 seconds and belongs to a single VM, control version and command. If an active grant is revoked, the transfer stops. A request already received by a remote service can have effects there.

### Share a local Firefox preview with the harness

Install the managed browser pack from this development build with `deskvm workspace install-browser-runtime /path/to/workspace-browser-v2.tar`. DeskVM verifies the pack and the pinned Debian desktop image. It prepares the browser files once on the Mac. Each workspace attaches a read-only clone and starts a fresh profile. The prior v1 pack is also accepted. Installing v2 updates the window capture bridge for new graphical sessions. Include `"browser": true` in the pairing policy for a project baseline with an `index.html`. Firefox opens the working copy over guest loopback. Light browser workspaces start the preview on first view. Personal VMs keep their usual startup paths.

Register `tools=[workspace.human_help_tool(), *workspace.browser_tools()]` with the external Deep Agents harness. The agent can observe the Firefox window, click a point or send a key. It can ask a question in that same window. In **Settings → Activity → Live**, select the requesting run, choose **Take control**, then **Open Firefox**. Click or type in the preview. Choose **Return to agent** in that workspace to send the decision to the originating run. Guest clipboard exchange is disabled for this profile. The guest keeps the changes and page state that the next controller will see. Firefox in this profile serves local project previews. The independently approved GET helper remains the route for outbound reads.

The native viewer forwards Shift and Option and maps Mac Command to Linux Control. Losing focus or closing the viewer releases held keys. If input fills its queue, the viewer pauses while an ordered release reaches the guest. A missing release acknowledgment keeps input paused and shows recovery guidance. An ownership transfer establishes a new input boundary before the next controller receives access. Reopening the viewer uses its existing input queue.
