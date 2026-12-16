# Integration policy: what each VM may share, and asking for more

Status: plan, 2026-12-16. Items POL-01 to POL-03, KBD-01, DND-01, DND-02 and OAUTH-01 on the [board](../WORK.md). Each section below says what is built and what is left.

## The idea

A VM touches the Mac in a few places: the clipboard, dragged files, the keyboard language, SSH, shared folders, forwarded ports, the network, and accounts used on the person's behalf. The owner decides each one, for each VM and in each workspace definition. One setting model serves the Library, the CLI, the API and MCP. An agent that needs more asks for one change and gives its reason. DeskVM shows the owner the request (a Mac notification, or a small DeskVM panel in preview builds) and the owner answers Allow or Deny. Nothing waits silently and nothing approves itself.

## Settings

| Setting | Values | Default (general VM) | Default (personal app) | Enforced where |
| --- | --- | --- | --- | --- |
| `clipboard` | `both`, `to-vm`, `from-vm`, `off` | `both` | `off` | Mac side of the guest connection: text is not sent, or guest text is not applied. Desktop mode shares the clipboard through macOS's SPICE agent connection, which has no direction: it is shared only with `both`. When the setting changes, DeskVM gives the running VM a new agent connection with the new value |
| `file_drag` | `both`, `to-vm`, `from-vm`, `off` | `both` | `off` | Mac side: windows do not accept a drop, and guest drags do not leave the window. Takes effect when file drag ships (see Dragging files); the Library shows the control disabled until then |
| `keyboard_language` | `on`, `off` | `on` | `on` | Mac side: the input source is not sent |
| `ssh` | `on`, `off` | `on` | `on` | `deskvm ssh`, Terminal and `deskvm app` (the API's `app` command) refuse. Agent workspaces are not covered: their commands go through the workspace lease and its reviewed access rules. DeskVM's own management channel stays, because installs, stats and Apps mode setup use it. A same-user process that reads the VM's key file can still connect. This setting is not isolation from local software |
| `egress` | `open`, `limited` | `open` | `open` | `deskvm-net`, the VM's network stack, for every guest connection and DNS name |
| `egress_allow` | names (`github.com`), wildcards (`*.github.com`), addresses and networks, `host.deskvm.internal` for the Mac | empty | empty | as above |
| `egress_ask` | `on`, `off` | `on` | `on` | Notify the owner of new refused destinations |
| `oauth` | provider names, such as `github` | none | none | `deskvm-net` adds the account's token to requests for that provider's API hosts. See [OAuth accounts](#oauth-accounts) |

A vault VM never gets the clipboard, file drag or OAuth accounts, whatever its settings say. No VM gets a shared folder that holds DeskVM's own folder (`~/vms`) or sits inside it, from the Library, the CLI or the API: in it are every VM's settings and grants. A folder whose path has `;`, `|` or a line break cannot be shared, because `vm.conf` could not store it unambiguously. Restoring a snapshot keeps the VM's current integration settings, so a restore cannot bring back a wider one; a snapshot whose settings no longer load leaves the VM's current settings file in place.

Shared folders (`shares`) and port forwarding (`autoforward`) keep their existing settings. They appear in the same list in the Library.

General VMs store these keys in `vm.conf`. A workspace manifest carries the same names under `integrations` in its template, and an instance takes them when it is created. Values can narrow a setting, for example from `both` to `to-vm` or from `open` to `limited`, but cannot widen it. Widening is an owner decision, through the Library or an approved request.

## Limited egress

With `egress=limited` the VM reaches only what `egress_allow` lists.

- **DNS.** A name outside the list gets NXDOMAIN at once. The reply carries an Extended DNS Error (code 15, Blocked) that says the VM's policy refused it, so `dig` and resolvers that show EDE explain the failure. Reverse lookups and `.local` names are refused without a record.
- **Connections.** A TCP or UDP connection, or a ping, succeeds only to an address that an allowed name resolved to (for the answer's lifetime plus ten minutes) or to an allowed address or network. Anything else is refused immediately. A direct connection to an IP address therefore needs that address allowed. DNS servers outside the VM's own resolver are refused the same way.
- **The Mac.** The guest reaches the Mac at its gateway's `.254` address, and could reach it at the Mac's own addresses (loopback, LAN and VPN). All of them are refused unless `host.deskvm.internal` itself is in the list; a wildcard such as `*.internal` or an allowed network that happens to contain a Mac address does not open the Mac. The Mac's addresses are read at each check, so a network the Mac just joined counts at once; if they cannot be read, every connection except the Mac's own loopback is refused until they can.
- **Visibility.** Every refusal is recorded with its name or address, port, protocol, count and times, up to 256 of them. The Library shows them under **Network → Refused**. When `egress_ask` is on, a new refused destination raises a Mac notification: "debian tried to reach api.example.com". **Allow** adds it to `egress_allow` and reloads the policy. The next attempt works. Nothing is held open while the owner decides, so a program fails fast and retries.
- **Limits.** A narrowing or a revoke stops new connections; a connection already open stays until it closes. The policy works on names and addresses, not on TLS server names, so two sites sharing an address (a CDN) cannot be told apart after an allowed lookup. The private network (WARP, Tailscale, WireGuard) is still subject to the policy.

`deskvm-net` reads the policy from `<vm>/egress` (`mode limited`, then one `allow` per line). It rereads it on `POST /egress/reload`, and `GET /egress.txt?after=SEQ&wait=SECONDS` returns refusals as they happen. DeskVM writes the file from `vm.conf`.

## Asking for a change

An agent, or any program working for the owner, asks with a reason:

```sh
deskvm policy debian request egress_allow api.example.com --reason "npm install needs the package registry"
deskvm policy debian request clipboard both --reason "copy the build log to the Mac" --wait 60
deskvm policy status REQUEST_ID          # exit 0 allowed, 3 denied or expired, 4 pending
deskvm policy debian                     # settings, grants, recent requests and refusals
deskvm policy debian set clipboard to-vm # narrowing applies at once; widening needs a request
```

MCP has `vm_policy`, `request_policy_change` (VM, setting, value, reason) and `policy_request_status`. `request_policy_change` can wait up to 120 seconds for the answer, so an agent can continue in the same call. The reason is required, at most 500 characters, and shown to the owner as the agent wrote it, labelled as the agent's words.

- **The owner answers in a Mac notification**: **Allow** (needs the Mac unlocked) or **Deny**, with the VM, the setting, the new value and the reason. macOS lets only a properly signed app post notifications, so an ad hoc signed build (today's previews) shows the same request in a small DeskVM panel at the top right instead: Allow, Deny or Later, without taking focus from the VM. The request also appears in the status menu under **Needs attention**, and an approved one in the Library under **Allowed on request**, with Revoke.
- **Requests live in the running app.** Quitting DeskVM ends the pending ones (each VM's `policy-requests.log` keeps the record); `policy status` then answers "no such request" and the agent asks again. Allowed grants are saved and stay.
- **A request that takes something away** (for example `ssh off`) needs no approval and applies at once.
- **Only the owner approves.** There is no CLI, API or MCP route that approves or widens a setting. A request can ask only for one setting at a time, and a value outside the setting's range is rejected before it reaches the owner.
- **A refused destination is a request too**, made by the VM itself, with the refusal as its reason. When an agent asks for a destination that the VM already tried, the two are one request.
- A destination the owner denied is not raised again for 24 hours, also after DeskVM restarts (it reads the request log); its refusals are still recorded and counted.
- Requests expire after an hour without an answer. Every request and answer is kept in `<vm>/policy-requests.log` (who asked, what, why, when, and the answer).

Agent workspaces keep their stricter model: their network reads are one-use grants in the run's journal.

## Keyboard language

When the Mac's input source changes (for example ABC to Hebrew), the VM's keyboard layout follows within a second, in Apps mode and in Desktop mode. DeskVM maps the macOS input source to an XKB layout (ABC and U.S. to `us`, Hebrew to `il`, Russian to `ru`, and so on), adds it to the guest's layout list and switches KWin to it. It keeps the existing `Options` line in `kxkbrc`, which makes ⌘ act as Ctrl. It runs over the VM's SSH management channel, so it works on any VM from the template without a guest update. An input source with no XKB equivalent leaves the guest layout unchanged and is logged.

How it works (`src/keyboard_language.rs`): DeskVM reads the keyboard layout under the Mac's input source (for an input method such as Pinyin, the layout it types with) when it starts and on each input source change. A table maps the macOS layout to XKB, with the layout's language as the fallback. The guest drops a variant its XKB data lacks and skips a layout it does not have. The list keeps the guest's own layouts in their order, adds US English first if missing, and holds at most four, the XKB limit. The VM's log records each change (`Keyboard layout: il (follows the Mac)`). A VM gets the layout again after it restarts or KWin starts again. Desktops other than KWin (Omarchy's Hyprland) are not changed.

The guest's `kxkbrc` is edited with care for what the person set there: the change runs under a lock and only if the file is still the one DeskVM read (its SHA-256), it replaces the file in one step (a new file renamed over it; a symlinked `kxkbrc` is replaced at its target and stays a symlink), keeps `DisplayNames` with their layouts, edits the last `[Layout]` group (the one KDE reads) and removes DeskVM's keys from earlier ones. If KDE has not loaded the new list within five seconds, DeskVM renames the saved file back, unless something else changed the file meanwhile; if even that rename fails, the saved file stays beside it as `.deskvm-kxkbrc-before.*`. A `kxkbrc` that links into a folder that does not exist is left alone. KDE itself does not take DeskVM's lock, so a KDE save in the instant between DeskVM's check and its rename can still be replaced; the next change rereads the file. A failed change is tried again after 20 seconds, doubling up to ten minutes. A third-party Mac layout maps by its language. When a fifth layout is needed, DeskVM removes the first layout in the list that is neither US English nor the one the Mac uses, so with four of the person's own layouts one of them goes.

## Dragging files

- **Mac to VM.** Dropping files from Finder onto an Apps mode window or the Desktop mode window copies them into the guest (`~/Downloads/DeskVM/<time>/`). The guest helper then performs a real Wayland drop of those files at the pointer, so the target app receives them as if dragged inside Linux. If the app does not accept a drop, the files stay in the folder and the file manager opens it.
- **VM to Mac.** Dragging a file out of a Linux window to the Mac: when the pointer leaves the window with a drag in progress, the guest helper takes the drag. It receives the file list and DeskVM starts a Mac drag with the same files, copied out of the guest as the drop happens.
- Both directions need the new guest helper. DeskVM installs the updated helper over SSH on VMs that have an older one, so existing VMs get the feature without a new template. New templates include it.
- **Status:** built on branch `file-drag` (bd4d8a0) but not released. It moves the guest protocol to v4 and needs the Debian agent delivery of OPS-07; it waits for that and for a check on a VM.

## OAuth accounts

People attach OAuth accounts to DeskVM once: GitHub, GitLab, Google, Atlassian, Slack, or their own OAuth 2.0 provider with its own authorization and token URLs. The token never enters a VM.

- **Setting up.** DeskVM ships no client secrets. For each provider the owner registers an OAuth app with `http://127.0.0.1:47823/callback` as its redirect URI and enters its client ID (and the client secret, if the provider needs one) under **Library → Network → OAuth accounts → Set up…** or `deskvm oauth set PROVIDER client-id ID` and `deskvm oauth secret PROVIDER` (read from stdin). Their own provider: **Add provider…** or `deskvm oauth add NAME --authorize URL --token URL --hosts api.example.com --client-id ID [--device URL] [--scopes S] [--env NAME_TOKEN]`. Provider settings live in `~/vms/.oauth/providers.json` (nothing secret in it). A built-in provider's sign-in URLs and API hosts are fixed; for another server (an enterprise GitHub or GitLab) add your own provider.
- **Connecting.** **Connect** or `deskvm oauth connect PROVIDER [--device]` runs the provider's sign-in in the Mac's browser: authorization code with PKCE and the loopback redirect, or the device flow (GitHub, GitLab, Google) when the code flow would need a client secret that is not stored. Tokens and client secrets are kept only in the macOS Keychain (service `io.github.sofmase.deskvm.oauth`) and refreshed five minutes before they expire. Each token is tied to the provider's token URL, API hosts and client ID at sign-in: if any of them changes, the token is neither served nor refreshed until the account is connected again, so no edit to the settings can send it somewhere new. A build signed differently from the one that stored them (an ad-hoc development build) may make macOS ask once to allow access.
- **Using.** A VM's `oauth` setting lists the accounts it may use (Sharing → Accounts → **Choose accounts…**). A workspace setup's `"integrations": {"oauth": ["github"]}` only lists them: each listed account the app does not have yet becomes a request the owner answers. An exported VM file carries no accounts, and an imported one gets none (its old proxy CA is removed from the guest on its first run). For each connected one the guest gets, over DeskVM's SSH management channel:
  - a placeholder such as `GITHUB_TOKEN=deskvm-oauth-github-<12 hex, fixed per VM>` in `/etc/environment`, `/etc/environment.d/90-deskvm-oauth.conf` and `/etc/profile.d/deskvm-oauth.sh` (GitHub also `GH_TOKEN`; GitLab `GITLAB_TOKEN`; Google `GOOGLE_OAUTH_ACCESS_TOKEN` and `CLOUDSDK_AUTH_ACCESS_TOKEN`; Atlassian `ATLASSIAN_TOKEN`; Slack `SLACK_TOKEN`);
  - the VM's own proxy CA in the system trust store, with `NODE_EXTRA_CA_CERTS` and `REQUESTS_CA_BUNDLE` pointing at it and the system bundle;
  - for GitHub and GitLab, a system git credential helper that answers with the placeholder, so `git clone https://github.com/…` works.
- **The proxy.** `deskvm-net` holds the current tokens in memory only (DeskVM pushes them over the VM's API socket, `POST /oauth`; `GET /oauth.txt` lists providers without tokens). The VM's CA is `<vm>/oauth-ca.crt`; its key, `<vm>/oauth-ca.key` (0600), never leaves the Mac. For a guest connection to port 443 whose TLS server name is one of an allowed provider's API hosts, deskvm-net terminates TLS with a certificate from that CA (HTTP/1.1 only) and, for each request addressed to that same name (its `Host`, so a shared front end cannot route the token to another service), replaces the placeholder with the token in `Authorization` (Bearer, `token`, or the password of Basic, which is what git sends) or turns GitLab's `Private-Token: <placeholder>` into `Authorization: Bearer`. It then sends the request to the address the guest dialled, over TLS verified with the Mac's trust settings for that host name: a host that cannot prove it is the provider gets no token. Connections to any other name are relayed byte for byte and never decrypted. A request without the placeholder is passed on unchanged. Limited egress still applies first.
- **Approval.** Adding an account to a VM is a policy request like any other: the agent gives its reason and the owner answers. The agent API does not share DeskVM's own folder (`~/vms`, or a folder that contains it) with a VM, so a guest cannot edit its settings or the provider settings. Narrowing and **Revoke** take effect at once. **Disconnect** removes the token from the Keychain and every VM's proxy stops using it within a second; guests lose their placeholders on the monitor's next round.
- **What the VM can still do.** It can make any request the account's scopes allow, to the provider's API hosts, for as long as the account is allowed. The VM never sees the token, so removing the account stops its use of that token. It does not undo what the VM did with it: with broad scopes (GitHub `repo`, GitLab `api`) it can create credentials of its own, such as deploy keys, SSH keys or access tokens, and those keep working. Grant narrower scopes where the work allows (Set up… → Scopes), and after removing an account from a VM you no longer trust, check the account's keys and tokens at the provider. The proxy refuses `TRACE`, `TRACK` and `CONNECT`, bounds each request's line and headers (1 MiB, 5 minutes) and stops adding a token to an open connection once its host is no longer the provider's.
- **Not covered yet.** Agent workspace runs (offline workspace VMs with their own command channel) do not get OAuth accounts; this works for VMs on DeskVM networking (general VMs and personal apps). A client that insists on HTTP/2 through the proxy gets HTTP/1.1.

## Interfaces

Every capability above has a row in `integrations/capabilities.json` with its Library control, CLI command, API or MCP operation and skill text, per [the interface checklist](INTERFACES.md). Approval is owner-only by design: each row names it as a handoff. The socket commands that press the Library's and the panel's buttons (`workspace-ui`, `panel`) exist for UI tests and work only when DeskVM was started with `DESKVM_UI_TEST=1`; without it they refuse, so a local program cannot answer a request through them.

## Verification

Done:

- `net/egress_test.go`: names, wildcards, networks, learned addresses and expiry, the Mac address, reload, the refusal list and its bound. `net/egress_e2e_test.go` runs the real `deskvm-net` with a userspace guest on its virtual network: a refused name gets NXDOMAIN with EDE 15, a connection to the Mac is refused until `host.deskvm.internal` is allowed and works after `POST /egress/reload`, a malformed file keeps the previous policy, open mode blocks nothing.
- Rust tests (185) for the settings parser, grants, narrowing, request validation, the keyboard mapping and `kxkbrc` rewrite (several groups, flagged keys, four US variants, display names), and OAuth providers, PKCE and refresh timing. Go tests for the OAuth proxy, including a guest connection through the virtual network.
- Six independent reviews; every finding is fixed with a test where one fits, or written here as a limit. The last review's two keyboard cases were reproduced on the guest with stub commands: a KDE save while DeskVM stages its file is kept (DeskVM writes nothing), and a failed rename back keeps the saved file.
- On the owner's Debian VM (KWin 6.3, no `~/.config/kxkbrc`): the guest script created the file, KWin loaded `us,il` and selected Hebrew, and the VM went back to its original state; a second run with a stale checksum wrote nothing. In a scratch home on the same VM, a failed reload put a symlinked `kxkbrc` back at its target (content and mode), left a dangling symlink dangling, and a link into a missing folder was refused untouched.
- In a DeskVM instance on a scratch root without `DESKVM_UI_TEST`: sharing the root or a parent of it is refused, `popup`, `type` and `panel allow` are refused, requests still file.
- The request flow in a DeskVM instance on a scratch root: narrowing applies, widening is refused with the request command, a request is pending with its reason in the log, a narrowing request applies, and the panel shows the oldest request with "1 of 2". macOS refused notifications to the ad hoc signed build, which is why the panel exists.
- Keyboard language on a Debian VM's real KWin 6.3, with the first version of the script: it made the list `us,il`, selected Hebrew, kept the `/etc/xdg/kxkbrc` Options, then the VM went back to US and its original files. The Mac side mapped ABC to `us` and Hebrew to `il` on input source changes.
- OAuth on the Mac: Keychain write, read and delete, sign-in against a local fake provider (a wrong `state` refused), a refresh, and the proxy given accounts and then cleared.

Not done (the disk had under 4 GB free, too little for a template VM): a fresh template VM with limited egress and a real `curl`, typing in both modes after a layout switch, OAuth delivery into a guest over SSH, the Desktop mode clipboard switch on a running VM, and clicking Allow in a real notification (needs a signed build).
