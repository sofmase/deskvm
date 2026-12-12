# Self-hosted access to one record

A vault owner can give a person or a delegated agent a workspace for a specific check. The narrow first operation is an HTTPS GET against one fixed health endpoint. The requester gets a state such as `healthy` or `unhealthy`. The customer's service resolves the key, checks the policy and records the decision. The response body, key and vault configuration never form part of the template or broker response.

This is an open source preview. A normal browser keeps its ordinary site privileges. Use the service only for mediated checks. Arbitrary requests, write operations, broad CLI credentials and shared browser logins are outside this protocol.

## Try it without an account

With Python 3.9 or newer, run these commands from the repository. The script also ships in `deskvm.app/Contents/Resources/integrations/access/`.

```
python3 -I integrations/access/deskvm_access.py demo
python3 -m unittest discover -s integrations/access
```

The demo creates a temporary database and uses a synthetic record. Maya has direct access. An agent assigned to Maya requires Alex’s independent approval. The final event revokes the binding. The demo only simulates those identities in one process.

## Configure a test workspace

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

## Request and decide

From the Mac, request the health check through the running VM. All three commands pass through the guest’s SSH alias.

```
deskvm personal access check request
deskvm personal access check status REQUEST_ID
deskvm personal access check use REQUEST_ID
```

For a direct grant the first reply is `approved`. For a conditional grant, the owner checks the pending queue on their own device. Review the actor, any delegation, destination, record, version, template and expiry. Choose one decision. Only the named requester can consume a valid approval.

```
echo '{"op":"pending"}' | ssh -T monitor-owner
echo '{"op":"approve","request":"REQUEST_ID"}' | ssh -T monitor-owner
echo '{"op":"deny","request":"REQUEST_ID"}' | ssh -T monitor-owner
echo '{"op":"revoke","share":"staging"}' | ssh -T monitor-owner
```

On the service host, `python3 -I deskvm_access.py audit` exports JSON Lines. Protect these records as sensitive metadata. `python3 -I deskvm_access.py revoke staging` disables a binding. To remove one delegate, publish a higher version without their entry. Replacing a policy invalidates outstanding requests. Remove the associated SSH authorization separately.

## Connect an approved test vault

Use a staging token limited to the health endpoint. Give the operator, who controls the target, appropriate trust. Change `provider`, `record`, `target` and `version` in a reviewed policy. The service supports a fixed HTTPS URL with a DNS name and a simple path. It sends a bearer token, follows no redirects and treats 2xx as healthy. Other HTTP statuses are unhealthy. A network failure produces an unknown outcome. An egress control on the service host should restrict reachable destinations.

- **Keeper Secrets Manager** uses the [Keeper Python SDK](https://docs.keeper.io/keeperpam/secrets-manager/developer-sdk-library/python-sdk) installed in the service interpreter. Complete vendor enrollment outside DeskVM. Store the bound configuration as `ksm-config.json` in the private root. Set `provider` to `keeper` and `record` to the record UID. The adapter reads the password field.
- **Bitwarden Secrets Manager** uses the [Bitwarden CLI](https://bitwarden.com/help/secrets-manager-cli/). Install the verified `bws` binary in the private root. Provision `bws-token` there with service-only read permissions. Set `provider` to `bitwarden` and use the secret ID as `record`. The token goes into the child environment only. The CLI and service account remain trusted.

The adapters have synthetic contract tests. Independently validate vendor versions, permissions, rotation, enrollment and endpoint behavior in an authorized test tenant before operational use. Never paste a real token into a template, Git, command argument, support ticket or agent chat.

## Failure and recovery

- Request lifetime is at most 900 seconds and cannot exceed the share expiry. Each share lasts up to 90 days. Use a trustworthy service clock. The server checks the pinned value at use time. A changed value disables that binding when detected. Republish a higher version after review.
- A durable claim precedes the external read. A crash may leave `claimed` or `unknown`. Inspect target logs before making a fresh request. A completed approval cannot be replayed. A read already dispatched can finish before revocation commits.
- The SQLite journal records broker events only. It is local, contains IDs and targets, and is mutable by the service administrator. It excludes browser actions and activity outside the connector. Restrict access, retention and backups. An old database restore could reintroduce grants. Disable ingress and revoke or rotate enrolled keys and records before recovery.
- Do not let requesters access the service root, operator CLI, identity assignment or approval device. The customer controls the operator and outbound endpoint. This is a single-host preview with serialized dispatch. Evaluate concurrency, timeouts, external evidence retention, key lifecycle and recovery before any production use.
