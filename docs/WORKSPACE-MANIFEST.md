# One workspace, one manifest

Every Browser, Terminal and Agent workspace has a `deskvm/v1` manifest. The template defines the workspace. Values select the instance name, profile and allowed overrides. The app, local commands and owner-reviewed agent edits use the same saved document.

Choose **New Workspace → Browser**, **Terminal** or **Agent**. Each choice fills out the same editor. Use **Setup…** on a saved workspace or **Details → Edit setup…** on a personal instance to come back. **Open** resumes an instance with its original settings.

| I want to | In the editor |
| --- | --- |
| Change a name or starting site | Use **Visual**. Expand **Show limits** for VM settings. |
| Edit the full definition | Switch to **Code**. Changes appear in Visual when you switch back. Invalid edits stay in the editor for correction. |
| Choose a profile or a public option | Open **Values…**. You can also load or save a separate values file. |
| See what will run | **Resolved** shows the effective settings and review digest. |
| Keep this workspace for later | **Save workspace** stores the whole document without starting a VM or granting access. |
| Send someone a copy | **Export…** writes the full JSON document. Check public information, destinations and commands first. |
| Use another copy | **New instance…** takes the current settings. The original keeps its own disk and sign-ins. |

## Edit from a terminal

```sh
deskvm workspaces manifest init browser Accounts > accounts.json
deskvm workspaces manifest save new accounts.json -
deskvm workspaces list
deskvm workspaces manifest read ID > current.json
jq .manifest current.json > edited.json
# Edit the document in edited.json. Preserve template fields outside the change.
deskvm workspaces manifest save ID edited.json "$(jq -r .revision current.json)"
deskvm workspaces manifest preview ID
# Check the resolved settings and pass the returned sha256.
deskvm workspaces manifest start ID REVIEWED_SHA256
```

Replace `ID` with the returned workspace ID. `read` returns `id`, `revision` and `manifest`. `show ID` returns the document alone. A stale revision rejects the write, including one from a form left open while an agent edits the same workspace. Fetch the current revision and reapply only the intended changes. The review digest for `start` covers the resolved inputs. Each command works under `deskvm api workspaces manifest` too.

## Ask an agent for an edit

Give the native Claude Code or Codex plugin the workspace ID and a request such as “Change the default run limit to ten minutes. Preserve the other profiles.” The `workspace_manifest` tool requests one read. The Mac shows the entire document before sharing it with the chat, which can send it to a model provider. Check for sensitive metadata. A second decision shows the proposed and current JSON before saving. Declining a request ends that step. Creating a workspace takes a proposal with `workspace_id` set to `new` and `expected_revision` set to `-`.

An edit uses `workspace_id`, `expected_revision` and `manifest_json` containing the full document as a string. This tool has no inventory, file path, launch, credential or grant operation. Paired Python MCP clients still get redacted `workspace_profile` discovery only. A paired client can draft a file for the owner to review and import.

## Try a complete example

Open **New Workspace → Import setup…** and choose [workspace.json](examples/manifest/workspace.json). The **inspect** profile selects an offline, read-only copy. Under **Values… → Load values…**, choose [values.json](examples/manifest/values.json). **Resolved** now shows **report**, a ten-minute limit, a public setting and one command that can ask for a credential. Switch to **Code** to see both profiles. The example contains no executable or credential. Choose **Cancel** to discard it.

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

Use the full baseline, digest, saved version and profile returned by each step. Without a baseline, rendering is a policy preview. Declared dependencies require the saved files. Applying an agent manifest preserves the full source, including alternate profiles and choices. Only the selected effective profile enters the reviewed version available for pairing. A changed input or reviewed file identity requires a new digest. A matching digest alone establishes no authorship or user consent.

## Storage and existing workspaces

DeskVM stores public documents and immutable revisions in `$DESKVM_ROOT/.workspace-definitions-v1/sources.sqlite`. Back up the full root consistently with DeskVM stopped. Preserve this catalog together with instance metadata, disks and project baselines. History can retain earlier public values. Never put a secret in a manifest. Exporting a document does not include a VM, login, live key, baseline files or vault record.

An instance pins its reviewed revision. A grant also freezes the exact file baseline and policy. Updating a workspace changes future setup, including when preparing a fresh personal instance. Existing connections keep the permissions they were issued. Review a new connection for changed permissions and revoke old keys separately. Applying a change is never a way to revoke a grant.

DeskVM imports earlier app profiles and paired setups when first opened. An old resolved-only record can supply only the settings it retained. Import the original JSON if an earlier build discarded alternate profiles or choices. Older profile and project-template commands remain compatibility inputs. The running VM configuration and the reviewed grant are derived from the document at creation.

## Verification

`tools/test_workspace_manifest.py` exercises all three starters, a form-to-code round trip, owner API edits, stale writes, saved app revisions, restricted project versions and real Light and standard guests. The provider chooser is canceled before authentication. The native manifest decision test uses simulated decisions. No production account is required.
