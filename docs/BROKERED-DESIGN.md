# Brokered credentials for workspaces

**NET-01 / NET-02.** [Local Brokered GETs](BROKERED.md) run in the vault VM. This document separates the local preview from a proposed managed protocol.

## The user experience

An owner selects a vault reference, an application, an approved service and a decision rule. Inside the workspace a developer or agent runs the ordinary tool. The environment or temporary configuration file contains an opaque placeholder. Only the broker may present the actual credential to the upstream service.

The local test performs a Yarn Classic installation. An installation reads an index and several changing artifact paths. The registry can enforce read-only access without a list of individual package files. A second policy can require explicit consent for writes. That requires a method and resource contract the broker understands. An allowed shell command alone cannot establish what the tool will do.

| Mode | What the command gets | Policy decision | Status |
| --- | --- | --- | --- |
| Direct | Actual value in the guest | Before launch | Local preview |
| Mediated read | Response from a reviewed path | At the first matching read | Local preview |
| Brokered | Placeholder and a supported service endpoint | At every HTTPS GET | Local preview |

## Trust and placement

Prefer an operator-run gateway outside the Mac for managed access. The local preview uses a separate vault VM on a trusted Mac. The Mac owns the VM listener, command gate and SSH channel. Each grant binds an operation, resource, lease and command. Remote enrollment and signed identity are future work. A local administrator controls the virtualization software, storage, input and display. Neither deployment proves the integrity of a compromised Mac. Never send provider credentials to the DeskVM management service.

[Docker Sandboxes](https://docs.docker.com/ai/sandboxes/get-started/) also use microVMs. Their [credential configuration](https://docs.docker.com/ai/sandboxes/configuration/credentials/) supports placeholders and header bindings. The product hypothesis to test is whether existing vaults, native Mac workflows and operator-controlled enforcement make daily work easier.

## Proposed managed protocol

1. **Enroll an instance.** Start with an authenticated user and a reviewed profile digest. Generate an ephemeral key inside a fresh guest. A trusted issuer verifies a one-time launch challenge, the enrollment policy and possession of that key. Bind a short-lived client certificate to tenant, instance, actor, profile revision, task and control epoch. The issuer and the platform trust assumption must be documented before rollout. Apple virtualization by itself supplies no proof here. A user-supplied VM name, a source address, a lease string or the current Direct recipient key is insufficient.
2. **Resolve policy.** The broker stores mappings from the authenticated instance to opaque placeholders, vault references, destinations, allowed methods and an authentication adapter. The placeholder has no independent authority. The guest receives placeholders via the same delivery choices as Direct. Keep the private client key out of project files and the tool's environment. A guest-side connector holds it. A compromised guest can still exercise the instance's allowed rights.
3. **Make the request.** Start with an explicit HTTPS reverse gateway for clients with a configurable service URL. A guest connector authenticates each connection with mutual TLS. The broker derives the instance from that verified connection, checks the control epoch, actor, expiry, requested operation and placeholder binding, then builds a fresh upstream request. Reject ambiguous authorities, unexpected authentication fields, unsupported schemes and redirects. Disable direct egress to protected services. A plain [HTTP CONNECT tunnel](https://www.rfc-editor.org/rfc/rfc9110.html#section-9.3.6) forwards opaque bytes, so Direct's tunnel cannot rewrite HTTPS. Transparent interception, a guest trust root and certificate-pinned clients are outside the first version.
4. **Decide and send.** For sensitive actions require independent approval bound to the exact operation, resource, body digest, workspace and short expiry. Employee consent and resource-owner approval are separate decisions. Revalidate before sending. Consume approvals once. Fetch a narrowly scoped credential on demand, inject only the configured header and verify upstream TLS. First support bearer and fixed API-key headers. [AWS SigV4](https://docs.aws.amazon.com/IAM/latest/UserGuide/reference_sigv-create-signed-request.html) requires a separate signer and service-specific authorization. Hold unsupported clients closed. No automatic downgrade to Direct.
5. **Return and audit.** Return only allowed response types. Filter authentication headers, cookies and reflected credentials. Do not expose arbitrary echo endpoints. Record bounded identifiers, actor, policy digest, decision, destination class and outcome. Omit request bodies, raw URLs, secrets and placeholders. Record uncertain completion separately. Never replay a write automatically.
6. **Revoke.** On expiry, termination, control transfer, credential rotation or policy withdrawal, reject new requests and terminate open streams. Reissue on resume, fork or restore. Never carry enrollment keys in prepared images. A completed upstream action may require independent remediation.

## Gates before managed or production use

- In a synthetic registry, two concurrent workspaces use identical tools and different records. Swapping placeholders, replaying an expired grant or presenting an old instance after a fork yields zero upstream sends and zero credential reads.
- Run a real installation with unlisted package versions. Verify the issuer, guest, model output, audit logs and host files with synthetic markers. Only the broker and approved upstream should see plaintext. Verify revocation on an existing connection and interrupted approval.
- Reject changed content after approval, denied policies, unsupported authentication, missing trust, unavailable broker and cross-origin redirects. Record one decision per request, including refusal. Verify no Direct fallback.
- Validate operational latency, availability during an incident and cancellation behavior with staging owners. Obtain independent review of the enrollment trust boundary before enabling production use.
