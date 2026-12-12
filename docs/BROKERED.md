# Give a command a private read endpoint

A developer asks an agent to build a feature. The agent runs `yarn install`. The package manager can request the index and a changing set of package files. The owner selects one read-only registry account in the vault VM. The command receives a temporary placeholder. The vault supplies authentication to the reviewed HTTPS service on each allowed GET.

Use a standard paired workspace and test records on a trusted Mac. This local preview needs no DeskVM server. See [Direct](DIRECT.md) for tools that require the actual credential and [mediated reads](TOOL-ACCESS.md) for pinned responses.

## Set up an ordinary command

1. Open **Settings → Agent connections → Add project…**. Review the project files, then **Tool access… → Local vault**. Add a resource such as `packages`. Leave the proxy port empty for the built-in public HTTPS transport or enter the required loopback CONNECT proxy port.
2. Choose **Add Brokered…**. Select the resource, enter the exact command and a single service hostname without a scheme or path. Supply a credential scoped by the service to safe reads. The policy allows any supported path on that host. Never use a service that returns authorization data, runs actions on GET or accepts private input addressed to unrelated users.
3. Choose Bearer, X-API-Key or Basic. For Basic enter the fixed username and choose a password record. The tool must send the placeholder with the matching method. Use **Ask me** to review each GET or **Allow automatically** for repetitive reads in a trusted test service.
4. Pick an environment variable or a temporary file. Supply an endpoint variable the tool uses for its service URL, or put `{{endpoint}}` into the file. The loopback endpoint has no trailing slash. `{{authority}}` supplies its host and port. `{{secret}}` expands to the placeholder in Brokered mode. **Guest tools…** pins executables just as in Direct.
5. Review the complete command, host, authentication method, files and decisions. Grant the connection. A paired client reads `workspace_profile` and acquires `approved_https`. Use **Run details → Connect vault…** and [choose records](LOCAL-VAULT.md) inside the vault VM. A connected console can have skipped records. Keep Direct and Brokered records separate.
6. Run the reviewed arguments unchanged. **Allow GET once** permits one pending read. Disconnect to end new reads and stop pending requests. Reconnect after a new lease or control transfer. There is no fallback to Direct.

## Yarn Classic example

For `yarn install` choose a temporary file named `.npmrc`, Bearer and the service hostname. In the file field paste these literal backslash escapes.

```text
registry={{endpoint}}/\n//{{authority}}/:_authToken={{secret}}\nalways-auth=true\n
```

Pin the Linux application binaries you need. These are the equivalent fields under a standard [project template](WORKSPACE-TEMPLATES.md) ceiling. Add both host entries to the selected profile's `https_hosts`. The service domain below is illustrative. It has no working account.

```json
{
  "outbound": {
    "local_vault": true,
    "proxy": null,
    "hosts": ["vault.deskvm.invalid/deskvm/v1/packages", "registry.example.org"],
    "bindings": [{"name": "packages", "destination": "vault.deskvm.invalid/deskvm/v1/packages"}],
    "tools": [{
      "argv": ["yarn", "install"],
      "approval": "ask",
      "connect": ["registry.example.org"],
      "brokered": {
        "auth": "bearer",
        "delivery": {
          "resource": "packages",
          "file": ".npmrc",
          "template": "registry={{endpoint}}/\n//{{authority}}/:_authToken={{secret}}\nalways-auth=true\n"
        }
      }
    }]
  }
}
```

For a tool that reads a URL and key from its environment, set `brokered` to this object, adjust the exact command and use the correct alias and host.

```json
{"auth":"api_key","endpoint_env":"SERVICE_URL","delivery":{"resource":"metrics","env":"SERVICE_KEY"}}
```

`api_key` means X-API-Key. Basic uses `"auth":"basic","username":"demo"`. Each rule has one service and resource. Authorization is per read, even when two requests have the same path. No request means no record resolution by this broker. The vault provider may sync a local cache at sign-in.

## What is enforced

- **In the workspace** the approved command runs with a private network namespace. Its per-command loopback endpoint checks the header and handles GET only. A fresh command ticket and the VM-specific socket listener bind the placeholder to one execution. The placeholder alone cannot authorize another command. A compromised tool can still use the current command's allowed reads.
- **On the trusted Mac** the worker checks the controller, lease, live connection, policy and one-use grant. It connects the vault to one approved public destination on port 443. When configured, the required local proxy remains mandatory. A private, temporary SSH forwarding socket carries the TLS stream. The worker ends its transport on cancellation and checks authority again before returning response data.
- **Inside the vault VM** the issuer checks the scope, selected alias, policy index, expiry and one-time request identifier. The vault authenticates the upstream with TLS before resolving a password. It creates a fresh request with the approved authentication header. It never forwards the caller's headers. Trust relies on the Mac, the vault VM and the approved upstream. The local channel uses the existing Mac-managed VM and SSH setup. It does not provide remote attestation or independent protection against a compromised host.
- **At the destination** the service sees the credential. Limit the role at the service. A trusted upstream is essential. The broker rejects redirects, unexpected encodings, common literal credential reflections and responses over 4 MiB. It accepts status 200 with supported JSON, plain text or package content. It drops response headers. This is a bounded filter. A service can encode sensitive data in many ways. Treat every returned body as visible to the workload and potentially the agent.
- **Limits** include 256 grants per run, a single in-flight broker read, 512 bytes per path and a restricted path alphabet. Scoped names can encode a slash after the scope. Queries, arbitrary header names, writes, multi-host redirects, general HTTPS interception and request signing are outside this preview. Absolute same-host links in returned JSON are mapped to the loopback endpoint. Existing lockfiles pointing directly at upstream URLs, pinned TLS clients and tools without endpoint overrides may fail. DeskVM never edits a project lockfile to redirect it. Review tool-generated files before exporting.
- **Disconnection** ends future authorization. It cannot reverse a request already sent, revoke the provider account, or remove downloaded data. Use test data. Keep any privileged-device requirement.

## Owner history

**Workspaces → Run details → Access history…** shows witnessed tool grants, including Direct and mediated reads. From the local owner CLI use the session identifier from Activity.

```sh
printf '%s\n' '{"action":"access_history","session":"SESSION_ID"}' | deskvm workspace owner
```

The owner sees the request time, human or agent controller, resource alias, mode, approved Brokered service, decision and state. Completed means delivery to the workspace. The history omits paths, arguments, credentials, placeholders and response bodies. It covers requests admitted into the grant journal. A failure at the client before a grant exists creates no entry. The local journal retains the newest 512 tool grants across all sessions, including ended runs, and returns up to 256 per session. Anyone administering the Mac controls this history. No organization audit service is involved.

## Reproduce with synthetic data

Use the [isolated integration environment](INTERFACES.md). Run `python3 tools/test_vault_broker.py` for policy checks. Use `tools/test_local_direct.py --brokered --binary APP --template BASE --desktop-template DESKTOP --node NODE --yarn YARN` with the integration Python environment. This exercises two disposable Debian VMs, the sample vault and a local TLS test registry. Real provider sign-in and independently managed enforcement require separate review. See the [protocol design](BROKERED-DESIGN.md).
