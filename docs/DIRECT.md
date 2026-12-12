# Direct access for a command

An owner decides which command can receive a real credential. The tool runs normally. A standard paired workspace can use a temporary file or environment variable. The starter and Light remain offline. Use synthetic inputs for evaluation.

**Choose Direct only for trusted code.** A package script, child process or modified project file can use, save or transmit the value. Approval covers credential delivery for a command. It cannot authorize every downstream operation. For sensitive tasks consider [reviewed reads](TOOL-ACCESS.md) or a dedicated external service. [Brokered substitution](BROKERED-DESIGN.md) remains a design.

## Configure once

1. Ask the operator to register a Direct alias with its own record, principal and expiry using the [service instructions](../integrations/access/DEVELOPMENT.md#enable-direct-delivery). Keep the provider login and record identifier on that service. The app needs a working authenticated gateway and a loopback CONNECT proxy. A personal vault pairing does not enroll an agent.
2. In **Agent Workspaces → Connections**, review a standard project, then choose **Resources…**. Enter the gateway hostname, resource name (or `registry=team-read`) and local proxy port. Choose **Add Direct…** and select the resource. Enter the exact command, such as `yarn install`. Arguments are separated by spaces. No shell expansion.
3. Choose **Environment variable** with a name such as `REGISTRY_TOKEN`, or **Temporary file in home** with a filename such as `.npmrc`. With no template the file holds the whole value. For a single-line token, enter the file template below. The UI converts literal `\n` into line breaks. The [npm configuration guide](https://docs.npmjs.com/cli/v11/configuring-npm/npmrc/) explains registry-scoped authentication.
4. For network access, add the exact registry hostnames. Leave the list empty for local processing. Start with **Ask me**. **Allow automatically** authorizes a new delivery on every matching run. Add the rule. Use **Advanced…** to inspect, edit or remove rules and import reviewed Linux ARM64 executables. Review all settings, then grant the connection or save the template. Existing connections keep their previous review.
5. On the paired agent, read `workspace_profile`, acquire `approved_https` and run the exact argument list via `execute_in_workspace`. With **Ask me**, use **Send secret once** in Run details for each requested credential. A refusal stops the command. Do not ask the agent to request individual resources or to set credential variables.

```text
registry=https://registry.example.org/\n//registry.example.org/:_authToken={{secret}}\nalways-auth=true\n
```

## Template and owner API

The following example is the `outbound` object in a standard template ceiling. Include both entries of `hosts` in the selected profile's `https_hosts`. Replace illustrative hosts, port and pins before use. Import Node and Yarn Classic separately using `deskvm workspace template import-tool FILE SHA256`. Use [preview, save and pair](WORKSPACE-TEMPLATES.md) through the owner CLI or owner API with the reviewed version. A narrower profile drops a rule if it loses any required binding or destination.

```json
{
  "hosts": ["gateway.example.org/deskvm/v1/team-read", "registry.example.org"],
  "bindings": [{"name":"registry","destination":"gateway.example.org/deskvm/v1/team-read"}],
  "proxy":"127.0.0.1:8080",
  "tools":[
    {
      "argv":["yarn","install"],
      "approval":"ask",
      "binaries":{"node":"REPLACE_NODE_SHA256","yarn":"REPLACE_YARN_SHA256"},
      "direct":[{
        "resource":"registry", "file":".npmrc", "path_env":"npm_config_userconfig",
        "template":"registry=https://registry.example.org/\n//registry.example.org/:_authToken={{secret}}\nalways-auth=true\n"
      }],
      "connect":["registry.example.org"]
    },
    {
      "argv":["python3","report.py"],
      "approval":"ask",
      "direct":[{"resource":"registry","env":"REGISTRY_TOKEN"}]
    }
  ]
}
```

Each rule must select one delivery mechanism per source, with distinct names, up to eight credentials and 16 hosts. `path_env` optionally points to the file. A trusted program can also use its default home file. Each Direct invocation resolves credentials before launch, even if the tool subsequently uses a cache. A rule cannot mix Direct and mediated reads. An operation replay uses the recorded outcome.

## Boundaries

- **Service.** Each guest recipient generates a fresh X25519 key. The configured service encrypts the value for that key using the shared envelope format. The Mac relays ciphertext in the intended path. The service authenticates an actor. Possession of an ephemeral key does not prove an authentic workspace. A permitted actor can receive the raw credential. Do not grant a principal access to a value they cannot be trusted to hold.
- **Runtime.** The command has its own temporary home and a private network namespace. The guest writes credential files with restricted permissions and removes the temporary home on return. The wrapper filters literal echoes from command output as a precaution. It cannot reliably filter transformations, derived results, malicious tool behavior, project files, logs or screenshots. The Mac administers the guest and its virtual disk. No secure-erasure or compromised-host guarantee applies.
- **Network.** When configured, a loopback proxy inside the command namespace forwards CONNECT for approved hostnames on port 443 through the owner's existing proxy. The guest client must support HTTPS proxy settings and verify TLS. The host checks the resolved public address. A tunnel allows arbitrary traffic to that address, including shared-IP services. It cannot enforce URL paths, methods, TLS names or read-only rights. A listed whole host is also eligible for the separate owner-approved GET flow. Prefer dedicated staging endpoints and narrow upstream permissions.
- **End of access.** Grants expire within 90 seconds and no later than the active lease. The route checks session, control, cancellation and connection status. A closed tunnel cannot recall a credential already delivered, a copied file or an upstream action. Rotate the credential at the provider when necessary.

## Reproduce

Run `tools/test_workspace_tools.py` with the [usual fixture inputs](TOOL-ACCESS.md) and `--direct`. The synthetic service encrypts a marker, tests denial before lookup, and serves a local TLS registry. Real Linux Node and Yarn Classic install an unlisted dependency in a disposable test copy. The test covers command completion, replay, literal output filtering and ordinary cleanup. It does not contact a live vault.
