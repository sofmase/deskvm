# One workspace, separate instances

For a reusable setup with instance values, open **New Workspace → Manifest…**. [Compare the overview, JSON and resolved permissions](WORKSPACE-MANIFEST.md).

A workspace defines what opens, which files it starts with and how it can use a service. An instance is one working copy. A browser instance can last for months. A development instance might last for one build.

| Task | Start | Finish |
| --- | --- | --- |
| Use a separate identity | Create **Browser**. Sign in inside that window. | Reopen its Mac shortcut to keep the session. Sign out at the provider to terminate it. |
| Build a feature | Ask the plugin to set up a workspace. Review the Git folders. | Inspect or export the patch before releasing the instance. |
| Use a private package | Set up the workspace once with tool access. Start it with **Use in chat…**. | Disconnect the vault when done. Review access history. |
| Get a human decision | Ask for help and wait. | Continue with the same page and fresh lease only after the person returns control. |

## Use your own workspace

**Open** resumes the instance you selected. **Details → New instance…** creates another from the same settings on a clean base. Once two exist, select **Instances** to see their names and states. Reopening keeps files and sign-ins. Starting fresh does not copy a used disk. [Prepared disks](PREPARED-APPS.md) reduce repeat setup work. The first build and each boot take time.

For an owner-authored workspace, create a file, review the exact digest, then choose the ID and an unused instance name.

```sh
deskvm profile browser "Accounts" > accounts.json
deskvm profile review accounts.json
deskvm profile add accounts.json REVIEWED_SHA256
deskvm workspaces list
deskvm workspaces new accounts-one REVIEWED_SHA256
deskvm personal open accounts-one
deskvm workspaces show REVIEWED_SHA256
```

The same owner calls are available with `deskvm api`. A workspace can have zero instances. Removing a saved profile leaves existing instances intact. Matching app settings on disk can still supply an exact definition. The private vault VM stays out of this catalog. With the app closed, `live=false` means only local personal definitions and disks are listed. `unavailable=true` warns of a partial result. The owner inventory includes names and opaque identities, so keep it off public logs. Agents cannot enumerate it.

Use **Details → Prepare in background** to start a Browser or Terminal before opening its window. The VM stays on and uses its normal network. **VM storage** shows [disk space and related instances](PREPARED-APPS.md#trace-a-disk).

## Let the agent set up a workspace

Ask “Build the export feature in a reusable workspace. Let me choose the two repositories.” The agent calls `acquire_workspace`. A source such as `development` needs Mac review. An empty offline workspace can start immediately.

```json
{
  "request_id": "feature-1",
  "source": "development",
  "setup": {
    "name": "Reports",
    "read_only": false,
    "guidance": {
      "purpose": "Build reports across the API and dashboard",
      "use_when": "Working on the export feature",
      "stop_when": "The patch is ready for review"
    }
  }
}
```

Only `name` is required inside `setup`. Guidance describes intent. It cannot authorize a tool or a destination. Review the included files. For this chat the original reviewed baseline remains reusable until revoked. To retry, repeat the exact call. To run another clean instance in this chat, keep the original source and setup, change `request_id` to `feature-2` and add `"reuse":"feature-1"`. This reuses the original snapshot. Review another snapshot for newer commits. The native offline starter never attaches a credential.

## Give a tool access

1. Choose **New Workspace… → Agent**, or **Agent** on an empty list. Choose one or more Git folders. Check **Set up secrets and network** for a standard workspace. Light stays offline.
2. Configure the resource name, command and approval policy. For example, let `yarn install` fetch a private package. Use [Brokered](BROKERED.md) for supported authenticated reads. A placeholder goes to the guest command. The vault authenticates allowed HTTPS GETs. Use [Direct](DIRECT.md) for a trusted command that requires a real environment variable or temporary file. Its children can copy that value. A workspace definition never needs the secret text.
3. Review the files, network destinations, tool rules and limits before granting. Choose **Use in chat…** and copy the offline or approved HTTPS request. Add your task in a chat with the installed plugin. Confirm on the Mac. A copied ID alone cannot launch an instance. For a configured Python client, **Connection settings…** remains available.
4. For local vault rules open the running task, choose **Connect vault…**, and select or confirm the records in the [vault VM](LOCAL-VAULT.md). A saved mapping is a reference. The person still activates it for that run. The agent runs the ordinary command. No separate package request is needed. Approval can be automatic or requested under the reviewed rule.
5. Revoke the original grant in **Settings → Agent connections** to end future use. Deleting an instance, revoking a project and invalidating a credential at the provider have different effects.

For a code-defined setup, use [portable definitions](PORTABLE-SETUPS.md) and [project templates](WORKSPACE-TEMPLATES.md). Review the pins and connect through the Mac to make a definition available for native requests. External CLI client files remain associated with their original adapter.

The native request uses `source=workspace` with the exact owner-supplied `workspace_id`, a new `request_id` and either `offline` or the explicitly requested `approved_https`. No model-selected key file or owner operation is accepted. A new acquisition needs a native decision. An exact retry uses the same request and broker result. A saved ID refers to one grant, even when two projects share a name. A local receipt references that grant. Each call rechecks the existing client and the chat's run binding. The regular plugin exposes its documented tool subset. Use a paired adapter for separate resource requests, adoption and project discovery.

## Where outbound rules apply

| Workspace | Current outbound behavior | What the owner can choose |
| --- | --- | --- |
| Personal browser or terminal | Standard outbound network. The start site sets a landing page. | See **Details**. There is no per-site allowlist for these apps. |
| New chat setup or Light | Offline. The preview page is local to the guest. | Select the source and browser support. No outbound upgrade inside an existing run. |
| Standard agent workspace | Offline unless a reviewed policy and the launch request both allow HTTPS. | **Set up secrets and network** during creation, or **Tool access…** during review. Allowlisted tools and destinations follow the approved contract. |
| Vault VM | Connects to the provider and supported brokered destinations. | Confirm the selected account, record and target for the active run. |
| General VM or Quick Launch | Uses its VM's own networking. | Manage it in **Advanced → Virtual machines**. |

The standard agent HTTPS policy does not apply to other VM types. A Direct tunnel limits the approved host. It cannot restrict every application action. Brokered reads cover the supported GET rules. Personal apps still need a separately tested destination policy if the organization requires one.

## Take over, then return

Open the request in **Workspaces → Review**. Opening the request leaves control unchanged. **Take control** opens the local Firefox preview on a browser question. On return, the agent checks `workspace_decision` and obtains a new lease for the same run. On decline it must stop the requested action. End the instance to stop the task.

During human control the broker refuses agent observation, input and new commands. Existing guest software, the page and the Mac remain trusted for anything entered. An agent-created page could retain typed data. A signed-in page can authorize actions after return. Never use a real password in an agent-built page. The managed preview serves local files. Use a separate personal browser for private web logins.

## Check the behavior

The [interface tests](INTERFACES.md) cover clients and platform requirements. Use isolated test roots and synthetic records. `tools/test_prepared_apps.py` checks disk independence. `tools/test_agent_entry.py --live empty` checks exact replay, fresh instances and cross-chat rejection. `tools/test_workspace_journey.py --binary APP --template BASE --desktop-template DESKTOP` opens the local invoices fixture, verifies that agent actions pause and resumes the same page. It simulates user input and return. It performs no external sign-in.

Managed deployment, organizational identity, centralized approvals and arbitrary internet sign-in remain outside this local flow.
