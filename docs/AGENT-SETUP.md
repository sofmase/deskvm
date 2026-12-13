# Use DeskVM from an agent harness

Agents can draft [workspace manifests](WORKSPACE-MANIFEST.md) and values in chat. Only the owner reviews them and grants a connection. Never put vault values or connection keys in the draft.

**Use the installed plugin with a saved workspace.** The Mac owner chooses **Use in chat…**, adds the task and confirms the instance. Only an owner-enrolled definition may request its configured HTTPS access. For a fresh setup the agent can supply a name and optional guidance. [Commands and boundaries](WORKSPACES.md)

Choose the [starter experience](AGENT-START.md) for an offline task. For a paired project, read its [workspace profile](WORKSPACE-TEMPLATES.md) before acquisition if available. A [personal profile](WORKSPACE-PROFILES.md) is managed locally by the owner. The MCP connection cannot open an admin browser or approve a credential request.

For builds with **Install plugin…**, [choose your agent](AGENT-START.md) and start a new chat. DeskVM connects its native MCP server and skill through the plugin. Ask the agent to start the built-in handoff demo. For other hosts, use `deskvm mcp` as the command for each conversation.

## Optional standalone skill

The [Claude Code and Codex plugin guide](../plugins/deskvm/README.md) covers installation, a per-chat MCP connection and a handoff you can try. The plugin already includes the shared skill. The standalone installer below is also available.

The built-in installer requires a build that lists **agent skill installation** in its release notes, or this source checkout built with `./build.sh`. The dev.26 DMG predates `deskvm skill`. Run `deskvm skill show` to verify your binary supports it.

Install the DeskVM app and open **VMs → Install Terminal Command**. The command below installs the copy of the skill supplied by that app. In a regular Terminal the upstream installer offers supported harnesses, including Claude Code, Codex, Cursor and OpenCode. When it recognizes an agent environment, it may select that harness automatically. Its default scope is the current project.

```sh
deskvm skill install
```

The installer requires Node.js 22.20+ with npx. For an unattended install, specify a target and scope. Repeat `--agent` to select additional harnesses. The upstream installer can replace an existing skill named `deskvm`; `--yes` accepts that operation for each requested target. The offline copy command below preserves local modifications. Codex, Cursor and OpenCode can discover the same project copy in `.agents/skills`.

```sh
deskvm install-cli --with-skill --global --agent codex --agent claude-code --yes
```

If the command is not yet on PATH, use `/Applications/deskvm.app/Contents/MacOS/deskvm` in its place. A source install also accepts `./install.sh --with-skill --global`. Review the bundled instructions with `deskvm skill show`. The picker invokes a pinned version of Vercel’s skills CLI through `npx` and copies the skill to the selected destinations. The package may need a network download on first use. [Upstream targets and locations](https://github.com/vercel-labs/skills/blob/main/docs/agents.md)

## From GitHub

Run `npx skills add sofmase/deskvm --skill deskvm --copy` in the destination project to use the skill on the default branch. For an exact match to a particular app, use its bundled installer. Both options leave project authorization and tool configuration to the owner.

## Offline or custom harness

Point DeskVM at the directory your harness scans for skills. It creates `deskvm/SKILL.md` under that directory. Repeating the command recognizes the same copy. If an existing file differs, compare it before updating. Custom Deep Agents applications must expose the chosen skills path to their backend.

```sh
deskvm skill install --dir ./.agents/skills
```

## Development access

The bundled starter can request an offline `development` copy across repositories. Install the updated plugin in each host and start a new chat to pick up the new skill and hooks. On an existing paired connection, use `workspace_profile` first. For a match in `policy.tools`, use the [ordinary command](TOOL-ACCESS.md) on `approved_https`. For a separate file or number on an eligible standard connection, choose a name from `policy.resources` and call `request_workspace_resource` for that name. Older connections can still request an approved destination with `request_workspace_https`. `fetch_workspace_resource` stages approved bytes in guest storage and reports the digest. [End-to-end example](DEVELOPMENT.md)

## Optional paired Python integration

The app includes its MCP and Deep Agents adapters in `deskvm.app/Contents/Resources/integrations/`. For the Python MCP adapter, use a Python environment with `mcp==1.30.0`. In the Library’s connection settings, copy the `mcp_script` path and use the displayed arguments for that chat. The guide below includes a complete configuration.

A terminal-enabled harness can run `deskvm sandbox run -- uname -sm` with a workspace-capable build. For an MCP harness, follow the stdio setup for a [disposable command](GUIDE.md#use-the-disposable-tool-from-an-mcp-harness) or a [retained workspace](GUIDE.md#retained-workspaces-over-mcp). Paired access uses a connection, project policy and conversation binding. Keep the connection key in the trusted host configuration.

A first end-to-end check is to ask your harness to run `uname -sm` in a disposable DeskVM guest. For a handoff test, use a paired retained workspace and ask the harness to wait for a choice. Open its link, return a note, and check that the same chat can read it and run another command.
