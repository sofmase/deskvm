# Self-hosted access to one record

A vault owner can give a person or a delegated agent a workspace for a specific check. The narrow first operation is an HTTPS GET against one fixed health endpoint. The requester gets a state such as `healthy` or `unhealthy`. The customer's service resolves the key, checks the policy and records the decision. The response body, key and vault configuration never form part of the template or broker response.

This is an open source preview. A normal browser keeps its ordinary site privileges. Use the service only for mediated checks. Arbitrary requests, write operations, broad CLI credentials and shared browser logins are outside this protocol.

For an agent that needs a pinned package, repository archive or numeric development metric, use the separate [development read service](DEVELOPMENT.md). It has a different policy, principal and approval path. Keep its root and credentials separate. No employee consent or health-check approval automatically grants a development read.

## Try it without an account

With Python 3.9 or newer, run these commands from the repository. The script also ships in `deskvm.app/Contents/Resources/integrations/access/`.

```
python3 -I integrations/access/deskvm_access.py demo
python3 -m unittest discover -s integrations/access
```

The demo creates a temporary database and uses a synthetic record. Maya has direct access. An agent assigned to Maya requires Alex’s independent approval. The final event revokes the binding. The demo only simulates those identities in one process.

## Configure a test workspace

**Upgrade the service before using the new console.** The Mac app bundles the script in `Contents/Resources/integrations/access/`. Deploy the reviewed script with the existing private service root. Remote revocation now requires a matching policy version. A decision receipt includes the request ID, or the share and version for revocation. Old clients that omit a revocation version will get a denial.

### Prepare the files in the Mac app

1. Open **Manage Workspaces…**. Choose **More options… → Check a service** on first launch or under **New Workspace…**. Name the terminal, enter the approved guest SSH alias and a share name, then review the template. A template carries no SSH key or grant.
2. Choose **Create & Open**. In **Details**, choose **Export Profile…** for recipients. **Draft Access Policy…** creates a different file for the service operator. The draft contains the template digest, one record ID, the exact endpoint and named grants. Supply only identifiers. Never type a vault token or password into these fields.
3. For a rehearsal, keep `fixture`, `monitor-v1` and `fixture://health`. Enter a distinct owner and person. An optional agent has a separate identity and requires approval in this draft. Choose `direct` or `approval` for the person. The first policy version is 1. Increase it on every publication, independently of the template revision. A draft lasts 24 hours and its requests last at most five minutes.
4. Send the policy privately to the operator for validation and publication. Send the template to each recipient for review. Enroll the SSH keys separately as described below. A template revision requires an updated policy and enrollment. Under an existing share name the record ID, provider and destination are fixed. Changing any of them requires a fresh share and template.

### Set up the service and enrollment

1. On the Mac, run `deskvm personal template check "Service check" monitor staging > check.json`. Run `deskvm personal review check.json`. Verify the displayed setup, especially the SSH alias `monitor` and share `staging`.
2. After approval, run `deskvm personal create check check.json REVIEWED_SHA256` and `deskvm personal open check`. Use the digest printed by review. A second user creates a separate VM from the same file. Generate a new SSH identity for each person or agent inside their own guest through the organization’s enrollment process.
3. The operator runs the Python script on a separate, trusted service host. Use a dedicated account and a private service directory with mode `0700`. Keep the Python interpreter, service script and SSH enrollment rules under administrator control. Use a separate directory per trust domain. Its default is `$HOME/.deskvm-access`. Pass `--root /absolute/path` before the command to change it.
4. For a test, use `python3 -I deskvm_access.py example REVIEWED_SHA256 > policy.json` on the service host. Review the file, adjust the expiry, then run `python3 -I deskvm_access.py publish policy.json`. The generated policy uses the fixture provider, allows Maya directly and requires owner approval for Maya’s agent. The admin sets the binding owner and delegation. The service cannot infer vault ownership or employee consent.
5. Bind each approved SSH public key to a **forced command**. Example entries below use placeholders. Set the real interpreter and script paths, one distinct key per line, and replace the digest placeholders. Only the operator can edit these rules. Requesters and approvers must have no direct shell, file access or alternative unrestricted login to the service account.

