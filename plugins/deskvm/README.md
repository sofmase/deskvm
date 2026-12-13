# DeskVM for Claude Code and Codex

For private Browser or Terminal instances, guide the owner to **Details → VM storage** or `deskvm api workspaces storage [VM]`. Shared disk recipes and matching workspace definitions are separate facts. Only on explicit request, point to **Prepare in background** or `deskvm api workspaces warm VM`. It starts the selected VM with its configured network and uses memory until stopped. `app_ready` reports desktop readiness. Keep this inventory and power control outside project MCP. Use `workspace_status` for the paired run.

**Edit a setup.** Ask the plugin to edit the same `deskvm/v1` document shown under **Visual / Code**. Supply one workspace ID. The native `workspace_manifest` tool asks on the Mac before sharing the full document with the model, then again before saving a proposal with its expected revision. Never include secrets. Existing instances and connections keep their reviewed settings. To share an offline draft, use **New Workspace → Import setup…**. Hooks report only fixed notices.

**One setup, multiple instances.** Ask the plugin to create a named workspace. For a fresh copy in the same chat use the original setup and source, a new request ID and `reuse` with the original request ID. From the Mac, **Use in chat…** gives a request for a saved project. Paste it with the task and confirm on the Mac. The Claude mod and Codex hook show a fixed notice without including the project, ID or command. The agent waits during human control. A returned page can carry a signed-in session. Keep real credentials off agent-built pages.

A dedicated browser belongs to the person. A new one starts from a clean disk. The plugin cannot use its sign-in. Use the paired workspace tools for a project preview.

Use the starter for an offline job. A paired adapter can expose `workspace_profile` for its own project. Follow its reviewed limits. The plugin can point to the personal profile catalog and approval inboxes. Those remain human controls. A check in `consent_required` still needs employee consent and then owner approval.

Run one command in a clean Linux guest, or keep a project open while a person takes over and returns it. Both plugins include the same DeskVM skill. Install only the plugin for the host you use. You can skip the separate skill installer.

| Host | What you see |
| --- | --- |
| Claude Code | The mod shows the number of reviews waiting above the prompt. Run `/deskvm-status` to see the last disposable exit and up to 16 recent handoffs, with a link for each outstanding request. |
| Codex | A `PostToolUse` hook shows the DeskVM review link or decision and reminds the agent what to check next. Open `/hooks` to review and trust it before use. |

These are observations of calls in the chat. Check DeskVM for current ownership and deadlines. Neither extension polls in the background, opens a link, grants access, answers for a person or runs a guest on installation. The plugins monitor `deskvm`, including its plugin namespace in Claude Code. They ignore other servers and ordinary terminal commands.

## Develop across repositories

Ask “Create a DeskVM workspace to change the API and dashboard together. I'll choose the Git folders. Stop before exporting.” On an updated app, the native starter accepts `source=development` for an offline copy. Both hooks emit a fixed notice without folder names or file contents. Reinstall from the updated catalog and open a new chat for skill and hook updates.

The Claude Code mod and Codex hook use the same fixed notice for Brokered reads. The tool uses a placeholder and the vault authenticates each approved GET. Never print the placeholder or retry in Direct mode. The owner reviews **Run details → Access history…**. To help draft or share a setup, follow the [setup guide](../../docs/PORTABLE-SETUPS.md) in the repository or the bundled skill.

For `policy.local_vault`, check `workspace_status` for `workspace.local_vault_connected` before the first Direct or Brokered command. If disconnected, wait for the person to choose **Connect vault…** in Run details. The plugin cannot choose logins. A connection ends on handover. Keep record choices and per-use approvals with the person.

