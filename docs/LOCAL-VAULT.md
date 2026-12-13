# Connect a vault to a development run

A [workspace manifest](WORKSPACE-MANIFEST.md) can pin a single provider in `project.ceiling.vault_provider`. With `keeper` or `bitwarden` set, the chooser and runtime require that provider. Sample data is available only when the provider is unpinned.

On one trusted Mac, let an agent run a normal command with an environment variable or temporary configuration file. The owner chooses the records in a separate vault VM. A local Direct or Brokered profile needs neither a customer gateway nor a separately installed proxy. A paired standard workspace and a dedicated vault VM are required. Use synthetic data for evaluation.

## First run

Use **Add Brokered…** for [reads with a placeholder](BROKERED.md). The vault checks each GET to one approved service. Use the Direct example below only when the tool and its children can be trusted with the credential. See **Run details → Access history…** for the recorded decisions and outcomes.

1. Choose **Workspaces → New Workspace… → Agent**. Select a standard workspace and check **Set up secrets and network**, or choose **Tool access…** during review. Set **Source** to **Local vault**. Enter a short resource name such as `packages`. Keep the proxy port blank for the built-in transport, or enter your required loopback CONNECT proxy port. Keep secrets out of this dialog.
2. Choose **Add Direct…**. Pick the resource and enter the exact command. For a terminal tool this might be `python3 check.py` with the variable `TEST_TOKEN`. For a package manager use [the Yarn setup](DIRECT.md) and pin any required executables. Only list the hostnames the tool needs. With no destinations the command has no outbound network. Choose **Ask me** or **Allow automatically**. Review the resources, tools and files before granting access.
3. Have the paired agent acquire the approved HTTPS profile. Once it is ready, open **Workspaces → Run details → Connect vault…** in the main Library. Check the project, controller and run. **Use sample data** supplies the same fixed test password to every alias for this run. Use it only with a test project. This choice opens a second VM and never signs in to a provider. First startup may download the image and install prerequisites.
4. For a test account, choose **Bitwarden** or **Keeper** instead. Follow the [provider sign-in steps](PERSONAL-VAULTS.md) inside DeskVM Vault. Review the commands and destinations for each alias. Search for a login, type `*` to list all eligible logins or press Enter to skip. Only the password field is eligible. Type `connect` for this run or `remember` to save the choices for a future review. The terminal must stay open.
5. Wait for **Local vault connected** in Run details. The agent executes the reviewed argument list normally. In Direct mode each matching invocation resolves the selected credential before launching the tool, including on a cache hit. **Ask me** also requires **Send secret once** for each requested credential. Review the command, target and delivery method first. Denial stops the invocation. A connected console can have skipped resources.
6. Use **Disconnect vault** or close the vault console to stop new deliveries. **Settings → Secrets → Cancel Request** also cancels setup. One console can serve one current controller of one run at a time, for up to 15 minutes within the lease. Reconnect after changing control. A new run or a fork starts disconnected. Review the result before releasing the workspace.

## What gets saved

The vault guest can sync the account's accessible records, maintain a provider cache and remember its device. Use a minimal test account. Remembering a choice stores hashes of the provider, account, reviewed client and policy, alias, record ID and revision in that guest. These identifiers are metadata. Type `review` at the next prompt to reuse unchanged choices, then confirm them again. A changed account, connection or policy requires a new selection. A changed record requires selection again. Type `forget` to clear that connection's remembered choices without sending a value. Skipping a record for one run leaves previous saved choices intact unless you replace them with `remember`.

No unattended provider enrollment is granted. The guest client may enumerate or cache many records during sign-in. Direct sends the selected field to the command. Brokered uses the field in the vault VM to authenticate a read. The issuer checks the selected revision again at use. Changed, unavailable or expired entries fail closed. An unavailable provider never switches to the example or to an external gateway.

## Owner and agent interfaces

The owner can open the chooser with `deskvm personal vaults --run SESSION VERSION` or `deskvm api personal vaults --run SESSION VERSION`. Use the current session ID and version from owner Activity. The response means the chooser was scheduled. It grants no access. The owner makes the selection in the app and vault guest.

A paired agent reads `workspace_profile`, checks `policy.local_vault` and acquires `approved_https`. Check `workspace_status` for `workspace.local_vault_connected` before a credentialed command. This flag reports a session, never a record inventory. The agent uses `execute_in_workspace` with the reviewed arguments. Standalone GET, resource retrieval and mediated rules are unavailable on this route. Use a separate gateway profile for those jobs. Neither the starter nor Light can connect to this vault.

The following fragment belongs in a [template ceiling](WORKSPACE-TEMPLATES.md). Include the same entry in the selected profile's `https_hosts`. The reserved name is a policy identifier. DeskVM never resolves it through DNS. Add only the exact public destinations used by a command to both its `connect` list and the approved hosts.

```json
{
  "outbound": {
    "local_vault": true,
    "proxy": null,
    "hosts": ["vault.deskvm.invalid/deskvm/v1/packages"],
    "bindings": [{"name":"packages","destination":"vault.deskvm.invalid/deskvm/v1/packages"}],
    "tools": [{
      "argv":["python3","check.py"],"approval":"ask",
      "direct":[{"resource":"packages","env":"TEST_TOKEN"}]
    }]
  }
}
```

## Limits and checks

- **Trust.** The vault guest verifies a local test envelope before reporting ready. That check confirms its local crypto and listener. It cannot validate a provider until the account is connected. The worker checks the live grant, lease and activation. For Direct it passes a fresh recipient public key to the guest over the existing administrative channel and relays a sealed value. The owner app holds a file lock for the current activation. A stale file cannot reopen it. The host controls both guests, input, display and storage. This is unsuitable as a replacement for a required privileged device.
- **Direct exposure.** The command, its children and installation scripts can read and copy the real value. A file can survive in caches or project output. Disconnecting cannot recall any copy or reverse an operation. For an untrusted build choose an offline workspace, or an independently controlled [mediated read](TOOL-ACCESS.md).
- **Network.** The built-in transport connects through the Mac to the checked numeric address on TCP 443. It validates all DNS answers against the public address policy. A configured proxy remains mandatory with no fallback. The guest client must honor HTTPS proxy variables and validate TLS. A tunnel does not enforce URL paths or application behavior. Direct tunnels carry no substitution. Brokered uses the vault TLS client to add the header.
- **Verification.** Run `python3 tools/test_issuer.py` with cryptography 40 or later. Run `tools/test_local_direct.py --binary APP_EXECUTABLE --template BASE_IMAGE --desktop-template DESKTOP_IMAGE` in the [test environment](INTERFACES.md). This uses a sample vault VM, exercises approval and disconnect and cleans up its own VMs. Add `--node NODE --yarn YARN_JS` for an isolated TLS registry through a fixture proxy, the ordinary MCP install and a controller change. Add `--brokered` to that test for per-read approvals, dynamic package metadata and the local history. The fixture uses no production IAM or live vault accounts. A physical review and signed-off staging enrollment remain open.
