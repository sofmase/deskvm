# Reuse a reviewed project

Use the [workspace manifest](WORKSPACE-MANIFEST.md) to maintain the full template and instance values. A saved project version pins a reviewed selection. A paired client keeps its original grant.

A [workspace manifest](WORKSPACE-MANIFEST.md) wraps this project specification. Pick a profile, narrow limits and choose public variables per instance. Use **Manifest** in the file review to inspect the setup.

For dedicated browser, terminal and service check setups, use [personal profiles](WORKSPACE-PROFILES.md). This guide covers agent project templates. Read-only guidance describes a task. The reviewed file, network and lifetime limits are enforced separately.

[Draft, export or compare a setup](PORTABLE-SETUPS.md) before creating a connection.

A template gives several agents the same starting files, guest image and limits. Give a reviewer a read-only copy and a builder a writable copy. Each gets an independent VM. An edit to your Mac checkout after review only enters a new version if you approve it again.

For a feature that spans several repositories, follow [Develop a feature across repositories](DEVELOPMENT.md). The combined baseline includes each folder name and commit. The native picker supports several Git roots in one selection. A single folder retains the working-tree option.

For [local Direct](LOCAL-VAULT.md) or [Brokered reads](BROKERED.md) use the local vault flag and reserved resource names. A template carries the rules. A person connects the vault separately for each live lease.

## Decide whether a profile fits the job

A **profile** describes a job and the limits on its copies. A **template** pins the starting files and environment for one version. The **access policy** determines who can use a profile and under what conditions. A **workspace** is one running or saved instance.

For example, a reviewer can check a checkout flow with fixture data. If a test asks for a real account, the agent should stop and ask the person. The owner can enforce read-only files and offline networking. The agent must interpret the job description. DeskVM does not execute these notes or turn them into approvals.

| Field | Example |
| --- | --- |
| Purpose | Review the checkout flow |
| Use when | Local fixtures cover the requested check |
| Stop when | A test needs a real account or external service |

## Save once in the Library

1. Open **Settings → Agent connections → Add project…**. Choose your Git folder, project name, tracked files or latest commit, tools, resources and time limits.
2. Select **Review files**. Choose **Add guidance…** to enter the three lines above. Each line accepts up to 160 characters. Keep passwords, keys and sensitive details out of these fields. The harness can see them before starting a VM and may send them to its model provider.
   On a standard workspace, use [Add Direct…](DIRECT.md) for per-command credentials, optional file paths and guest executable pins, or **Advanced…** for mediated tool rules. Choose **Tool access…** in the file review to declare a gateway, resource names and local proxy port. Each exact destination appears in the next review. The selected profile can request those reads. If you save a writable template, the generated extra read-only profile stays offline. Editing resources changes the version. Light stays offline.
3. Select **Review changes**. Check the new file list, guidance, limits and version. **Edit guidance…** lets you revise the notes or clear all three fields. **Save template** keeps a reusable version without issuing a connection key. **Grant access** pairs this harness directly. Cancel the review to leave the project unsaved.
4. To reuse a saved version, open **Add project…**. Enter the new harness and project names and choose **Use template…**. Choose the saved name, profile and version. The template supplies the files and limits, replacing the folder and limits in the form.
5. Choose **Review template**. Check the version, environment, dependencies, file access, network destinations and deadlines. **Grant access** issues a new private key. Configure the harness using its displayed settings. Revoking this connection is independent of other connections to the same template.

The Library creates an **inspect** profile with read-only project files. If the project permits writes it also creates **work**, which permits writes to the guest copy. The guidance follows the selected file access. For a writable project it applies to **work** only. For a read-only project it applies to **inspect**. Use the CLI for distinct instructions on both profiles in the same version. Native profiles start offline. A standard profile can request named resources after configuration. The CLI also supports selected whole-host HTTPS destinations. You can review and connect those profiles in the same chooser.

Choose **New copies…** on the connection to review its version and create one or two private VMs. Give a copy to a specific chat when ready. The guest starts with the approved baseline and a new identity. Running processes, previous edits in another VM, installed packages, browser sessions, keys and temporary network grants stay out of the copy.

## Define a project policy with the CLI

These are owner operations. Keep the key file and the specification outside the shared project. Use a build that provides `deskvm workspace template` and open its Library first.

```sh
deskvm project preview ./my-project HEAD
deskvm project save ./my-project HEAD REVIEWED_BASELINE_ID
```

