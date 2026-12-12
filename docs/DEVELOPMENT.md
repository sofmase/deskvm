# Develop a feature across repositories

For an ordinary package install with dynamic metadata, review [Brokered GETs](BROKERED.md). For a trusted command with a real credential, use [Direct](DIRECT.md). [Share a setup](PORTABLE-SETUPS.md) without transferring a grant.

If release downloads require sign-in, [install the verified Debian image](DEBIAN-IMAGES.md) before first use.

Ask your agent to add a filter to a dashboard and the API that powers it. Choose the repositories. With [tool rules](TOOL-ACCESS.md) on a paired workspace, the agent runs `yarn install`. With [Direct](DIRECT.md), the approved command receives its credential at launch. A mediated rule resolves a credential on the first configured read.

| What you need | Start here | What the agent receives |
| --- | --- | --- |
| Change two local projects | **Development** in the built-in agent | The reviewed contents of each latest commit in its own folder, offline |
| Reuse the setup | **Settings → Agent connections → Add project…** | A fresh copy of a pinned version with the reviewed limits |
| Provide an environment variable or file | **Tool access… → Add Direct…** | A real secret for the trusted command and its children |
| Run a configured tool | **Tool access… → Access gateway → Advanced… → Tool rules** on a standard connection | A local endpoint for configured reads |
| Get one private build input | **Tool access…** on a standard connection | After approval, one digest-checked file in the guest |
| Check a development deployment | A separate named read | One configured number, such as ready replicas |

A paired agent can also run [local Direct](LOCAL-VAULT.md) with a second vault VM, without operating a service. The first two paths work locally without a DeskVM account. Named reads need the [self-hosted service](../integrations/access/DEVELOPMENT.md), authentication at the gateway and a loopback CONNECT proxy. The local demo uses synthetic data. Keep personal vault sign-ins separate.

## Two projects in one workspace

