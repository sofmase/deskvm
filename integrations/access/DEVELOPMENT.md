# Serve one development resource

This optional open source reference service runs under the operator's account on a separate machine. A [configured tool](../../docs/TOOL-ACCESS.md) can trigger an exact read during its ordinary work. A developer can also request a fixed resource by name. The service checks the authenticated principal, resolves only the configured records at request time and performs one configured HTTPS GET. The Mac receives the approved result. The service keeps provider authentication material. See the [workspace guide](../../docs/DEVELOPMENT.md) for the developer experience.

## Enable Direct delivery

The default application denies Direct requests. Enable only in a separate trusted deployment where the named principal is entitled to receive the actual credential. Add `deskvm_channel.py` from the packaged access directory (the same source as `guest/personal-vault/channel.py`) alongside the service modules. Install a reviewed Python `cryptography` package with X25519 and AES-GCM support. Use `application(root, allow_direct=True)`. The same configured Keeper and Bitwarden readers or registered `sources` resolve the value.

Follow the private directory, authenticated `REMOTE_USER` and independent TLS requirements below. Preserve the request's `DeskVM-Recipient` public key header through the gateway. Reject duplicate headers. Never use it to authenticate a caller. Have the trusted gateway establish identity independently, strip caller-supplied identity headers and avoid request/response logging. The included loopback proxy and a hostname alone do not authenticate an actor. A deployment requiring a client identity mechanism unsupported by the current host helper needs an authenticated operator integration before use.

Create a separate `team-read.json` in the private root. Use an enrolled record ID and a Unix expiry within 90 days. Zero deliberately denies delivery.

```json
{"version":3,"mode":"direct","source":"keeper","record":"staging-id","actors":["developer"],"expires_at":0}
```

The operator supplies a short, nonempty string that fits the encrypted envelope. The command requests it at launch. The service checks the policy, reads the credential, encrypts to the fresh recipient, rechecks expiry and logs an outcome without recording the value. The guest authenticates the envelope context using the gateway alias. Any authorized actor with a key they control can obtain this credential. This flow has no proof of hardware or workspace identity. See the [Direct guide](../../docs/DIRECT.md) and [separate Brokered proposal](../../docs/BROKERED-DESIGN.md).

## Try a local fixture

```sh
python3 integrations/access/deskvm_development.py demo
python3 -m unittest discover -s integrations/access
```

The demo runs an in-process synthetic allowed read and a denied read, prints the audit events and removes its private fixture. It never opens a listener, contacts a vault or reads an existing account. The [template test](../../tools/test_workspace_templates.py) covers the real Debian client with a simulated TLS origin and synthetic identity.

## Deploy a staging read