```
restrict,command="/usr/bin/python3 -I /opt/deskvm/deskvm_access.py serve maya REVIEWED_SHA256" ssh-ed25519 PUBLIC_KEY_MAYA
restrict,command="/usr/bin/python3 -I /opt/deskvm/deskvm_access.py serve maya-agent REVIEWED_SHA256" ssh-ed25519 PUBLIC_KEY_AGENT
restrict,command="/usr/bin/python3 -I /opt/deskvm/deskvm_access.py serve alex owner" ssh-ed25519 PUBLIC_KEY_OWNER
```

6. Enroll the service host key independently. In each guest, configure the SSH alias `monitor` to select its assigned key, host and service user. Use `IdentitiesOnly yes`. The client requires a known host, disables agent and port forwarding and sends one JSON request. Keep the owner’s alias `monitor-owner` on a separate trusted device. A local-only demonstration cannot prove device independence.

The service takes identity and scope from the forced command. The digest checks that enrollment and the client agree about the template. The digest does not attest to a VM or an operator. Separate credentials are essential. Neither an app name nor a chat message is proof of identity.

## Require the employee’s consent before owner review

In **Details → Draft Access Policy…**, enter an agent and choose **Person and Owner**. **Owner Only** preserves the existing flow. With no agent, direct and owner-approved access for a named person are unchanged. Increase the policy version and review the draft with the operator. Only a published policy takes effect.

The agent grant for this option is `{"mode":"approval","on_behalf_of":"maya","require_consent":true}`. Maya must be a separate named person in the grants. The owner is a third identity. Bind a separate employee key on a trusted review device, in addition to the requester and owner keys. Never provision a review key to an agent. An example forced command follows.

```
restrict,command="/usr/bin/python3 -I /opt/deskvm/deskvm_access.py serve maya consent" ssh-ed25519 PUBLIC_KEY_CONSENT
```

1. The enrolled agent requests a check. Its state is `consent_required`. The record owner cannot approve it yet.
2. On a dedicated review terminal choose **Details → Approvals… → My Agent**, then the enrolled employee alias. Inspect the displayed agent, person, destination, version, digest and deadline. **Decline** ends the request. **Consent Once** moves only this request to `pending`. The clock continues running.
3. The record owner uses **Details → Approvals… → Record Owner** on an independent trusted terminal. Only owner approval moves the request to `approved`. The named agent can use it once. Both decisions are logged. Expiry or revocation ends remaining access. This applies to one health check, not general agent control or arbitrary shell actions.

A person operating their own enrolled terminal can send these bounded protocol messages over SSH instead. Use the exact request from the queue and choose only one decision. The employee queue excludes the vault record and provider.

```sh
echo '{"op":"console","view":"consent","offset":0}' | ssh -T monitor-consent
echo '{"op":"consent","request":"REQUEST_ID"}' | ssh -T monitor-consent
# To decline a pending consent request, use the following instead
echo '{"op":"decline","request":"REQUEST_ID"}' | ssh -T monitor-consent
```

## Request and decide

In **Manage Workspaces…**, open the enrolled service terminal. Choose **Requests… → Request Check…**. Confirm the alias and share. Use **Refresh** for the current decision, then **Run Check… → Run Once** to consume the approval. Closing the window does not cancel work already sent.

On a separate trusted review device, choose **New Workspace… → Work in a Linux terminal** without a service binding. Enroll the owner's key and host alias inside that guest. Open the terminal, choose **Details → Approvals… → Record Owner**, and type the owner alias. It must come from the operator. The inbox shows the requester and delegation. **Review…** displays the exact destination, record, digest, expiry and request ID. Choose **Approve Once** or **Deny**. Under **Shared Records**, **Manage… → Revoke Share** ends access for all recipients of the displayed version.

**History** shows the latest request states for currently enabled shares at their current policy version. A requester sees only their own entries. Use the operator’s event journal for earlier versions, revoked shares or a complete timeline. A history page contains up to six requests. Refresh after any change. A clock check at dispatch controls expiry.

From the Mac, the following commands pass through the running VM's SSH alias.

```
deskvm personal access check request
deskvm personal access check status REQUEST_ID
deskvm personal access check history
deskvm personal access check use REQUEST_ID
```

