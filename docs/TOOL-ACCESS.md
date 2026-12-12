# Mediated reads for a configured tool

Use this mode for a reviewed set of responses. For ordinary dependencies that change over time, see [Direct](DIRECT.md) for per-command delivery via a temporary file or environment variable. Direct gives trusted workload code access to the real value. [Brokered reads](BROKERED.md) let the vault authenticate each HTTPS GET to one trusted service. The command receives a placeholder.

Ask your paired agent to install the dependencies and test a feature. It runs `yarn install`. The first private package request reaches an operator service, which uses a credential from the configured source. The agent receives the package. It never needs a separate fetch step or a token in chat.

This is an open source preview for standard, paired Linux workspaces. Light and new chat setups remain offline. Use **Use in chat…** to request a standard saved workspace with approved HTTPS. The operator supplies a gateway and a loopback CONNECT proxy. See [gateway setup and identity checks](../integrations/access/DEVELOPMENT.md). Use test data on a trusted Mac.

## Who decides what

| Owner choice | Example | Enforcement |
| --- | --- | --- |
| Which tool and files | Yarn Classic and Node for Linux ARM64 | Exact argument list and SHA-256 of each imported executable |
| Which credential and where | A read-only record in the team's vault | Service definition, registered reader and authenticated actor |
| When | On the first GET of each configured path in a command | No lookup on profile discovery, startup, or unused routes |
| How | A registry URL in `YARN_REGISTRY` | A loopback server in the command's private network namespace. The service attaches the upstream header. |
| Approval | `automatic` or `ask` per command rule | The reviewed rule preauthorizes its listed reads, or the owner approves each first read in Run details |
| End of use | Command completes, fails or is canceled | The private endpoint and response cache disappear. The VM retains files written by the tool until discarded. |

## Set up once

1. Prepare a [reviewed project and standard connection](DEVELOPMENT.md). For the example put `package.json` at the project root. Use a writable profile. Provide a staging package named `private-widget` and the exact dependency version. Leave the working copy free of credentials.
2. Configure the [operator service](../integrations/access/DEVELOPMENT.md) with two fixed reads, `widget-index` for the package JSON and `widget-file` for its tarball. Pin the original bytes for each using SHA-256. Set the actor, expiry, target, credential header, source and record independently. The same record can serve both reads. The service resolves it per upstream read. Only operator-controlled definitions contain record references.
3. In **Settings → Agent connections → Add project… → Review files → Tool access… → Access gateway**, enter your gateway, proxy port and `index=widget-index, archive=widget-file`. Paste the following array under **Advanced… → Tool rules** after replacing both digest placeholders. Choose **Import executable…** once per tool. Review the names, automatic reads, file hashes, links and destinations. Save the template or grant a new connection. Editing a template does not change earlier connections.
4. For CLI setup, put the same array in `ceiling.outbound.tools` in [the template example](DEVELOPMENT.md). Set `hosts` and the selected profile's `https_hosts` to the two exact `GATEWAY/deskvm/v1/ALIAS` destinations. In `bindings` map `index` and `archive` to those destinations. Use `workspace template preview`, `save` and `pair`. Narrow profiles drop the entire rule if even one destination is missing.

```json
[
  {
    "argv": ["yarn", "install"],
    "approval": "automatic",
    "binaries": {"node": "NODE_SHA256", "yarn": "YARN_CLI_SHA256"},
    "endpoints": {"YARN_REGISTRY": "/", "npm_config_registry": "/"},
    "routes": {"/private-widget": "index", "/blob.tgz": "archive"},
    "json_links": {
      "/private-widget": {"https://example.org/releases/blob.tgz": "/blob.tgz"}
    }
  }
]
```

The optional `json_links` rule replaces an exact JSON string value in the verified metadata with a local URL for another configured path. Set it to the actual tarball URL. This leaves package integrity fields intact. No lockfile, source file, arbitrary text or signed archive is rewritten. A new lockfile may contain a local URL. Review it before exporting changes. If an existing lockfile insists on an external URL, that request cannot leave the guest.

