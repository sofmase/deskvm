# Start DeskVM from a chat

For workspace configuration, use the native [manifest tool](WORKSPACE-MANIFEST.md#ask-an-agent-for-an-edit) with an owner-provided ID. The Mac asks separately before sharing the document and saving an edit.

**Choose a workspace.** Start empty, try the sample project or review files to copy. An existing paired connection can offer read-only profile discovery with purpose and stop conditions. A [personal workspace](WORKSPACE-PROFILES.md) remains separate. Only its owner controls login and access decisions.

On the Mac, **Workspaces** combines apps and agent runs. Select **Needs attention** and then **Review** to inspect a request. Only a separate control action changes who can act. The person can select **Settings → Activity** for live requests and history. An agent works with the exact run and lease returned in its own chat.

## Before the first guest

If GitHub requires sign-in, [install the pinned images](DEBIAN-IMAGES.md) from the Mac menu first. Choose **base** for commands, reviewed commits and Development, or **desktop** for Firefox and the built-in demo. No token belongs in a prompt.

## One-time host connection

Open **Settings → Agent connections → Install plugin…**. Choose **Add to Codex** or **Add to Claude Code**. Select **Try a prompt…** for a demo or a task on a copy of your code. Start a fresh chat so the host loads the plugin. The install command registers the local plugin, including the DeskVM skill and native MCP server. Review optional hook trust in the host. A host can require consent or enforce a plugin policy.

Ask for a short Linux command, an offline project or the built-in handoff demo. For example, “Start the DeskVM handoff demo. Ask me to choose a word in Firefox. Let me open Firefox first and wait until I return control.”

DeskVM checks for the supported CLIs in `~/.local/bin`, `/opt/homebrew/bin`, `/usr/local/bin` and the standard Codex app path. An administrator can also run `deskvm agent install codex` or `deskvm agent install claude`. These commands use the selected host's plugin manager, verify its MCP configuration and leave unrelated plugin settings alone. An existing marketplace with a different location requires review in the host. The first chat after installation should list `deskvm_capabilities`, `acquire_workspace`, `ask_workspace_human` and `workspace_decision`.

## Choosing a source

| Native source | Initial contents | Firefox | Owner interaction |
| --- | --- | --- | --- |
| `empty` | Empty workspace | No | None |
| `preview` | Empty workspace for a local page | On first view | None |
| `demo` | Built-in choice page and receipt | On first view | The person enters and confirms the choice |
| `project` | Current repository's reviewed HEAD | No | Review files and select Share commit |
| `web_project` | Same reviewed HEAD | On first view | Review files and select Share commit |
| `development` | Latest committed files from 1–12 selected Git roots, each in a separate directory | No | Choose folders, inspect commits and select Share development copy |
| `workspace` | Existing Mac-paired definition, pinned to its reviewed files | Per setup | **Use in chat…** gives the ID. A Mac prompt confirms each new instance. |

For a feature across projects, ask “Create a DeskVM workspace for the dashboard and API. Run the tests and let me review the patch.” With `development` the person chooses Git roots. Start `project` and `web_project` at a Git root. Confirm the included and omitted files. Changes stay in the copy. To create a reusable definition include `setup`. For a fresh instance in that chat, repeat the source and setup with a new request ID and pass the first request ID as `reuse`. The snapshot and connection survive release. Revoke in **Settings → Agent connections**.

For a configured project, paste **Use in chat…** with the task. Only `source=workspace` accepts a Mac-supplied `workspace_id` and can request `profile=approved_https`. Each new instance requires a Mac decision. The owner can attach a vault separately. The usual command works under [reviewed tool rules](TOOL-ACCESS.md). CLI-paired external clients retain their existing adapter. See [examples and limits](WORKSPACES.md).

The offline starter defaults are one CPU, 1 GiB RAM, 60 seconds per guest command, 45 minutes of agent access and deletion at one hour. Supply a shorter lifetime for small jobs. Leave time for inspection. VM networking, host folder sharing and clipboard integration are off. The Mac may download the pinned Debian image. A browser-enabled package prepares its verified runtime on first demand. A lean package can instead use **Settings → Agent connections → Install runtime…**.

## Tool and local API contracts

`deskvm mcp` is the native stdio endpoint. It requires no Python or external MCP package. A host should launch a server per chat. Use a stable `--conversation` value when the host supports it. Otherwise DeskVM takes the host's Codex or Claude session environment, or trusted `io.deskvm/conversation` request metadata. Without a stable host ID, the connection belongs to that one live server process. Restarting it cannot reconnect an anonymous chat. Never recover another chat by guessing an ID. No client key enters the tool schema.

`deskvm agent tools` returns the input schemas. `deskvm agent call TOOL --conversation CHAT` takes the same arguments as JSON on stdin. Use one opaque conversation reference per chat, supplied by the trusted harness. The following commands run in the Mac terminal. The guest survives across calls.

```sh
chat=$(uuidgen)
printf '%s\n' '{"request_id":"first","source":"empty"}' |
  deskvm agent call acquire_workspace --conversation "$chat"
```

Save the returned session and run. Inspect `workspace_status` until ready under agent control. Use the current version as the lease. Keep the same request ID and arguments for replay. Never switch VMs after an uncertain response. Follow the [handoff workflow](GUIDE.md#retained-workspaces-over-mcp) for requests and review. The older Python adapter remains available for explicitly paired projects.

`deskvm capabilities [FEATURE]` lists the same routes and consent requirements as the Library guide. `deskvm api list` and `deskvm api hardware NAME` are local owner examples. The JSON envelope contains the command, exit code, output and diagnostics. Treat text and asynchronous state separately from process exit. For workspaces use the broker's structured `workspace call` and `workspace owner` contracts under their original permissions. Never attach the local owner API to an agent.

Use `hardware NAME [CPUS MEMORY_GIB]` for next-start settings, `ports NAME [on|off]` for local forwarding and `logs NAME` for recent console and DeskVM logs. Use `mac-options NAME` before `mac-save NAME ID [LABEL]`. `mac-apps NAME` shows running app identities. `mac-idle NAME on|off` selects idle suspension. Keep personal logs and secret choices private.
