"""Offline interface checks. Runtime and human journeys remain separate release evidence."""
import ast
import json
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]


def read(p):
    return (ROOT / p).read_text(encoding="utf-8")


def check():
    features = json.loads(read("integrations/capabilities.json"))
    plugin = "plugins/deskvm/"
    skill = "skills/deskvm/SKILL.md"
    problems = []

    def expect(test, message):
        if not test:
            problems.append(message)

    ids = set()
    cli, api = set(), set()
    for row in features:
        key = row["id"]
        expect(key not in ids and re.fullmatch("[a-z][a-z0-9-]+", key), f"Invalid or duplicate feature {key}")
        ids.add(key)
        for field in ("ui", "title", "skill"):
            expect(isinstance(row.get(field), str) and len(row[field].strip()) > 5, f"{key} needs {field}")
        for field in ("cli", "api"):
            expect(isinstance(row.get(field), list) and row[field] and all(
                isinstance(t, str) and t.strip() for t in row[field]), f"{key} needs {field} routes")
        expect(row["authority"] in {"personal", "owner", "human", "agent", "paired"}, f"{key} needs a scope")
        cli.update(c.split()[0] for c in row["cli"])
        api.update(row["api"])

    main = read("src/main.rs").split("fn main() {", 1)[1].split("/// True when", 1)[0]
    branches = re.findall(r'^        ("[a-z0-9-]+"(?:\s*\|\s*"[a-z0-9-]+")*)\s*=>', main, re.M)
    actual = set(re.findall(r'"([a-z0-9-]+)"', " ".join(branches)))
    # Private QA commands never enter the public owner API or the agent surface.
    private = {"snap", "workspace-ui", "gpu-selftest"}
    expect(actual - private == cli, f"CLI catalog mismatch {sorted(cli ^ (actual - private))}")
    examples = [cmd for row in features for cmd in row["cli"]]
    personal = read("src/personal.rs").split("pub(crate) fn cli(", 1)[1].split("\n}", 1)[0]
    subcommands = set(re.findall(r'^        \["([a-z-]+)"', personal, re.M))
    templates = read("src/sandbox/templates.rs").split("pub(super) fn cli(", 1)[1].split("\n}", 1)[0]
    public_ws = read("src/sandbox/sessions.rs").split("pub(crate) fn cli(", 1)[1].split("\n}", 1)[0]
    for prefix, names in (("personal", subcommands),
                          ("workspace", set(re.findall(r'cmd\s*==\s*"([a-z-]+)"', public_ws)) - {"worker", "probe-parking", "recover-worker"}),
                          ("workspace template", set(re.findall(r'cmd\s*==\s*"([a-z-]+)"', templates)))):
        mapped = {s.removeprefix(prefix + " ").split()[0] for s in examples if s.startswith(prefix + " ")}
        expect(names and mapped == names, f"{prefix} subcommand mismatch {sorted(names ^ mapped)}")
    native = read("src/sandbox/sessions/agent/schema.rs")
    tools = set(re.findall(r'\(\s*"([a-z_]+)"\s*,\s*"', native))
    expect("acquire_workspace" in tools and "workspace_decision" in tools, "Missing retained workspace tools")
    paired = set()
    for src in ("deskvm_mcp", "deskvm_workspaces"):
        tree = ast.parse(read(f"integrations/mcp/{src}.py"))
        paired.update(fn.name for fn in ast.walk(tree) if isinstance(fn, ast.AsyncFunctionDef) and any(
            isinstance(d, ast.Call) and isinstance(d.func, ast.Attribute) and d.func.attr == "tool"
            for d in fn.decorator_list))
    expect((tools | paired) <= api, f"Map new tools {sorted((tools | paired) - api)}")
    authority = {row["id"]:row["authority"] for row in features}
    for name in ("vault", "check", "handoff", "projects"):
        expect(authority.get(name) == "human", f"Preserve the human decision for {name}")
    expect(authority.get("development") == "human", "Keep the Mac file review in development")
    expect(authority.get("workspace-tools") == "paired" and "policy.tools" in read("skills/deskvm/SKILL.md"), "Keep ordinary tool access paired")
    expect(authority.get("workspace-resources") == "paired", "Keep named resource requests paired")
    expect(authority.get("development-reads") == "paired", "Keep resource reads off the offline starter")
    for name in ("connections", "results", "recovery", "folders", "certificates", "network", "debian-image"):
        expect(authority.get(name) == "owner", f"Preserve owner control for {name}")
    owner = read("src/sandbox/sessions.rs").split("enum OwnerCommand {", 1)[1].split("\n}", 1)[0]
    actions = {re.sub(r'(?<!^)(?=[A-Z])', '_', a).lower()
               for a in re.findall(r"^    ([A-Z]\w*)", owner, re.M)}
    mapped = {s.removeprefix("workspace owner ") for s in api if s.startswith("workspace owner ")}
    expect(actions == mapped, f"Owner API catalog mismatch {sorted(actions ^ mapped)}")
    for row in features:
        public = {s for s in row["api"] if not s.startswith(("workspace owner ", "workspace template ", "workspace pair ", "api "))}
        if row["authority"] == "agent":
            expect(public and public <= tools, f"{row['id']} advertises an absent native tool")
        if row["authority"] == "paired":
            expect(public and public <= paired, f"{row['id']} advertises an absent paired tool")
        expect(public <= tools | paired, f"Unknown API in {row['id']}")
        if "workspace_profile" in public:
            expect(row["authority"] == "paired", "Project guidance is paired only")
    # New tools need an explicit decision about agent authority even if already present on the host.
    expect(authority.get("workspace-manifest")=="human","Keep manifests owner-reviewed")
    permitted = {"deskvm_capabilities", "workspace_manifest", "run_in_vm", "acquire_workspace", "workspace_status",
                 "execute_in_workspace", "workspace_command_output", "cancel_workspace_command",
                 "read_workspace_file", "write_workspace_file", "ask_workspace_human", "workspace_decision",
                 "workspace_activity_link", "observe_workspace_window", "click_workspace_window",
                 "key_workspace_window", "report_workspace_task", "park_workspace", "resume_workspace",
                 "cancel_workspace_resume", "release_workspace",
                 # Policy requests: the agent asks with a reason; only the owner answers (docs/INTEGRATION-POLICY.md).
                 "vm_policy", "request_policy_change", "policy_request_status"}
    expect(permitted == tools, f"Review changes to agent permissions {sorted(permitted ^ tools)}")
    expect(read(skill) == read(plugin + skill), "Sync both skill copies")
    for token in ("development", "request_workspace_resource", "fetch_workspace_resource", "/deskvm/v1/"):
        expect(token in read(skill), f"Skill needs development guidance for {token}")
    for filename in ("codex/hooks.json", "hooks/register.js"):
        expect("acquire_workspace" in read(plugin + filename), f"Missing development notice in {filename}")
    for token in ("workspace_manifest","deskvm_capabilities", "acquire_workspace", "ask_workspace_human", "workspace_decision",
                  "report_workspace_task", "web_project", "workspace_profile"):
        expect(token in read(skill), f"Skill needs {token}")
    a, b = [json.loads(read(plugin + "." + host + "-plugin/plugin.json")) for host in ("claude", "codex")]
    expect(a["version"] == b["version"], "Plugin versions differ")
    config = json.loads(read(plugin + ".mcp.json"))["mcpServers"]
    expect(set(config) == {"deskvm"} and config["deskvm"] == {
        "command":"/Applications/deskvm.app/Contents/MacOS/deskvm","args":["mcp"]},
        "Plugin needs the bundled server, without keys or shared chat configuration")
    expect(b.get("mcpServers") == "./.mcp.json", "Codex plugin must declare MCP")
    for filename in ("codex/hooks.json", "hooks/register.js"):
        for tool in ("workspace_profile", "ask_workspace_human", "workspace_decision", "workspace_status"):
            expect(tool in read(plugin + filename), f"Review {filename} for {tool}")
    for name in ("agent_setup", "feature_guide", "connect", "install_browser"):
        expect('"' + name + '"' in read("src/workspace_activity.rs"), f"Missing native control {name}")
    if problems:
        sys.exit("\n".join(problems))
    print(f"PASS {len(ids)} feature rows, {len(cli)} CLI commands, {len(actions)} owner actions, {len(tools)} native and {len(paired)} Python MCP tools, both plugins")


if __name__ == "__main__":
    check()
