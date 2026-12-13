# Share a workspace setup

Open **Details → Manifest…** to view a [workspace manifest](WORKSPACE-MANIFEST.md), save a reusable copy or create another instance with lower limits.

For paired projects, [draft, export or compare setups](PORTABLE-SETUPS.md). Recipients supply their own files, connection and vault selections.

A **profile** describes a job and its starting conditions. A **workspace** is a particular place to do that job. **Access policy** decides who may use a resource, when and subject to which approval. A profile can describe an intended limit. Only an enforcing system can apply it.

| Start here | What you can give someone | What stays separate |
| --- | --- | --- |
| [Workspaces](PERSONAL-WORKSPACES.md) | A reviewed browser, terminal or service check setup | Sign-in, disk, SSH enrollment, vault record and current session |
| [Project copies](AGENT-START.md) | A fresh offline environment or an approved copy of project files | The chat app, its credentials and its other tools remain on the Mac |
| [Project templates](WORKSPACE-TEMPLATES.md) | A reviewed baseline and a bounded access profile for a paired project | An individual pairing and a lease for each run |
| [Development](DEVELOPMENT.md) | A reviewed set of repositories and optional access to named build inputs or metrics | Each mediated network read needs a new grant. Provider access for these reads lives on the operator service |
| [Local Direct](LOCAL-VAULT.md) | Select the alias and command in advance. Confirm login choices in the vault VM per run | The command can copy the credential. Changes of control require a new connection |
| [Personal vault](PERSONAL-VAULTS.md) | A person can confirm delivery of one login in a dedicated VM | The destination can see or save the value. The Mac administers both VMs |
| [Service check](../integrations/access/README.md) | An enrolled person or delegated agent can request one health result | The operator's service uses the key. Authorization and the record stay with that service |

## I want a private browser

In **Workspaces**, choose **Browser** on first launch or **New Workspace… → Browser** for a single app. For reuse, go to **Settings → Saved setups → New profile… → Browser**. Name it *Admin Browser*. Add a starting host if useful. You can describe the purpose, when to use it and when to stop. Leave all three blank to omit guidance.

Review the host, app, disk and network settings. **Save Profile** stores a local definition only. **Save & Create** also creates a fresh workspace. The shortcut opens that workspace again. Sign out at the website when finished. If the same account has elevated privileges in the daily browser, those privileges still apply. Separate identities or provider-side controls determine effective roles.

## I want to give a colleague the same setup

Choose **Details → Reuse & updates… → Save to setups** to reuse an existing setup, or **Export Profile…** to share the file. Inspect names, destinations, aliases and guidance for internal information first. In **Settings → Saved setups → Import Profile…**, the recipient reviews the file. Check the digest over a trusted channel. A matching hash confirms the content, not the author's identity. Each person gets a fresh disk and signs in separately. A check needs its own enrollment.

For an agent-assisted setup, ask “Draft an Admin Browser profile for admin.example.org. Show the review and stop before saving.” Use an explicitly authorized local CLI or the personal UI. A chat connected solely to the starter MCP server can explain the route but cannot read the personal catalog or create a privileged app.

### Rehearse without a login

```sh
deskvm profile browser "Admin Browser" admin.example.org > draft.json
deskvm profile describe draft.json "Manage a test group" "An approved request arrives" "Sign out when done" > admin.json
deskvm profile review admin.json
```

After checking the exact review, substitute the printed digest for `REVIEWED_SHA256`. Save and creation are separate decisions.

```sh
deskvm profile add admin.json REVIEWED_SHA256
deskvm profile list
deskvm profile show REVIEWED_SHA256
deskvm profile export REVIEWED_SHA256 > team.json
deskvm profile create demo-admin REVIEWED_SHA256
deskvm profile remove REVIEWED_SHA256
```

`create` creates a stopped VM and prints the shortcut path. `remove` forgets only the saved definition. Neither deleting a profile nor stopping a VM revokes a website session or an external policy. `deskvm api profile list` and the other owner API equivalents return JSON. See `deskvm capabilities personal-profiles`. Existing `personal template` files and command names continue to work.

## I want an agent to choose the right workspace

Start with the [chat demo](AGENT-START.md). For regular work, connect an approved project or a version of a [project template](WORKSPACE-TEMPLATES.md). Record the purpose, a trigger and a stop condition. For example, “Run the prepared payments tests. Use on test failures. Stop and show the diff before export.” Review the copy and limits separately. Keep secrets out of prompts and shared metadata.

When available, the paired model calls `workspace_profile` with no arguments. It sees its project's guidance and reviewed limits. It cannot enumerate other connections or start work with that call. Treat text as untrusted context. The profile name does not restrict a shell, a network destination or a provider account. Select a read-only project or an approved write scope explicitly.

A profile can supply tools and name the resources a job needs. The agent runs an [ordinary command](TOOL-ACCESS.md). The operator configures the credential source. The owner chooses automatic or per-use approval for the command. Explicit file requests still require a decision.

For a feature touching the dashboard and API, ask the agent to request a Development copy. Choose both folders in the Mac review. When a private package or a development metric is needed, an explicitly paired job can request the corresponding named read. The profile describes what is available. Opening the workspace does not fetch provider records. [Configuration and limitations](DEVELOPMENT.md)

## Revisions and withdrawal

A template is the versioned setup used to create a workspace. Personal profiles are indexed by their reviewed SHA-256 under `.profiles` in the DeskVM root. A changed description changes the digest. Use a new revision, compare the setup, create alongside the old one and verify before switching. Review the new base image pin. A pinned image does not freeze packages that update after boot. Reauthorize any changed check binding. Existing disks are unaffected. Project baselines use [their own version and pairing controls](WORKSPACE-TEMPLATES.md).

There is no hosted team directory in this release. The saved catalog is local. For group assignment, multi-step approvals and lifecycle design, see the [delivery plan](WORKSPACE-ROADMAP.md) and [cloud proposal](CLOUD-DESIGN.md).
