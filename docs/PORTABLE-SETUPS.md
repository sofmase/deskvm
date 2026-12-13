# Share a project setup and review changes

For per-instance values on the same Mac, use [workspace manifests](WORKSPACE-MANIFEST.md). Portable export below is the narrower format for another owner.

A colleague wants to work on the same feature. Send the setup, let them choose their repositories and let them decide which tools and records to connect. They can keep working offline. An exported setup contains the template specification, including all profiles. It excludes project contents, the saved baseline, grants, vault record selections and pairing keys.

## Start with a task

Ask a local assistant to “Draft a workspace for feature work across repositories. Keep it offline. Stop if a production service is needed.” With permission to use the local owner CLI, the assistant can generate a draft. A paired agent can describe the proposal and hand it to the owner. Purpose, use and stop conditions are guidance. They grant no access.

```sh
deskvm workspace template draft "Feature" "Develop a feature" "Work spans repositories" "Production access required" > setup.json
```

In **Settings → Agent connections → Add project…**, choose a project and review its files. Choose **Load setup…** and select the JSON and a profile. Review the resulting files, guidance, tools, destinations, approvals and runtime limits. Check any text from another person as untrusted input. A new review uses your baseline and the selected profile. Use **Save template** to keep the version. Grant a connection only after reviewing it. For explicit dependency declarations use the CLI.

## Share settings

In **Use template…**, select a saved template and choose **Export setup…**. Review all profiles before sharing the JSON. Commands, usernames, endpoints, configuration text and guidance may contain private information. Never put credentials in any of these fields. Share an offline setup or one using the built-in local vault transport. Export refuses custom proxy settings, trust overrides and gateway routes. Recreate those settings locally.

For local credentials, review [Direct](DIRECT.md) or [Brokered](BROKERED.md) with the recipient. They select vault records inside their own [vault VM](LOCAL-VAULT.md) for each run. A tool pin declares exactly which binary must be installed. Share a verified source and the expected digest separately. No executable travels in this file.

## Keep a version pinned

Prepare an approved baseline and review the new template before saving it. Replace the capitalized identifiers with full reviewed digests from the preceding steps.

```sh
deskvm project preview ./my-project HEAD
deskvm project save ./my-project HEAD REVIEWED_BASELINE_ID
deskvm workspace template preview REVIEWED_BASELINE_ID setup.json
deskvm workspace template save REVIEWED_BASELINE_ID setup.json REVIEWED_VERSION
deskvm workspace template export REVIEWED_VERSION > shared.json
deskvm workspace template compare PREVIOUS_VERSION REVIEWED_VERSION
```

Use **Use template… → Compare…** to compare two saved versions. Inspect changes to files, runtime references, pinned dependencies, access and prompts. The CLI returns field paths with the old and new values and represents a custom CA by its digest. The owner API supports the same template commands via `deskvm api workspace template`. Only an owner should use these interfaces.

Changes require a fresh review. A changed digest prevents saving against the old preview. Existing connections remain on their chosen versions. Pair the new version separately, test it and explicitly retire the old connection when ready. See [project templates](WORKSPACE-TEMPLATES.md) for pairing and dependency checks. There is no background update or organization-wide distribution.
