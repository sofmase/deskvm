# Reuse a reviewed project

A template gives several agents the same starting files, guest image and limits. Give a reviewer a read-only copy and a builder a writable copy. Each gets an independent VM. An edit to your Mac checkout after review only enters a new version if you approve it again.

## Save once in the Library

1. Open **Agent workspaces → Connections → Connect a harness…**. Choose your Git folder, project name, tracked files or latest commit, tools, resources and time limits.
2. Select **Review files**. Check the file list and the template summary. **Save template** keeps that version locally without issuing a connection key. Cancel to leave the project unsaved.
3. To use it, open **Connect a harness…**. Enter the new harness and project names and choose **Use template…**. Choose the saved name, profile and version. The template supplies the files and limits, replacing the folder and limits in the form.
4. Choose **Review template**. Check the version, environment, dependencies, file access, network destinations and deadlines. **Grant access** issues a new private key. Configure the harness using its displayed settings. Revoking this connection is independent of other connections to the same template.

The Library creates an **inspect** profile with read-only project files. If the project permits writes it also creates **work**, which permits writes to the guest copy. Both are Offline. A profile made with the CLI can include selected HTTPS destinations. You can review and connect those profiles in the same chooser.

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

### What the limits mean

- The project ceiling uses the existing connection limits. A named profile can lower CPU, RAM, command time or lifetime, make the project read-only or select a subset of allowed HTTPS destinations. A setting that would exceed the ceiling fails review. The Library's global capacity and the parent VM's remaining lifetime still apply.
- Every profile is Offline unless it explicitly lists `https_hosts`. A profile with that list lets the harness choose `offline` or `approved_https` when acquiring the workspace. A GET still requires a [fresh owner decision](GUIDE.md#approve-a-guest-https-request-from-activity) for its exact session, operation and host. In the example, the fetch profile cannot request example.org. A fork cannot spend the parent's approval.
- `environment` and declared dependency versions are owner labels. DeskVM checks the actual SHA-256 of each declared file, the approved project archive, the pinned Debian image and, when enabled, the managed Firefox runtime. It also records common dependency locks such as Cargo.lock, package-lock.json, go.sum and uv.lock. A lockfile describes dependencies. DeskVM does not run install scripts, download packages or attest that a version label matches a package registry. Include necessary vendored files in the reviewed project.
- A version can contain 1–16 profiles and up to 32 dependency files. Each dependency path must be part of the approved baseline. Reusing a template needs no access to the original checkout. Re-review a new version if its pinned environment becomes unavailable.
- The harness sees the selected version, profile, baseline, hashes and restrictions at `workspace.policy.template` and `workspace.policy` on acquisition and reconnect. It receives the eligible host list, with proxy settings and trust material kept on the Mac. The harness cannot select an alternate template profile using its current key. A disposable command still starts in a fresh empty offline guest.

## Retire a version

```sh
deskvm workspace template remove REVIEWED_VERSION
```

This removes the version from the chooser and prevents new pairings with that entry. Existing connections retain their reviewed settings and can still start copies. Select **Revoke…** for each connection whose access should end. Revocation ends its VMs, so export any needed work first. The underlying project baseline can be shared with other versions and remains in the Library.

## Verification

The [real VM tests](../tools/test_workspace_templates.py) cover changed versions, rejected profiles and files, restart, CLI pairing, network approvals, independent forks and Deep Agents reconnect. [Native pairing tests](../tools/test_native_pairing.py) cover save, cancel, copy review, fresh keys, managed Firefox and MCP reconnect. Both use disposable Libraries and synthetic projects.
