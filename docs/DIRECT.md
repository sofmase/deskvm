# Direct access for a command

Use a [workspace manifest](WORKSPACE-MANIFEST.md#follow-a-secret-reference) to keep provider and approval rules with the template. Public command settings live in `ceiling.env`. Secret variables belong in a delivery rule.

An owner decides which command can receive a real credential. The tool runs normally. A standard paired workspace can use a temporary file or environment variable. The starter and Light remain offline. Use synthetic inputs for evaluation.

**Choose Direct only for trusted code.** A package script, child process or modified project file can use, save or transmit the value. Approval covers credential delivery for a command. It cannot authorize every downstream operation. For sensitive tasks consider [reviewed reads](TOOL-ACCESS.md) or a dedicated external service. [Brokered reads](BROKERED.md) let the vault authenticate each HTTPS GET to one trusted service. The command receives a placeholder.

## Select the source

**[Local vault](LOCAL-VAULT.md)** is the shortest path for a trusted test project on one Mac. Configure a Direct rule once. In each new run select **Connect vault…**, then choose sample data or sign in to Keeper or Bitwarden in the vault VM. A remembered selection still needs confirmation. Use the built-in transport or specify your required loopback proxy. Only credentialed commands use this route.

**Access gateway** is the self-hosted option for an independently administered source. The instructions below describe this setup. Both options share the same exact commands, guest tool pins, delivery formats and per-use decisions.

## Configure once

1. Ask the operator to register a Direct alias with its own record, principal and expiry using the [service instructions](../integrations/access/DEVELOPMENT.md#enable-direct-delivery). Keep the provider login and record identifier on that service. The app needs a working authenticated gateway and a loopback CONNECT proxy. A personal vault pairing does not enroll an agent.
2. In **Settings → Agent connections**, review a standard project, then choose **Tool access… → Access gateway**. Enter the gateway hostname, resource name (or `registry=team-read`) and local proxy port. Choose **Add Direct…** and select the resource. Enter the exact command, such as `yarn install`. Arguments are separated by spaces. No shell expansion.
3. Choose **Environment variable** with a name such as `REGISTRY_TOKEN`, or **Temporary file in home** with a filename such as `.npmrc`. With no template the file holds the whole value. For a tool that expects a path, set **File path variable** to its variable name, such as `npm_config_userconfig`. DeskVM supplies the temporary path. Leave it empty if the tool already checks its home directory. For a single-line token, enter the file template below. The UI converts literal `\n` into line breaks. The [npm configuration guide](https://docs.npmjs.com/cli/v11/configuring-npm/npmrc/) explains registry-scoped authentication.
4. Add any required destination hostnames. Start with **Ask me**. **Allow automatically** authorizes a new delivery on every matching run. Leave destinations empty for local processing.
5. If the guest needs extra tools, choose **Guest tools…**. Enter the executable name and its SHA-256 from a trusted build. Repeat for each tool, for example `node` and `yarn`. Select **Add rule**, then **Import executable…** once for each matching Linux ARM64 binary or script. Check the tool names and digests in the final review. These executables are available across the workspace. Imported files remain cached on the Mac even after cancellation. **Advanced…** still offers the complete rules editor.
6. Review all settings, then grant the connection or save the template. Existing connections keep their previous review.
7. On the paired agent, read `workspace_profile`, acquire `approved_https` and run the exact argument list via `execute_in_workspace`. With **Ask me**, use **Send secret once** in Run details for each requested credential. A refusal stops the command. Do not ask the agent to request individual resources or to set credential variables.

```text
registry=https://registry.example.org/\n//registry.example.org/:_authToken={{secret}}\nalways-auth=true\n
```

## Two projects and two independent decisions

Review the committed `web` and `service` folders together. For a trusted project, configure `yarn --cwd web install --frozen-lockfile` with a temporary registry file. The folder and lock options are normal Yarn arguments. A single project can use `yarn install`. Neither rule lists individual packages.

The test runner can execute `node web/test.js` without either credential. If diagnosis requires a development API, bind `python3 service/read.py` separately to a second resource, `DEV_ACCESS` and the API hostname. Use **Ask me** for this command. A refusal stops the check before the second retrieval. The earlier installation and completed tests remain available. A command already trusted with a value can keep a copy. Use separate VMs when projects require separate trust.

## Template and owner API

The following example is the `outbound` object in a standard template ceiling. Include all entries of `hosts` in the selected profile's `https_hosts`. Replace illustrative hosts, port and pins before use. Import Node and Yarn Classic separately using `deskvm workspace template import-tool FILE SHA256`. Use [preview, save and pair](WORKSPACE-TEMPLATES.md) through the owner CLI or owner API with the reviewed version. A narrower profile drops a rule if it loses any required binding or destination.

```json
{
  "hosts": ["gateway.example.org/deskvm/v1/team-read", "gateway.example.org/deskvm/v1/dev-read", "registry.example.org", "api.example.org"],
  "bindings": [
    {"name":"registry","destination":"gateway.example.org/deskvm/v1/team-read"},
    {"name":"status","destination":"gateway.example.org/deskvm/v1/dev-read"}
  ],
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
      "direct":[{"resource":"status","env":"DEV_ACCESS"}],
      "connect":["api.example.org"]
    }
  ]
}
```

Each rule must select one delivery mechanism per source, with distinct names, up to eight credentials and 16 hosts. `path_env` optionally points to the file. A trusted program can also use its default home file. Each Direct invocation resolves credentials before launch, even if the tool subsequently uses a cache. A rule cannot mix Direct and mediated reads. An operation replay uses the recorded outcome.

## Boundaries

- **Service.** Each guest recipient generates a fresh X25519 key. The local vault VM or configured service encrypts the value for that key using the shared envelope format. The Mac relays ciphertext in the intended path. The service authenticates an actor. Possession of an ephemeral key does not prove an authentic workspace. A permitted actor can receive the raw credential. Do not grant a principal access to a value they cannot be trusted to hold.
- **Runtime.** The command has its own temporary home and a private network namespace. The guest writes credential files with restricted permissions and removes the temporary home on return. The wrapper filters literal echoes from command output as a precaution. It cannot reliably filter transformations, derived results, malicious tool behavior, project files, logs or screenshots. The Mac administers the guest and its virtual disk. No secure-erasure or compromised-host guarantee applies.
- **Network.** When configured, a loopback proxy inside the command namespace forwards CONNECT for approved hostnames on port 443 through the configured proxy or the explicitly selected local vault transport. The guest client must support HTTPS proxy settings and verify TLS. The host checks the resolved public address. A tunnel allows arbitrary traffic to that address, including shared-IP services. It cannot enforce URL paths, methods, TLS names or read-only rights. A listed whole host is also eligible for the separate owner-approved GET flow. Prefer dedicated staging endpoints and narrow upstream permissions.
- **End of access.** Grants expire within 90 seconds and no later than the active lease. The route checks session, control, cancellation and connection status. A closed tunnel cannot recall a credential already delivered, a copied file or an upstream action. Rotate the credential at the provider when necessary.

## Reproduce

Run `tools/test_workspace_tools.py` with the [usual fixture inputs](TOOL-ACCESS.md) and `--direct`. The synthetic service encrypts a marker, tests denial before lookup, and serves a local TLS registry. Real Linux Node and Yarn Classic install an unlisted dependency in a disposable test copy. The test covers command completion, replay, literal output filtering and ordinary cleanup. It does not contact a live vault.

Use `tools/test_development_direct.py` with the same `--binary`, `--template`, `--node` and `--yarn` inputs for the two-project case. It runs against a local TLS fixture with separate records, a frozen lockfile and a synthetic development API. The fixture checks changes to both guest copies via MCP, a denied and approved diagnostic, retries, cleanup and the original Mac files. Native owner configuration and cancellation are covered by `tools/test_native_pairing.py`.
