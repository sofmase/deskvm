# DeskVM interface checklist

The [manifest](WORKSPACE-MANIFEST.md) is the common input for a draft and explicit instance values. Include `tools/test_workspace_manifest.py` in checks that affect instance policy. Project MCP exposes only the grant summary. The local owner reviews full settings.

**Owner inventory.** Use [workspaces list, show and new](WORKSPACES.md) through the CLI or owner API. The native plugin may create a scoped definition with `setup` and reuse its baseline in the same chat. A paired definition requires `source=workspace`, the supplied ID and a Mac decision. The owner inventory and decision are never MCP tools. `tools/test_workspace_journey.py` checks handoff and continuation on a synthetic guest page.

A person should be able to ask for a result in an existing agent workflow. The first ordinary Linux task should not require creating a key, copying a project path, describing a resource profile or identifying a chat.

## Development review

| Task | Mac control | Owner CLI | Agent |
| --- | --- | --- | --- |
| Find a workspace | Workspaces → Needs attention or Running → Review or Open | `personal manage` or `api personal manage` opens the combined owner view. `personal list` keeps its original scope | Use `workspace_status` on the current run only. Viewing gives no lease |
| Install a release image | VMs → Install Debian Image… | `debian-image list` and `debian-image import FILE`, also via `api` | Hand off to the owner. No image path or account is accepted by MCP |
| Copy several commits | Settings → Agent connections → Add project… → Choose folder… | `project bundle-preview` then `bundle-save`, also via the local `api` | Native `acquire_workspace` with `source=development` asks the person to choose and review |
| [Local vault](LOCAL-VAULT.md) | Run details → Connect vault… or Disconnect vault | `personal vaults --run SESSION VERSION` and `api personal vaults --run SESSION VERSION` open the chooser | Check paired profile and status. The person confirms records and approvals. Verify with `tools/test_local_direct.py` |
| [Brokered reads](BROKERED.md) | Tool access… → Local vault → Add Brokered… | `workspace template preview`, `save` and `pair` via CLI or owner API | Paired `workspace_profile` and `execute_in_workspace`. Each GET requires a decision. |
| [Access history](BROKERED.md) | Run details → Access history… | `workspace owner` with `access_history` and session | Owner only |
| [Share settings](PORTABLE-SETUPS.md) | Load setup…, Export setup… and Compare… | `workspace template draft`, `export`, `compare` and equivalent owner API | A paired agent reads its reviewed profile only |
| [Direct access](DIRECT.md) | Tool access… → Add Direct… → Guest tools… or File path variable | `workspace template import-tool FILE SHA256`, `preview` and `pair` via CLI or owner API | `workspace_profile` and `execute_in_workspace`. Warn about credential exposure, leave approval to the owner |
| Run a [configured tool](TOOL-ACCESS.md) | Tool access… → Advanced… → Tool rules → Import executable… | `workspace template import-tool FILE SHA256` (also via `api`), preview and pair | Paired `workspace_profile` and `execute_in_workspace` with ordinary argv. Test with `tools/test_workspace_tools.py` |
| Request a named input | Standard VM → Review files → Tool access… then Run details | `workspace template preview`, `workspace call` and `workspace owner` | Paired `workspace_profile`, `request_workspace_resource` (or `request_workspace_https` by destination), then `fetch_workspace_resource` with a trusted digest or one approved command |

The [development guide](DEVELOPMENT.md) documents the actor boundaries. A model cannot choose local folders, supply a provider record, or approve a read through these tools.

## Before editing

1. Read [AGENTS.md](../AGENTS.md), the owner decisions and the current claims. Identify one user task and who may perform each action.
2. Find or add the task in [the capability catalog](../integrations/capabilities.json). Check `deskvm capabilities` in the build under test. The Library uses the same rows under **Settings → Agent connections → Feature guide…**.
3. Identify the implementation used by the native control, CLI, API or MCP operation and skill or plugin. Use one policy, the same identity checks, defaults, irreversible-action warnings, outcome and error semantics.
4. Define the success case and the refusal case before implementation. If a person owns the decision, name the handoff and the information the agent may safely receive. A feature with no usable route on one surface remains open.

