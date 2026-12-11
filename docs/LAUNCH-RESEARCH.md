# DeskVM launch research

Research snapshot, 11 December 2026. GitHub’s public API identified DeskVM as an MIT-licensed public repository. The newest release returned during research was the `v0.1.1-dev.24` prerelease, with an Apple silicon DMG and SHA-256 file. At that time the stable-release API and the proposed public skill file both returned HTTP 404. Link the installer to a tested release tag and check the skill against public `main` on launch day. [Repository metadata](https://api.github.com/repos/sofmase/deskvm) · [Release and assets](https://github.com/sofmase/deskvm/releases/tag/v0.1.1-dev.24) · [Public skill path](https://github.com/sofmase/deskvm/blob/main/skills/deskvm/SKILL.md)

## What to show in the README

| Primary example | What DeskVM can borrow |
| --- | --- |
| Apple’s `container` puts a real demo above installation and explains the visible output and cleanup of the first run. | Show a Linux application open on the Mac. Beside the first agent command, give the expected Linux output and say when the workspace goes away. [Apple container](https://github.com/apple/container#readme) |
| Lima follows installation and VM startup with a Linux `uname` command, before container and Kubernetes examples. | Let readers reach one reproducible Linux result before choosing a workflow or reading the architecture. [Lima](https://github.com/lima-vm/lima#getting-started) |
| GitHub CLI puts a real terminal screenshot near its short description and gives coding-agent users a distinct skill installation section. | Give the Mac app and the agent skill separate entry points. Show a real screenshot of the workspace handoff, with enough context to recognize the action. [GitHub CLI](https://github.com/cli/cli#readme) |
| Bubblewrap explains which protections depend on the caller’s policy. | Describe the specific offline profile, which files the agent can see, who approves access, and what was tested. Link the detailed evidence from that claim. [Bubblewrap](https://github.com/containers/bubblewrap#sandbox-security) |

## Distributing one skill across harnesses

Publish `skills/deskvm/SKILL.md` plus its companion files. The standard requires a matching lowercase `name` and a nonempty `description` explaining when to use the skill. Vercel’s CLI searches a repository’s `skills/` directory. [Agent Skills specification](https://agentskills.io/specification) · [CLI discovery rules](https://github.com/vercel-labs/skills/blob/main/docs/creating-skills.md#skill-discovery)

After publishing, try these in a fresh project. The first command lists discoverable skills. The second prompts for the agent selection and copies the files. The CLI detects installed agents and offers a choice when it detects none. For unattended installation, append `--agent codex --yes` or substitute an explicit target. Project scope is the default. Add `--global` for a user-wide installation. [Vercel CLI commands](https://github.com/vercel-labs/skills/blob/main/docs/commands.md) · [Supported agents](https://github.com/vercel-labs/skills/blob/main/docs/agents.md)

```sh
npx skills add sofmase/deskvm --list
npx skills add sofmase/deskvm --skill deskvm --copy
```

| CLI target | Documented project skill root |
| --- | --- |
| `claude-code` | `.claude/skills/`. [Claude Code](https://code.claude.com/docs/en/skills#where-skills-live) |
| `codex` | `.agents/skills/`. [Codex](https://developers.openai.com/codex/skills/) |
| `cursor` | `.agents/skills/` or `.cursor/skills/`. [Cursor’s skill documentation](https://cursor.com/docs/context/skills) |
| `opencode` | `.opencode/skills/`, with `.agents/skills/` supported for compatibility. [OpenCode](https://opencode.ai/docs/skills/) |

For a custom harness that reads Agent Skills, copy the complete `skills/deskvm/` directory into its configured skill root. Include any scripts and relative references. A custom LangChain Deep Agents application can pass that root through its `skills` argument and make it readable by its backend. Skill discovery and the ability to run a guest command are separate checks. Test the latter with the DeskVM binary and a paired connection on the Mac. [Agent Skills structure](https://agentskills.io/specification#directory-structure) · [Deep Agents skill configuration](https://docs.langchain.com/oss/python/deepagents/skills)

## Where to launch

- **Show HN** fits when someone can download the app and try an interesting workflow. The maker must write the submission in their own words and be available for questions. Titles begin with `Show HN`. The guidelines prohibit generated submission text, AI-edited comments and soliciting upvotes. A tagged prerelease with a reproducible demo gives readers a direct route to the software. [Show HN guidelines](https://news.ycombinator.com/showhn.html) · [HN site guidelines](https://news.ycombinator.com/newsguidelines.html)
- **r/macOS Developer Saturday** reaches Apple silicon users. The window is Saturday from 00:00 through 23:59 UTC, limited to one promotional post per user per week. Disclose that you develop the app, explain the Mac use case, and use a real screenshot. The moderators explicitly welcome GitHub links. [Moderator announcement](https://www.reddit.com/r/MacOS/comments/1rsxzup/new_policy_introducing_developer_saturday/)
- **skills.sh** reaches people looking for an installable agent skill. Its directory uses installation telemetry from the CLI. Publish the skill and put the working command in the README so genuine installs can surface it. [skills.sh FAQ](https://skills.sh/docs/faq)