For a direct grant the first reply is `approved`. For a conditional grant, the owner checks the pending queue on their own device. Review the actor, any delegation, destination, record, version, template and expiry. Choose one decision. Only the named requester can consume a valid approval.

```
echo '{"op":"pending"}' | ssh -T monitor-owner
echo '{"op":"approve","request":"REQUEST_ID"}' | ssh -T monitor-owner
echo '{"op":"deny","request":"REQUEST_ID"}' | ssh -T monitor-owner
echo '{"op":"console","view":"shares","offset":0}' | ssh -T monitor-owner
echo '{"op":"revoke","share":"staging","version":1}' | ssh -T monitor-owner
```

On the service host, `python3 -I deskvm_access.py audit` exports JSON Lines. Protect these records as sensitive metadata. `python3 -I deskvm_access.py revoke staging` disables a binding. To remove one delegate, publish a higher version without their entry. Replacing a policy invalidates outstanding requests. Remove the associated SSH authorization separately.

## Connect an approved test vault

Use a staging token limited to the health endpoint. Give the operator, who controls the target, appropriate trust. Change `provider`, `record`, `target` and `version` in a reviewed policy. The service supports a fixed HTTPS URL with a DNS name and a simple path. It sends a bearer token, follows no redirects and treats 2xx as healthy. Other HTTP statuses are unhealthy. A network failure produces an unknown outcome. An egress control on the service host should restrict reachable destinations.

- **Keeper Secrets Manager** uses the [Keeper Python SDK](https://docs.keeper.io/keeperpam/secrets-manager/developer-sdk-library/python-sdk) installed in the service interpreter. Complete vendor enrollment outside DeskVM. Store the bound configuration as `ksm-config.json` in the private root. Set `provider` to `keeper` and `record` to the record UID. The adapter reads the password field.
- **Bitwarden Secrets Manager** uses the [Bitwarden CLI](https://bitwarden.com/help/secrets-manager-cli/). Install the verified `bws` binary in the private root. Provision `bws-token` there with service-only read permissions. Set `provider` to `bitwarden` and use the secret ID as `record`. The token goes into the child environment only. The CLI and service account remain trusted.

The service account must own its private files. Set mode 0600 on the bound Keeper configuration or Bitwarden token and 0700 on the verified Bitwarden binary. Supply regular files. The service rejects symlinks, group-readable credentials and a group-writable executable.

Run `python3 -I deskvm_access.py preflight policy.json` before publication. This checks policy shape, revision, stable destination and local files. It opens the service database and creates empty tables on a new installation. It neither publishes the policy nor calls the provider. For an authorized staging record only, add `--read-record` to verify a lookup. Neither mode sends the token to the health endpoint. The lookup returns a status only. Publishing reads the record again and binds the reviewed version.

For offline compatibility checks, install the SDK in an isolated Python environment and verify the CLI against the vendor checksum. From the repository run `python3 tools/test-access-providers.py --keeper --bws /path/to/verified/bws`. It exercises a synthetic encrypted record, the CLI help and an isolated subprocess fixture. Independently validate provider enrollment, token scope, rotation, timeouts and endpoint behavior in an authorized test tenant before operational use.

## Failure and recovery

- Request lifetime is at most 900 seconds and cannot exceed the share expiry. Each share lasts up to 90 days. Use a trustworthy service clock. The server checks the pinned value at use time. A changed value disables that binding when detected. Republish a higher version after review.
- A durable claim precedes the external read. A crash may leave `claimed` or `unknown`. Inspect target logs before making a fresh request. A completed approval cannot be replayed. A read already dispatched can finish before revocation commits.
- The SQLite journal records broker events only. It is local, contains IDs and targets, and is mutable by the service administrator. It excludes browser actions and activity outside the connector. Restrict access, retention and backups. An old database restore could reintroduce grants. Disable ingress and revoke or rotate enrolled keys and records before recovery.
- Do not let requesters access the service root, operator CLI, identity assignment or approval device. The customer controls the operator and outbound endpoint. This is a single-host preview with serialized dispatch. Evaluate concurrency, timeouts, external evidence retention, key lifecycle and recovery before any production use.