For private Browser or Terminal instances, guide the owner to **Details → VM storage** or `deskvm api workspaces storage [VM]`. Shared disk recipes and matching workspace definitions are separate facts. Only on explicit request, point to **Prepare in background** or `deskvm api workspaces warm VM`. It starts the selected VM with its configured network and uses memory until stopped. `app_ready` reports desktop readiness. Keep this inventory and power control outside project MCP. Use `workspace_status` for the paired run.

## Who can do what

| Scope | User experience | Agent behavior |
| --- | --- | --- |
| Agent | Scratch, preview or built-in demo in a fresh offline Light VM | Use the current lease and exact operation IDs. No host directory or network grant. |
| Paired | An existing owner-approved connection and project | Use only tools returned by that adapter and the reviewed limits. Never select a key from another connection. |
| Human | Confirm a project, a browser choice, an enrolled service decision or a secret | Request the appropriate human interaction and stop. Resume only on a matching decision where the protocol allows. |
| Personal | Work on the specific VM or app the person selected | Follow the dedicated instructions. Never attach the anonymous VM tools to a personal resource. |
| Owner | Change Mac settings, share files, review a patch, export or revoke | Use the native control or local owner API. Agent discovery provides a route and limitations. No owner decision or host command runner belongs in the MCP tool list. |

## What must ship together

- Native controls must be discoverable, handle first use and show progress, errors and the resulting state. Revalidate the active owner and version at dispatch.
- CLI commands need help, scriptable arguments, useful diagnostics and predictable exit behavior. Local API callers use structured JSON. Preserve compatibility with existing commands.
- Cover each user journey in the proper API or MCP adapter. Check both the installed tool list and real invocation. Classify the entry as executable, discovery or a request for human action. The native starter and paired adapter have different authority. Check Deep Agents integrations when changing the paired broker contract.
- Keep the shared skill, packaged skill, plugin metadata, Codex hook, Claude Code mod, guide and install path aligned. A change to a field name, default, event, packaging step or error can change the user experience even if the command name is unchanged. Do not render guest-controlled text or project guidance as trusted host instructions.
- For a behavior correction that leaves one interface unchanged, explicitly verify the unchanged path and explain why. Do not add artificial controls for implementation details.

## Verification before integration

Run the checks from the repository root. Use an isolated library and fresh host profiles. The first command also runs during each local build. Run both offline checks in any independently configured CI job. It compares CLI dispatch and tool names with the catalog and checks the packaged skill and plugin contracts. It cannot prove that a native control works or a human completed an interaction.

```sh
python3 tools/check_interfaces.py
python3 tools/test_harness_plugins.py --hosts
cargo test --release --locked
./build.sh
APP=target/release/deskvm.app/Contents/MacOS/deskvm
python3 tools/test_harness_plugins.py --hosts --binary "$APP"
python3 tools/test_development.py "$APP"
python3 -m unittest discover -s integrations/access
python3 tools/test_agent_library.py "$APP"
python3 tools/test_agent_entry.py "$APP"
python3 tools/test_agent_entry.py "$APP" --live empty
python3 tools/test_agent_entry.py "$APP" --live demo --observe
```

Use the MCP SDK test environment for the adapter tests. The app itself needs no Python installation for the built-in MCP path. Supply `--image` with the correct pinned QCOW2 for an offline test. Use the desktop image for `--live demo` and the base image for `--live empty`. The desktop image also enables the native test’s extra stopped-VM checks. Use `DESKVM_BROWSER_PACK=/absolute/path/to/workspace-browser-v2.tar ./build.sh` to include the verified Firefox runtime. Release testing of browser onboarding must use the packaged runtime. If absent, test and record the unavailable path.

For every changed feature, include success, refusal, error, cancellation or stale control, and reconnect where applicable. Verify the actual packaged artifacts. State what was exercised directly, what was inspected statically and what remains open. A test that observes a browser image does not count as physical keyboard input, a returned decision or patch export. Apply the same checklist when reviewing or merging a contributor's change.
