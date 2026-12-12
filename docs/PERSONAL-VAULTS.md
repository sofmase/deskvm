# Personal vaults

**Start with a person or a result.** This guide covers personal login delivery. The destination receives the value. To share only a health result, use the [separate service](../integrations/access/README.md). A [saved profile](WORKSPACE-PROFILES.md) carries neither vault secrets nor consent.

Pick an existing login for one use in a dedicated browser or terminal. DeskVM creates a separate Debian VM called **DeskVM Vault** for the provider client and the record picker. The Mac coordinates a delivery between two local VMs. Use a trusted Mac and test data. No browser extension, DeskVM cloud account or enterprise secrets service is required.

For an agent requesting a private build input, configure a [named development read](DEVELOPMENT.md) on an operator service. For a trusted command that needs a real credential, the owner can separately [connect a local vault](LOCAL-VAULT.md) to one run. A personal pairing never transfers to an agent. Keep logins out of chat.

## Try it without an account

1. Open **Quick Launch → Manage Workspaces…**. Choose **Terminal** directly on first launch or under **New Workspace…**. Create a dedicated terminal.
2. Click **Details → Use Secret… → Try Example**. The vault VM opens. Press Enter to list the example login. Type its number and press Enter.
3. Review the destination in the **DeskVM Vault** window. Type `use` for one delivery or `remember` to also remember the pairing. Enter alone cancels. You may need to switch back to the vault window after the destination opens.
4. In **Use once** in the terminal VM, enter `wc -c` and confirm with `run`. The example prints **18**, the byte count of the synthetic input. Use this walkthrough only with the example.
5. To try the reverse path, choose **Settings → Secrets → Try Example**. Select the record first, then choose a workspace. You can also create a new terminal or a browser for `example.org`. Review the new VM on the Mac before confirming delivery in the vault.

The example uses synthetic data. Initial VM, package and browser setup may need a network connection. The example provider never contacts a vault service and never replaces a failed real connection.

## Connect a personal account

Choose **Settings → Secrets → In my browser or terminal** to start from a record, or **Details → Use Secret…** on an eligible workspace to preselect the destination. Pick **Connect…** for one provider. Enter account information only in the guest provider flow. First use installs software inside the vault VM and may take several minutes. Normal provider plans, region settings, authentication requirements and device limits apply.

| Provider | First use | Later use |
|---|---|---|
| [Bitwarden Password Manager](https://bitwarden.com/help/personal-api-key/) | Try email and master password inside the vault VM. The CLI receives the password over stdin. Accounts that require extra verification can use the personal client ID and secret, then unlock with the master password. No automatic fallback. See [CLI challenges](https://bitwarden.com/help/cli-auth-challenges/). The integration uses the official [CLI JSON commands](https://bitwarden.com/help/cli/) without starting a vault HTTP listener. | Unlock to sync. A blank password opens a sign-out option. The client is asked to lock at the end of the request. |
| [Keeper](https://docs.keeper.io/keeperpam/commander-cli/overview) | Enter the email address and follow the Commander SDK prompts, including device approval if requested. | The client uses its guest-side device configuration. Interactive session state is cleared when the picker finishes. |

Provider verification is synthetic. The dedicated picker does not implement the Bitwarden browser SSO callback. This preview targets default service regions and interactive login records. Bitwarden organization items, reprompt items, archived and deleted items are excluded. Keeper needs permission to view the record and a supported password or typed login record. No passkeys, TOTP seeds, attachments, notes or arbitrary custom fields are delivered. The picker rechecks the record after approval. A changed revision needs a new selection.

## Choose how to use it

- **Browser.** A dedicated browser needs a starting hostname. The record must have a matching HTTPS hostname. A subdomain, a different port or a lookalike site does not match. Bitwarden URIs with explicit path, exact, regex or never-match rules are excluded from browser matching. Use a matching new browser if the original browser starts blank. Inspect the actual Firefox address before typing `site` in the destination helper. Arm one field at a time, then middle-click the correct field in Firefox within 20 seconds. On a Mac trackpad try Fn-click. Skip a field with `s`. The helper uses the Linux primary selection. A clipboard manager or another guest application may consume or retain it. If it fails, stop and check the guest. There is no fallback to the Mac clipboard.
- **Terminal.** Only the password field is supplied. Enter a command directly to use standard input. Alternatively enter `:env TOKEN_NAME` or `:file .npmrc` first, then the command. File mode writes the entire password field to a private file in a temporary home under guest shared memory. Use a complete configuration record for this format. Children can read and copy the real value. The helper removes the temporary home on normal exit. These options do not apply to a paired agent, which uses [Direct rules](DIRECT.md). Review the command and type `run`. The helper does not invoke a shell or expand variables. The command has up to 90 seconds. This mode does not configure a persistent shell, a cloud role or an environment file.

A star marks a pairing remembered in the vault VM. The pairing uses a hash of provider, account, record ID and workspace identity. It never grants unattended access. Select a remembered pairing and type `forget` at the review prompt to remove it without sending a value. A replaced workspace or revised template needs its own pairing.

Use **Settings → Secrets → Cancel Request** to stop further delivery. Close the vault terminal to end an active sign-in. Cancel cannot recall a value that has already reached a VM. A receipt confirms delivery to the helper. It cannot confirm what a browser or command subsequently did. If delivery is uncertain, check the destination before retrying.

### Command line

```sh
deskvm personal vaults
deskvm personal vaults work
deskvm personal vaults --example
deskvm personal vaults --example work
```

The first two commands open the chooser for a person. The last two explicitly start the synthetic example. Use the VM name from `deskvm personal list`. The CLI provides no command to retrieve plaintext, enumerate private entries, approve a delivery or operate the destination command on the person's behalf.

## Trust and limits

- The vault client may sync the full accessible vault inside its VM. Its device configuration, encrypted cache and remembered pairings can persist on that VM’s disk. Use an account with minimal access. If the machine is lost or untrusted, revoke the client on the provider side. Deleting a VM cannot revoke a remote session.
- The Mac sees the selected provider, available destination metadata, the chosen target and guest display. A fresh destination key and single-use, fixed-size encrypted message protect the ordinary relay from needing plaintext. The context includes the request, workspace identity and expiration. The Mac controls VM administration, keys, input and display. A compromised host can subvert this flow. Do not replace a required privileged device.
- The destination receives the chosen fields and can retain or reuse them. Matching the configured hostname does not prove the active tab's origin, restrict navigation or change account permissions. The personal prompt is a local confirmation. For independent owner approval and a service-controlled operation, see the [separate access service](../integrations/access/README.md). Keep agents out of both personal VMs.
- The client installer checks pinned Bitwarden CLI, Keeper Commander and Keeper ML-KEM downloads. Debian and transitive Python package dependencies follow their package repositories. Validate provider sign-in, rotation, device revocation, error handling and dependency provenance in an approved test environment before considering sensitive use.

Run `python3 tools/test-personal-vault.py` with Python 3.10+ and `cryptography` 40+ for offline checks. The tests use synthetic entries and do not require a provider account.