1. Put `deskvm_access.py`, `deskvm_read_adapters.py` and `deskvm_development.py` together in a trusted Python 3.11+ environment. Use a dedicated service account and a new absolute private root, mode `0700`. Keep this root separate from the independent health-check service and from the Mac. Provider files and alias definitions are regular service-owned files, mode `0600`. Configure a narrowly scoped staging record using the [Keeper or Bitwarden instructions](README.md#connect-an-approved-test-vault).
2. Create one JSON file per alias. For example, `ui-kit.json` below refers to an immutable package. Replace the illustrative digest with one obtained through an independent build or review process, choose a real staging endpoint, and replace `0` with an expiry in Unix seconds within the next 90 days. The example denies access as written.
3. Run `python3 deskvm_development.py preflight /srv/deskvm-reads ui-kit alice` on the service. This checks the definition and required files without fetching a token. Use separate names for changed targets or digests and withdraw old definitions.
4. Expose the WSGI callable only behind an independently authenticated HTTPS gateway. Example application module follows. Configure the server to populate `REMOTE_USER` from the authenticated principal, reject untrusted identity headers, prohibit shared caching and restrict access to the upstream process. Enforce request and response limits, concurrency, rate limits, hard timeouts and no request/response capture at that boundary.
5. Use a gateway whose authentication is already bound to this user's connection, such as an independently authenticated per-user network tunnel. The guest helper sends no cookies, provider headers or client certificate. A bare CONNECT proxy does not establish the WSGI user. If the gateway cannot securely bind the principal, leave the feature disabled. No shared IP-to-user mapping, URL token or shared account.
6. Configure the exact public DNS name and loopback CONNECT proxy on the Mac. The service uses `GET /deskvm/v1/ui-kit`. DeskVM rejects private DNS results, redirects and sibling paths for a named grant. Use a dedicated gateway host without a separate unrestricted grant. No inbound listener is added to the Mac.

```json
{
  "version": 2,
  "actors": ["alice"],
  "expires_at": 0,
  "target": "https://packages.example.org/releases/ui-kit-1.2.0.tgz",
  "headers": [
    {"name": "Authorization", "style": "bearer", "source": "keeper", "record": "stagingRecord"}
  ],
  "output": {"sha256": "0000000000000000000000000000000000000000000000000000000000000000"}
}
```

```python
from deskvm_development import application
app = application("/srv/deskvm-reads")
```

## Change the source without changing the agent

In the workspace set `packages=ui-kit`. The agent asks for `packages`. The gateway alias `ui-kit` names the definition above. Its target, header format, record references and output stay on the service. For a metric, use a separate definition and replace `output` with `{"field":["status","readyReplicas"]}`.

Use one to four distinct credential headers with `raw` or `bearer` values. Keep routing and transport headers out of the definition. Every source and record pair must be unique. By default the service registers `keeper` and `bitwarden`. Set `source` to `readonly` in the example to use this operator-supplied registry instead.

```python
from deskvm_development import application
from deskvm_read_adapters import installed_sources

adapters = installed_sources()
sources = {"readonly": adapters["bitwarden"]}
app = application("/srv/deskvm-reads", sources=sources)
```

To switch backends, register the replacement reader and check its record IDs. A reader is trusted service code with signature `reader(root, record) -> str`. Keep connector secrets on the service. Policy files contain no shell commands, imports or literal credentials. Supplying `sources` replaces the default registry. Register only trusted readers. The built-in CLI preflight covers default names. For a custom registry call `policy(Path("/srv/deskvm-reads"), "ui-kit", "alice", time.time(), sources)` from `deskvm_development` to validate the definition, then separately check connector configuration. Policy validation alone does not exercise the connector.

## Upgrading from dev.33

Deploy all three modules together. Keep existing unversioned definitions until their replacements are verified. The compatibility adapter translates the older forms below. For new reads use version 2 when the target accepts the header contract. Dedicated cluster trust settings remain available through the older cluster adapter.

### Legacy read contracts

Every unversioned definition includes `actors`, `expires_at`, `provider`, `kind` and `target`. Choose an administrator-controlled, read-only endpoint with a literal HTTPS path. Use only non-sensitive static query parameters. Never embed a credential in a URL or policy. The client cannot choose the provider, record, headers, target, projection or HTTP method.

| Kind | Authentication on the service | Allowed output |
| --- | --- | --- |
| `gitlab` | `keeper` or `bitwarden`, one `record`, [private token header](https://docs.gitlab.com/api/rest/authentication/) | [Archive](https://docs.gitlab.com/api/repositories/#get-file-archive) or file with required `sha256` |
| `jfrog` | One `record` from either provider, bearer header | Package with required `sha256` |
| `bearer` | One `record` from either provider, bearer header | One finite number from the configured JSON `field` |
| `datadog` | Distinct `record` and `application_record` from the same provider for [API and application keys](https://docs.datadoghq.com/api/latest/authentication/) | One number from `field` |
| `eks` | `provider: aws`, fixed `profile` and `cluster`, service-owned [AWS CLI](https://docs.aws.amazon.com/cli/latest/reference/eks/get-token.html) at `ROOT/aws` and `ROOT/CLUSTER.ca.pem` | One number such as `["status","readyReplicas"]` from a development deployment |
| `fixture` | Synthetic `record` and `fixture://sample` | Fixed demo bytes checked against `sha256` |

For EKS use a regular service-owned executable, a dedicated AWS profile under the service home and the matching cluster CA. Grant only the necessary provider and Kubernetes read permissions. The operator controls the cluster URL and certificate. The service invokes the CLI only for an actual read. A `field` path can contain simple object keys and nonnegative array indexes. String values, missing fields and arbitrary logs are denied. Limit results to 4 MiB. No upload, install, redirect, write or automatic archive extraction is supported.

## Operations and limits

Withdraw access by removing an actor or an alias on the service and revoking unused Mac connections. Policy is read before lookup, again before dispatch and again before releasing the result. A completed provider request cannot be recalled. A policy change may still occur between checks. The operator log `reads.jsonl` records a timestamp, principal, alias and outcome. A served event records the decision to return data. It cannot confirm delivery. Protect, rotate and monitor it independently. No tamper resistance is claimed.

The Mac grants one local read at a time. The owner may preauthorize specific paths for a reviewed tool command. The tool caches the result only for its command, though clients may persist copies. The service independently checks the actor and expiry on each call. It cannot attest that a particular Mac approval occurred and cannot enforce single use outside DeskVM. An authenticated actor with another route to the gateway may request the same allowed resource. Require a separate approval service for sensitive operations. Keep server credentials, role caches, crash reports and logs under the operator's control. A digest verifies bytes against a trusted pin. It cannot establish that a package is safe or secret-free. Reject files containing credentials at publication time.

Provider clients and network authentication require staging validation. Synthetic tests exercise the request contract, timing and output handling. They do not certify any live provider, endpoint, tenant or production access.