If `workspace_profile` lists the exact task in `policy.tools`, use `approved_https` and `execute_in_workspace` with its ordinary argv. Keep the exact folder and lockfile options. Use a separate diagnostics command only when needed. The owner configures executable pins and any file path variable in Direct. The guest tool uses its configured endpoint. No grant parameter or separate request is needed. The hook and mod never repeat the rule contents. See [tool setup](https://github.com/sofmase/deskvm/blob/main/docs/TOOL-ACCESS.md).

For an explicit file or metric, a paired agent calls `request_workspace_resource` with the workspace name of the input. The hook and mod give fixed guidance without echoing labels or URLs. After approval it can use `fetch_workspace_resource` with a reviewed digest. The bundled offline starter does not receive these tools. See the [development guide](https://github.com/sofmase/deskvm/blob/main/docs/DEVELOPMENT.md).

If automatic Debian download is unavailable, use **VMs → Install Debian Image…** with the matching release file. The [offline setup guide](https://github.com/sofmase/deskvm/blob/main/docs/DEBIAN-IMAGES.md) lists both files. No GitHub token belongs in chat.

## Start from DeskVM

With DeskVM in Applications, choose **Settings → Agent connections → Install plugin…** and select your host. Start a fresh chat. Ask “Use the DeskVM handoff demo. Wait for me to open Firefox, confirm a choice and return control.” For an empty guest or a reviewed copy of the current commit, see [the native setup guide](../../docs/AGENT-START.md). No Python environment or connection key is needed for these flows.

## Alternative installation from a checkout or the extracted package

The checkout plugin starts `/Applications/deskvm.app/Contents/MacOS/deskvm mcp`. Verify this build includes the native server. For another location, use the matching app’s `agent install codex` or `agent install claude` command.

Use a local Apple silicon Mac with DeskVM and a recent CLI. Tested with Claude Code 2.1.346 and Codex CLI 0.163.0. The Codex hook uses Node.js on PATH. Read the mod and hook code before trusting them. They run on the Mac under your account.

In Terminal, change to the directory containing `plugins/deskvm` and the two marketplace catalogs. Register that folder and install for your account. Keep it available for updates.

**Claude Code**

```sh
claude plugin marketplace add "$PWD"
claude plugin install deskvm@deskvm-tools
```

Start a new session and type `/deskvm-status`. You can also try the plugin for one session with `claude --plugin-dir "$PWD/plugins/deskvm"`. Managed settings can restrict mods. Claude Code skips installed mod hooks in `--bare` mode.

**Codex**

```sh
codex plugin marketplace add "$PWD"
codex plugin add deskvm@deskvm-tools
```

Restart the session. In `/hooks` or **Settings → Hooks**, review the command for `deskvm@deskvm-tools` before trusting it. Codex can load the skill while the hook awaits review. A changed hook may need review again. Codex uses the documented compatibility manifest because CLI 0.163.0 loaded the skill but omitted the hook in our portable-manifest test.

## Light workspaces

For a project that may need a visual check, choose **Light · Firefox on demand** when pairing. Both hosts can work with files and commands immediately after readiness. The first window observation or **Open Firefox** starts a local preview inside that VM. If the person opens it first, wait for their decision, then use the new lease to view the same page. A Light command-only connection stays headless. The plugin never grants browser or network access.

## Connect one chat

Already using the DeskVM adapter? Keep the server name `deskvm`, verify the chat binding and skip the launcher. Otherwise use [chat.py](chat.py) from this folder. The launcher passes a session-specific server configuration to the CLI. It uses the adapter and binary from the same DeskVM app, without writing a global MCP configuration. It does not disable other tools. Use a trusted host configuration and a fresh terminal for each chat.

To launch a single native chat without installing the plugin, run `python3 plugins/deskvm/chat.py codex` or `python3 plugins/deskvm/chat.py claude` from the marketplace root. Add `--app /path/to/deskvm.app` if needed. An installed plugin already supplies this server. Use only one configuration per chat.

Check `/mcp`. You should see `run_in_vm`. Ask the agent to try this.

> Use DeskVM's run_in_vm to run uname -sm. Report the output and guest exit code.

Expect `Linux aarch64` and exit 0. Each `run_in_vm` call starts with an empty offline guest and discards its working disk when finished. A first run can require a Debian image download. Guest output goes to the harness and may reach its model provider.

## Optional handoff with an existing paired policy

The following path uses the paired Python adapter. Use a separate host profile without a second DeskVM MCP server. Set up a Python 3.11+ environment outside the project.

```sh
python3 -m venv "$HOME/.venvs/deskvm-mcp"
"$HOME/.venvs/deskvm-mcp/bin/python" -m pip install 'mcp==1.30.0'
```

1. In DeskVM, open **Settings → Agent connections → Add project…**. Review the Git baseline, file access and resource limits before granting access. Use an offline test project for this walkthrough. Keep the Library running.
2. In the terminal, supply the project and absolute client key path from that connection. Replace the example chat reference with a unique opaque value. Use `codex` in place of `claude` for Codex.

```sh
"$HOME/.venvs/deskvm-mcp/bin/python" plugins/deskvm/chat.py claude \
  --client-key "/absolute/path/to/paired.key" \
  --project demo --conversation review-42
```

3. Confirm that `acquire_workspace`, `ask_workspace_human` and `workspace_decision` appear. Try this prompt.

> Acquire one DeskVM workspace. When it is ready, ask me whether to use a compact or spacious layout. Show me the activity link and wait. After I return control, check my matching decision, report it and run pwd in that same guest if I agreed. Leave the workspace open for review.

4. Follow the link or select the matching chat and run under **Workspaces → Open or Review**. Choose **Take control**, inspect the guest and **Return** with a note. Tell the agent to check the decision in the same chat. You can also decline. When finished, review and export any wanted changes before ending your test run.

Use one connection configuration per conversation. The launcher passes the reference you choose. It cannot infer which other chats belong to you. To resume, repeat the original command with the same reference and append `--resume SESSION_UUID` using the original host session UUID. A new chat needs a different reference. Avoid sharing one static reference across several chats. Keep key files outside the repository. Never paste their contents into a prompt.

The agent must save the session and run, then poll `workspace_status` until ready under agent control. Use the current version with those IDs as the lease. The `operation` on the question becomes the `request_id` for `workspace_decision`. Only a matching ready decision with a new lease can return control. A decline ends that action. Re-observe a managed window before input. A superseded answer gives no permission. A kept or expired run ends agent access. If the connection drops, inspect the original run before retrying. The [workspace guide](https://github.com/sofmase/deskvm/blob/main/docs/GUIDE.md#retained-workspaces-over-mcp) covers replay, lifetime and recovery.

On versions offering Light with browser access, commands can run before Firefox starts. Observe the window only when you need the approved preview. A command-only grant cannot add browser access. Personal vault selection, sign-in and approval always stay with the person.

## Remove or update

Use `claude plugin uninstall deskvm@deskvm-tools` or `codex plugin remove deskvm@deskvm-tools`. To refresh a changed local copy, reinstall from the updated marketplace and restart the session. Uninstalling the plugin leaves DeskVM connections and workspaces intact. Revoke a grant separately in **Settings → Agent connections**.

## Development

From a DeskVM source checkout, edit `skills/deskvm/SKILL.md` first. Refresh the package copy because plugin caches cannot rely on files outside the plugin directory. Keep both manifest versions together and bump them when releasing an updated plugin.

```sh
cp skills/deskvm/SKILL.md plugins/deskvm/skills/deskvm/SKILL.md
python3 tools/test_harness_plugins.py --hosts
```

The test needs Node.js and Python 3.11+. With both CLIs on PATH, `--hosts` also installs from a temporary marketplace in clean profiles, checks the actual Codex hook and skill inventory, validates Claude Code and runs its mod tests. Omit `--hosts` for offline checks without the CLIs. No test in this command starts a VM.

References include [Claude Code mods](https://code.claude.com/docs/en/plugins/mods/create), [mod testing](https://code.claude.com/docs/en/plugins/mods/test), [Codex plugin packaging](https://developers.openai.com/plugins/build/plugins) and [Codex hooks](https://learn.chatgpt.com/docs/hooks).