**CLI and owner API.** Obtain the executable files and their expected digests from a trusted build. For [Yarn Classic environment configuration](https://classic.yarnpkg.com/en/docs/envvars/), the tested inputs were the Linux ARM64 Node executable and Yarn Classic 1.22.22's self-contained `lib/cli.js` with its Node shebang. The digest is for the extracted file. Check the distribution before extracting it. No third-party binaries are bundled with DeskVM.

```sh
deskvm workspace template import-tool ./node "$NODE_SHA256"
deskvm workspace template import-tool ./cli.js "$YARN_CLI_SHA256"
# Same operation using the local API. Check exit_code.
deskvm api workspace template import-tool ./node "$NODE_SHA256"
```

The Mac holds verified executable files in the DeskVM root under `.cache/workspace-tools-v1`. This cache survives cancellation and VM disposal. DeskVM copies only selected executables to the VM, checks the hashes and runs tools as the restricted guest runner. After provisioning, other commands can use those files on the guest PATH without acquiring their endpoint permissions. Imported files can execute arbitrary guest code. Review their provenance. Only supply standalone tools or scripts whose interpreter and dependencies are available. A hash proves file identity, not safety.

## Run the job

Read `workspace_profile`, verify that `policy.tools` matches the intended task and acquire the paired workspace with `profile="approved_https"`. Use `execute_in_workspace` with the current lease, a fresh operation ID and `argv=["yarn","install"]`. The CLI equivalent is the paired `exec` action. There is no `network_grant` argument for this path. Exact argv matters. Extra flags, full paths and compound shell commands do not match. After taking control a person can type `yarn install` in **Run command…**. For this control and Deep Agents, DeskVM recognizes the literal command in the standard `/bin/sh -c` envelope. This literal form accepts letters, digits, spaces and `._/@+-` only. No shell expansion, quoting or pipelines are matched. A profile describes allowed work and cannot instruct the agent to run commands.

For a second tool, set `approval` to `ask` and map `{"SERVICE_URL":"/ready"}` to a fixed numeric read in `routes`. A client using that variable pauses when it reads the URL. Choose **Allow GET once** or **Deny** in Run details. Approval time counts against the command and tool timeouts. Each request expires within 90 seconds or the remaining session limit, whichever comes first. Monitor a long command with `stream=true` and `workspace_command_output`. Keep the same operation ID for a replay. A new operation starts a new scope. A person taking control receives a new control version and cannot reuse the agent’s grants.

## Limits and verification

- The local server accepts exact GET paths on `127.0.0.1:4873` inside a fresh private namespace. There is no Mac listener. Only the reviewed destinations reach the existing HTTPS relay. Arbitrary methods, query strings, redirects, external lockfile hosts and general network access are outside this feature.
- A rule may have up to 32 paths and eight URL variables. The profile allows up to 12 rules with 16 KiB of configuration and up to 12 distinct executable names, each at most 192 MiB and 384 MiB total. The service returns a pinned file up to 4 MiB or a number. A run has a 256-request history limit. Repeated paths within a command use its private memory cache.
- The command and all its children, including install scripts, can use the same allowed endpoints and see the results. Put sensitive operations in a separate rule with narrow permissions. A hostile Mac or a compromised service is outside this isolation boundary. Keep required external controls. The service checks identity independently and cannot attest local approval.
- Removing a connection or terminating the VM cannot recall an upstream request or an already returned file. A package manager may persist files, logs and caches in the guest. Export only reviewed changes. The gateway must keep tokens out of responses, logs and error bodies.
- This mode supplies a URL to the tool and resolves secrets on the service. Interactive sign-in, raw secrets in environment variables or files, unrestricted registry mirroring, Git smart HTTP, writes and full cloud CLI sessions are outside this flow.

Run `tools/test_workspace_tools.py --binary APP_EXECUTABLE --template BASE_QCOW2 --node LINUX_ARM64_NODE --yarn YARN_CLI_JS` with the [integration test dependencies](INTERFACES.md). It exercises a real Debian guest and a synthetic private registry through the packaged MCP adapter. No live provider account is needed.