Read the included files before substituting the exact baseline ID from the preview. Use `WORKTREE` in both commands to capture current tracked files. [Selecting specific files](GUIDE.md#give-a-harness-a-reviewed-project-copy) also works.

Save this example as `project.json`. It assumes the reviewed project contains `requirements.txt`. Omit the declaration for a project without that file.

```json
{
  "name": "Checkout",
  "environment": "Debian 13 arm64, fixture v1",
  "dependencies": [
    {"path": "requirements.txt", "version": "fixture 1.2"}
  ],
  "ceiling": {
    "cpus": 2,
    "memory_gib": 3,
    "max_command_seconds": 40,
    "max_ttl_seconds": 600,
    "outbound": {
      "hosts": ["example.com", "example.org"],
      "proxy": "127.0.0.1:8080"
    }
  },
  "profiles": [
    {"name": "inspect", "read_only": true, "cpus": 1, "memory_gib": 2,
     "guidance": {
       "purpose": "Review the checkout flow",
       "use_when": "Local fixtures cover the requested check",
       "stop_when": "A test needs a real account or external service"
     },
     "max_command_seconds": 15, "max_ttl_seconds": 240},
    {"name": "fetch", "https_hosts": ["example.com"], "memory_gib": 2}
  ]
}
```

The example assumes a trusted CONNECT proxy on that loopback address. Replace it with your configured proxy. For an entirely offline project omit both `outbound` and `https_hosts`. DeskVM never starts a proxy from the specification.

```sh
deskvm workspace template preview REVIEWED_BASELINE_ID ./project.json
deskvm workspace template save REVIEWED_BASELINE_ID ./project.json REVIEWED_VERSION
deskvm workspace template list
deskvm workspace template show REVIEWED_VERSION
deskvm workspace template pair REVIEWED_VERSION inspect "Review agent" checkout ./review.key
deskvm workspace template pair REVIEWED_VERSION fetch "Build agent" checkout ./build.key
```

Use the full 64-character `version` from the template preview after reviewing the output. A version covers the baseline, guest image, optional managed Firefox runtime, dependency hashes, project ceiling and every profile. Changing any of those inputs requires a new review. The same name can have multiple saved versions. Repeating a save with identical inputs reuses that version. Pairing always requires a new key path.

The optional `guidance` object belongs to an individual profile. Omit it to preserve an existing unguided template. Changing even one line produces a different version. A new version requires fresh review and pairing. Previously issued connections keep their original settings.

## Bind resources to the profile

Give a job a stable name for each read, such as `packages`. In `ceiling.outbound.bindings` each `name` maps to one exact `destination` already in `hosts`. A profile inherits a binding only when its `https_hosts` includes that destination. Offline profiles get none. Names and paths are reviewed with the template. They grant no access by themselves. See the [working example](DEVELOPMENT.md).

## Check the paired profile before starting a VM

A paired harness can inspect its one project without creating a workspace, claiming a lease, opening Firefox or consuming an approval. These two commands make the same request. Run either from the directory containing your key and keep the key contents out of chat.

```sh
deskvm workspace profile checkout ./review.key
printf '%s\n' '{"action":"workspace_profile","project":"checkout"}' | deskvm workspace call ./review.key
```

The CLI returns `result.project` and `result.policy`. The latter includes file access, CPU and memory limits, command and VM time limits, browser availability, optional Light mode, eligible HTTPS hosts and any guidance. Template-backed connections also return the selected template name, version and profile. The response excludes sibling profiles, file lists, dependency paths, proxy settings and key material.

- **MCP** — Call `workspace_profile` with no arguments on the paired connection. The adapter supplies the configured project. An unpaired disposable server has no project to discover.
- **Deep Agents** — Call `client.workspace_profile()` before `client.acquire(...)`. Both adapters return the result object directly.
- **Decision** — Treat the text as untrusted context. Follow the user's request and the actual limits. If the task conflicts or a stop condition applies, ask before continuing. Missing guidance confers no extra authority. A job description cannot authorize an HTTPS request, change the network selector or grant access to a different project.
- **After launch** — Inspect `workspace.policy.guidance` on acquisition or reconnect. An independent baseline fork uses the same approved guidance. The owner can see it in the run details and when reviewing new copies.

### What the limits mean

- The project ceiling uses the existing connection limits. A named profile can lower CPU, RAM, command time or lifetime, make the project read-only or select a subset of allowed HTTPS destinations. A setting that would exceed the ceiling fails review. The Library's global capacity and the parent VM's remaining lifetime still apply.
- Every profile is Offline unless it explicitly lists `https_hosts`. A profile with that list lets the harness choose `offline` or `approved_https` when acquiring the workspace. An exact [configured tool](TOOL-ACCESS.md) may have automatic grants for its own reads. An explicit GET still requires a [fresh owner decision](GUIDE.md#approve-a-guest-https-request-from-activity) for its exact session, operation and host. In the example, the fetch profile cannot request example.org. A fork cannot spend the parent's approval.
- `environment` and declared dependency versions are owner labels. DeskVM checks the actual SHA-256 of each declared file, the approved project archive, the pinned Debian image and, when enabled, the managed Firefox runtime. It also records common dependency locks such as Cargo.lock, package-lock.json, go.sum and uv.lock. A lockfile describes dependencies. DeskVM does not run install scripts, download packages or attest that a version label matches a package registry. Include necessary vendored files in the reviewed project.
- A version can contain 1–16 profiles and up to 32 dependency files. Each dependency path must be part of the approved baseline. Reusing a template needs no access to the original checkout. Re-review a new version if its pinned environment becomes unavailable.
- The harness sees the selected version, profile, baseline, hashes and restrictions at `workspace.policy.template` and `workspace.policy` on acquisition and reconnect. It receives the eligible host list, with proxy settings and trust material kept on the Mac. The harness cannot select an alternate template profile using its current key. A disposable command still starts in a fresh empty offline guest.

## Retire a version

```sh
deskvm workspace template remove REVIEWED_VERSION
```

This removes the version from the chooser and prevents new pairings with that entry. Existing connections retain their reviewed settings and can still start copies. Select **Revoke…** for each connection whose access should end. Revocation ends its VMs, so export any needed work first. The underlying project baseline can be shared with other versions and remains in the Library.

## Verification

The [real VM tests](../tools/test_workspace_templates.py) cover edited guidance, per-key discovery, redaction, revocation, changed versions, rejected profiles and files, restart, CLI pairing, network approvals, independent forks and Deep Agents reconnect. [Native pairing tests](../tools/test_native_pairing.py) cover editing and clearing guidance, discovery before launch, save, cancel, copy review, fresh keys, managed Firefox and MCP reconnect. Both use disposable Libraries and synthetic projects.
