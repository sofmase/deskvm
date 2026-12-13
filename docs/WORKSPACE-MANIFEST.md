# One setup, different instances

A workspace template describes what can run. Instance values choose one use of it. The review shows the resulting permissions before any connection is granted.

## Try a complete example

Open **Workspaces → New Workspace → Import setup…** and select [workspace.json](examples/manifest/workspace.json). Its first profile, **inspect**, opens a read-only copy offline. Choose **Values → Load values…** and select [values.json](examples/manifest/values.json). The review now shows **report**, a ten-minute limit, a public setting and one command that can ask for a credential.

The example only declares a command. It supplies no executable or credential. Choose **Close** to finish the preview. To run a real task, select your own reviewed code and connect a vault separately. Recheck any project that can read a real value.

| In the Library | On the Mac |
| --- | --- |
| New Workspace → Manifest… → Create draft | `deskvm workspaces manifest init agent Feature > workspace.json` |
| Open file… or Import setup… | `deskvm workspaces manifest render workspace.json` |
| Values… → Load values… | `deskvm workspaces manifest render workspace.json values.json` |
| Overview / Manifest / Resolved | Human summary / editable input / effective settings and review digest |
| Edit JSON… / Save JSON… | Edit or save the complete input locally |
| Values… → Save values… | Save just the instance inputs |
| Personal Details → Manifest… or agent Setup… | `deskvm workspaces manifest show ID` |

For each CLI command the local owner API accepts `deskvm api workspaces manifest …`. The JSON envelope carries `exit_code` and `output`. Project MCP clients retain read-only, redacted discovery via `workspace_profile`. They can propose the two files in chat. They cannot read the owner's inventory, approve a grant or silently select a vault login.

## What belongs in each file

The v1 format is strict JSON, limited to 128 KiB per input. It accepts no scripts, templating language, includes or host environment expansion. The CLI and Library use one parser and the same policy checks. Each input is data. Commands declared in a tool rule can run later in a guest.

- `apiVersion` is `deskvm/v1`. Use exactly one of `template.app` and `template.agent`. Start with `init browser`, `init terminal` or `init agent` to get current image pins.
- `values` can live in the same document. A second file **replaces the entire values object**. No hidden merge. Select a unique `name` of up to 40 letters, digits, underscores or hyphens. An agent also needs a named `profile`.
- A private app uses the [app profile](WORKSPACE-PROFILES.md) including its disk capacity, site and image pin. Its values can lower `cpus` and `memory_gib`. It has standard outbound networking, persistent private storage and no agent control. Agent-only keys are rejected.
- An agent template includes `image_sha256` and a [project specification](WORKSPACE-TEMPLATES.md). The project sets its VM, command and session limits, file policy, guidance, dependencies and outbound rules. The image pin follows the selected browser capability. The agent runtime manages its disk. The current guest image and browser runtime are checked again during version review.
- A profile can narrow the project ceiling. Values can further lower CPU, memory, `max_command_seconds` or `max_ttl_seconds` and select `read_only: true` or `offline: true`. Going offline drops all destinations, tool rules and vault access. A task cannot add destinations, change the provider, skip approvals or request a writable copy from a read-only profile. Choosing another profile is a new owner review.
- `project.ceiling.env` contains **public command settings**. Use upper-case `APP_`, `PROJECT_` or `WORKSPACE_` names. Set up to 16 entries totaling 2 KiB, up to 256 bytes each. The optional `choices` map lists allowed values per variable, including its default. Only those choices can be overridden by `values.env`. The settings reach commands inside the Linux guest and are readable by project code. They can be saved on disk. Name checks cannot identify every secret.

## Follow a secret reference

In the example, the `report` profile allows the internal vault alias `report-reader`. The binding gives the command a local name, `report`. Its [Direct](DIRECT.md) rule names the exact argument list, the variable `REPORT_TOKEN` and the decision `ask`. The user connects Keeper inside the separate vault VM, selects the record for that alias and can approve a matching invocation. Only the command and its children receive the value through this delivery mechanism. They can copy or reveal it. For compatible HTTPS GETs, [Brokered](BROKERED.md) uses a placeholder instead.

`vault_provider` optionally pins `keeper` or `bitwarden` for the local vault route. It applies to the run as a whole. Omitting it lets the owner select a provider at connection time. Never put a login, client key, vault record password or access token in the setup. Review all command arguments, public values, trust material, alias names and destinations before sharing. Prefer [portable export](PORTABLE-SETUPS.md) for another Mac. A local manifest can contain custom transport settings.

## Apply a reviewed setup

For a personal app, render the manifest and pass its `sha256` to `apply`. The CLI creates a stopped VM. **Create & Open** in the Library opens the app. Existing names are protected. New instances use clean disk bases.

For agents, the Library offers **Review files…**. Choose Git folders and inspect the captured files and limits. A single folder uses its tracked working tree. Multiple folders use committed content. A saved baseline in the values selects an existing reviewed copy on that Mac. The review can save a version without issuing a connection. **Grant access** is a separate owner decision. A paired agent or person starts the actual instance using that connection. No private folder path comes from the manifest.

```sh
deskvm project preview ./project WORKTREE
deskvm project save ./project WORKTREE BASELINE
# Put that baseline digest in values.json as "baseline" before rendering.
deskvm workspaces manifest render workspace.json values.json
deskvm workspaces manifest apply workspace.json values.json REVIEWED_SHA256
deskvm workspace template pair VERSION PROFILE HARNESS PROJECT NEW_KEY_FILE
```

Use the full baseline, digest, saved version and profile returned by each step. Without a baseline, rendering is a policy preview. Declared dependencies require the saved files. Applying an agent manifest stores only the selected effective profile. It cannot authorize a broader sibling. A changed input or reviewed file identity requires a new digest. The digest detects changes. It does not authenticate who wrote a file or who operated an owner CLI.

**Keep the original template in version control.** `show` accepts a personal definition ID, a saved project version or a current linked agent workspace ID. It reconstructs a usable setup from saved settings. The chosen profile and values can already be resolved. An existing connection keeps its reviewed permissions. Editing the draft does not change a live run, an existing grant or the original template file.

## Verification

`tools/test_workspace_manifest.py` checks the two example files, refusal of stale or expanded values, a private VM, the native controls, command environments in Light and standard Linux guests, scoped discovery and a provider-specific chooser canceled before authentication. The provider lookup remains an owner step. No production account is needed.