For the paired workflow select both Git roots in **Settings → Agent connections → Add project… → Choose folder…**. Review their commits, then set up [independent command credentials](DIRECT.md#two-projects-and-two-independent-decisions). The agent can install locked dependencies, edit the two copies and run tests. Only the separate diagnostics command receives the optional development credential, subject to its own approval.

## Start from chat

> Create a DeskVM workspace to add an overdue filter to the dashboard and API. I'll select the folders. Run local tests, show me the changes and stop before exporting.

In a chat with the [updated plugin](AGENT-START.md), the agent calls `acquire_workspace` with `{"source":"development","request_id":"filter-1"}`. Select the Git roots together in the Mac folder chooser. Compare the folders, commit IDs, included files and exclusions. Cancel if a tracked file contains secrets. Choosing **Share development copy** gives this chat a writable offline Light copy. Wait for the workspace to become ready. In this example the guest has `/workspace/dashboard` and `/workspace/api`. It gets no mapped Mac folders, Git metadata, uncommitted edits, untracked files or symlink contents. A committed credential would still be copied.

Each folder name must be distinct ignoring ASCII case. Choose 1–12 Git roots. Names accept ASCII letters, numbers, spaces, dots, underscores and hyphens, up to 96 bytes. No leading dots or edge spaces. The combined limit is 4,096 regular files, 4 MiB per file, 32 MiB total. A new commit changes the review digest even if its files are identical. Use the single-project path for tracked working-tree edits. A host CLI or chat provider outside DeskVM may have its own access to the Mac.

After testing, use **Run details → Review patch…** to inspect and export changes before release. Apply reviewed changes in their corresponding projects. Keep publishing in the existing CI pipeline. Ending the VM does not remove an approved baseline, saved result, exported file, chat history or connection. Revoke unused connections in **Settings → Agent connections**.

## Reuse a development profile

1. Choose **Settings → Agent connections → Add project… → Choose folder…**. Select several roots for a combined HEAD copy. For a single folder explicitly choose the latest commit or the saved tracked files.
2. Select a standard VM for resource requests. Keep Light offline. Choose **Review files**. Use **Add guidance…** for the job, when it applies and when to stop. Guidance is visible to the model and cannot enforce policy.
3. For named reads, choose **Tool access… → Access gateway**. Supply the operator's gateway DNS name, comma-separated bindings such as `packages=ui-kit, status=dev-ready` and local CONNECT proxy port. Never enter a token or a vault record. The left side is the name used by the agent. The right side is the alias configured on the gateway. A single alias such as `ui-kit` uses that name on both sides. Review the names and exact URLs. Clear all four fields to remove the route before saving.
4. **Save template** pins the setup without issuing a key. When the selected profile is writable, its extra read-only `inspect` alternative stays offline. **Grant access** pairs just the reviewed selection. The owner configures the [paired adapter](AGENT-SETUP.md) locally. Never send a pairing key in chat.
5. To change an existing setup, review a new version, grant a new connection and revoke the old one separately. Editing the profile or deleting a template cannot recall a previous grant.

## Owner CLI and local JSON API

Open the DeskVM Library first. Pairing requires the Library to be running. Save the specification shown below as `feature.json` in the current directory. Choose a private key destination outside both repositories.

```sh
deskvm project bundle-preview ./dashboard ./api
# Inspect the file list, commits and the baseline digest first.
deskvm project bundle-save "$REVIEWED_DIGEST" ./dashboard ./api
deskvm workspace template preview "$REVIEWED_DIGEST" ./feature.json
# Inspect the profile limits and the version separately.
deskvm workspace template save "$REVIEWED_DIGEST" ./feature.json "$REVIEWED_VERSION"
deskvm workspace template pair "$REVIEWED_VERSION" work Editor feature ./feature.key
```

`deskvm api project bundle-preview` and `deskvm api project bundle-save` accept the same arguments. Check the envelope's `exit_code`. These are local owner commands. An agent cannot supply Mac paths or approve the copy over MCP.

Example `feature.json` with illustrative values. Use your approved gateway and proxy. Omit `outbound` and `https_hosts` for a local offline template.

```json
{
  "name": "Feature development",
  "environment": "Debian 13 arm64",
  "ceiling": {
    "outbound": {
      "hosts": ["gateway.example.org/deskvm/v1/ui-kit", "gateway.example.org/deskvm/v1/dev-ready"],
      "bindings": [
        {"name": "packages", "destination": "gateway.example.org/deskvm/v1/ui-kit"},
        {"name": "status", "destination": "gateway.example.org/deskvm/v1/dev-ready"}
      ],
      "proxy": "127.0.0.1:8080"
    }
  },
  "profiles": [
    {"name": "inspect", "read_only": true},
    {"name": "work", "https_hosts": ["gateway.example.org/deskvm/v1/ui-kit", "gateway.example.org/deskvm/v1/dev-ready"],
     "guidance": {"purpose": "Build the feature across the API and dashboard",
                  "use_when": "Local development and tests",
                  "stop_when": "A test requires a production account or a deployment"}}
  ]
}
```

## Run a tool normally

Add a [Direct rule](DIRECT.md) for a normal installation, or use [mediated tool rules](TOOL-ACCESS.md) for fixed reads. Use **Advanced…** for executable pins and JSON. When `policy.tools` matches the task, acquire `approved_https` and call `execute_in_workspace` with the exact ordinary argv. The tool triggers any reads. No explicit resource request or grant parameter is needed. An `ask` rule waits for the owner. The example above demonstrates the separate explicit path.

## Request a single file or number explicitly

1. Read `workspace_profile()` before starting. Check the limits and `policy.resources`. Only bindings whose destination appears in the selected profile are included. The offline `inspect` profile has none. Older profiles may list only `policy.https_destinations`. Start with the `approved_https` network profile only if the job needs the option to request a read. No secret is fetched during discovery, startup or approval.
2. If the task specifically needs one file outside a configured tool, call `request_workspace_resource` with the current lease, a fresh request ID, operation ID and `resource="packages"`. The profile resolves the exact destination. For older profiles, `request_workspace_https` takes the reviewed `host` instead. A bare DNS entry would permit any path on that host. DeskVM rejects mixing the two forms for one host in the same policy.
3. The owner checks the exact destination and operation under **Run details** and chooses **Allow GET once** or denies it. A grant lasts at most five minutes and is tied to this run, version and operation. A mismatch is refused before a GET. Revoke an unused grant before requesting another.
4. For a package, call `fetch_workspace_resource(lease, request_id, sha256)` with the independently reviewed lowercase SHA-256. The adapter uses the approved destination, verifies the bytes in the guest and writes a fresh private file under `/tmp`. Its normal stdout is a JSON receipt with path, size and digest. It does not install or extract the file. Retry with identical arguments while the grant is current to recover the recorded result.
5. For a number, request the separate `status` resource when needed. Use `execute_in_workspace` with the matching operation, the request ID as `network_grant` and `["/usr/local/bin/deskvm-get","https://gateway.example.org/deskvm/v1/dev-ready"]`. Deep Agents exposes `request_workspace_resource`, `request_https_access`, `fetch_workspace_resource` and `fetch_approved_text`. The [CLI protocol](GUIDE.md#approve-a-guest-https-request-from-activity) uses the same grant checks.

## Scope and trust

Choose your Git client, dependency manager and their sign-in methods when preparing the environment. In one setup, `packages` means a private build of a library. In another, the same request can use a different registry and vault. The service operator configures the endpoint, credentials and allowed result. A new gateway path requires a new profile review. A named read supplies a pinned file or one number. A configured tool can consume the result during installation. A read cannot sign a CLI into an account or authorize a deployment. A writable copy authorizes changes to guest files only.

For mediated reads the provider credential stays on an independently administered service. Direct deliberately supplies the actual value to the command. Its children, including installation scripts, can read or retain the value. Returned data is visible to the guest and the Mac. A compromised guest could read the artifact or print it. A compromised host can control local execution and approvals. Keep required admin devices, independent approvals and external provider controls in place.
