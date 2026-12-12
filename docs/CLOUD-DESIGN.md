# Organization workspaces · proposed design

**Decision status** · Future service. The open source preview runs independently. No organization account, managed entitlement, Okta connector or production executor ships here.

A teammate shares a task they already know how to perform. Another employee opens it on a Mac or asks an agent for help. The customer controls which resource can be used. A published definition contains no credentials. This design extends the [local workflows](WORKSPACE-PROFILES.md) and keeps a self-hosted installation useful without a subscription.

## What stays local

The [development preview](DEVELOPMENT.md) runs with a local catalog of profiles, reviewed Git copies and optional per-read approvals. Each named development resource maps to a fixed service operation on customer infrastructure. An operator can grant a pinned artifact or a numeric status read. Personal logins, the separate health-check service and the development gateway have different access rules.

The first managed feature would distribute signed profile versions and assignments to eligible groups. Map a resource name to a versioned operator policy and bind every service decision to a principal, purpose, tenant, operation and expiry. The current local grant cannot prove this to a remote operator. Validate assignment removal and policy rollback before introducing organizational write approvals. No vault record value belongs in the catalog.

## A shift on call

1. The platform team defines two profiles for Payments. *Investigation* permits reads of selected logs and metrics. *Response* permits requesting one supported recovery operation. These are separate runtimes with separate privileges. There is no token upgrade in the investigation shell.
2. A person can receive a task directly or discover it through their on-call group. An assignment can expire or last until revoked. Okta is the proposed first source of membership. Membership makes a profile discoverable. Check current eligibility again before activation.
3. “Find the cause of the payment errors.” The agent reads allowed purposes, asks for Investigation and stops after showing evidence. Routine access can be preauthorized for the responder on duty.
4. “Roll back if I confirm.” Response opens for ten minutes. It receives the incident reference and a reviewed summary only. The agent proposes one change to Payments from 2.14.3 to 2.14.2. The responder sees the trusted destination, expected version, actor, purpose and expiry on an independent channel.
5. The customer executor checks the policy again, claims the exact request once and calls the provider. A changed target or version needs a new decision. If the outcome is unknown, reconcile with the provider before trying again. A denial leaves the read path intact. Routine releases stay in CI/CD.

Durations and names are examples. This scenario requires controls beyond the current self-hosted health check and named development reads. It is unsuitable for production until independently reviewed and authorized.

## Domain model and authority

| Concept | Owner and lifecycle |
| --- | --- |
| Profile version | Immutable, reviewed setup, guidance and required capability names. Draft, review, publish, retire. A template pins the starting inputs. A revision gets a new digest. |
| Assignment | Organization maps one user or group to a published version. Optionally expires. End assignment on departure, role change or withdrawal. |
| Access policy | Customer sets separate decisions for activating a workspace, delegating to an agent and performing an operation. Each can allow, deny or require a specified approver. Denial wins. |
| Workspace | One runtime, local or separately managed. May be persistent or disposable. Identified independently of its profile. |
| Session | Bounded use by an authenticated person or agent for a task. Session expiry, disk retention and assignment expiry are independent. |
| Binding | Customer-owned mapping from a permitted capability to a record, issuer or service. Keep vault identifiers, credential material and provider bootstrap keys on the customer side. |
| Request and decision | One actor, represented person, tenant, resource, operation, exact arguments, profile and policy versions, start and end time. Bind any approval to these fields. Record who decided and why. |
| Execution receipt | Customer records a terminal outcome or an unknown outcome and an opaque correlation ID. No response bodies, keys, prompts or shell transcripts in the control service. |

**Where rules apply.** Personal choices may narrow an organization grant. They cannot expand it. The most restrictive applicable decision wins. Use the earliest expiry of assignment, session, operation, approval and underlying provider authorization. Check again at use. Cancel outstanding work when a policy or binding is superseded and deny new privileged activity when state is stale. A locally copied bearer token may outlive every DeskVM clock. Use provider-enforced short lifetimes or mediated execution where withdrawal matters.

## Interfaces to build in order

| Stage | Implementation | Acceptance test |
| --- | --- | --- |
| 1 · Distribution | Versioned profile registry, tenant isolation, publisher signatures, group and task assignments, retirement and local diff. First connector would use Okta sign-in and a separate source of current membership. | Two test tenants, overlapping group names, two Macs, a joiner, a transfer and a departure. No cross-tenant visibility. Revoked users lose discovery and activation. |
| 2 · Review | Resolve current policy for each actor, task and version. Keep employee consent, independent approval and execution separate. Sign and expire decisions. Integrate audit export with the customer's destination. | Change membership and expiry during pending requests. Denied, reordered, repeated or stale requests cannot dispatch. Measure withdrawal time and document in-flight limits. |
| 3 · Customer execution | Start from the existing fixed check. Bind one customer-hosted read connector with policy-bound inputs. Use a short-lived workload identity when available. Only the approved destination or executor can receive a value. | Reuse one connector with two teams. Compare onboarding time, maintenance and offboarding against their current process. Run with synthetic records, then approved staging. |
| 4 · Higher impact | A separately approved connector can express a specific operation with target-level preconditions, independent review and reconciliation. Preserve the organization's existing emergency access process. | Security review of the identity chain, compromised-host assumptions, cancellation, audit integrity and the provider's own policy. Require a separate production decision. |

Distribute reviewed tool and resource definitions with the profile. Keep credential resolution and account configuration under customer control. A developer should be able to run `yarn install` normally once their development workspace has approved package read access. Test the dependency graph, cached packages and install scripts. The registry credential should stay with the customer-controlled connector wherever possible. Avoid per-package approval. Keep publishing in the existing pipeline. The local preview supports a configured command consuming pinned inputs. The registry and vault are deployment choices.

## What the customer buys

The managed service would coordinate distribution, assignment, approvals, policy versions, withdrawal and evidence across teams. Customer infrastructure resolves secrets and enforces access. Existing identity, vault, network and audit products remain authoritative in their domains. Keeper and Bitwarden have local integrations. Zscaler routing and Sentinel export are possible future adapters, each requiring separate compatibility work.

The buyer test is repeatability. A second team should adopt the same workflow without writing custom integration code. Measure time to readiness and staff hours before claiming savings. Document where a customer already has equivalent controls.

## Trust assumptions

The Mac controls local VMs, storage, administration, display and input. Keep a required privileged device. Use a separate trusted approval channel and customer-side enforcement for sensitive actions. A compromised endpoint may still abuse an authorized session or falsify what a person sees. A copy of a profile cannot attest the machine running it. External model clients and tools remain subject to their own controls. A change to this trust model needs a new review.
