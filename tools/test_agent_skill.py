"""Exercise the installed CLI in private skill roots and, optionally, four real installer targets."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import subprocess
import tempfile


def check(binary, matrix):
    source = Path(__file__).resolve().parents[1] / "skills/deskvm/SKILL.md"
    expected = source.read_bytes()
    with tempfile.TemporaryDirectory(prefix="deskvm-skill-qa-") as scratch:
        project = Path(scratch)
        qa_home = project / "account"
        qa_home.mkdir()
        env = {**os.environ, "HOME": str(qa_home), "ZDOTDIR": str(qa_home),
               "SHELL": "/bin/zsh", "DISABLE_TELEMETRY": "1",
               "PATH": str(qa_home / ".local/bin") + os.pathsep + os.environ["PATH"]}

        def invoke(*args, success=True, overrides=None):
            result = subprocess.run([binary, *args], cwd=project,
                                    stdin=subprocess.DEVNULL, capture_output=True,
                                    env={**env, **(overrides or {})}, timeout=120)
            assert (result.returncode == 0) == success, (args, result.stderr.decode(errors="replace"))
            return result

        def command(*args, **kwargs):
            return invoke("skill", *args, **kwargs)

        assert command("show").stdout.rstrip(b"\n") == expected.rstrip(b"\n")
        with ThreadPoolExecutor(max_workers=3) as pool:
            list(pool.map(lambda _: command("install", "--dir", "custom"), range(3)))
        target = project / "custom/deskvm/SKILL.md"
        assert target.read_bytes() == expected
        assert list(target.parent.iterdir()) == [target]
        target.write_text("local instructions\n")
        command("install", "--dir", "custom", success=False)
        assert target.read_text() == "local instructions\n"
        foreign = project / "foreign"
        foreign.mkdir()
        root = project / "linked"
        root.mkdir()
        (root / "deskvm").symlink_to(foreign, target_is_directory=True)
        command("install", "--dir", "linked", success=False)
        assert list(foreign.iterdir()) == []
        command("install", "--yes", success=False)
        command("install", "--agent", "--global", success=False)
        command("install", success=False)
        print("PASS: bundled instructions, concurrent offline install, identical retry, preserved local edits and destination boundaries")

        for _ in range(2):
            invoke("install-cli", "--with-skill", "--dir", "combined")
        cli_link = qa_home / ".local/bin/deskvm"
        assert cli_link.is_symlink() and cli_link.resolve() == binary
        assert (project / "combined/deskvm/SKILL.md").read_bytes() == expected
        invoke("install-cli", "--with-skill", "--dir", "custom", success=False)
        assert target.read_text() == "local instructions\n" and cli_link.resolve() == binary
        print("PASS: combined CLI and skill installation, retry and partial failure in a private account")

        stub_bin = project / "test-bin"
        stub_bin.mkdir()
        installer = stub_bin / "npx"
        installer.write_text("""#!/usr/bin/env python3
import json, pathlib, shutil, sys
args = sys.argv[1:]
agent = args[args.index('--agent') + 1]
source = pathlib.Path(args[args.index('add') + 1])
destination = pathlib.Path.cwd() / 'receipts' / agent
skipped = agent == 'codex' and not pathlib.Path('retry-ready').exists()
if not skipped:
    destination.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source / 'SKILL.md', destination / 'SKILL.md')
print(json.dumps([dict(name='deskvm', scope='project', agents=[agent],
                       status='skipped' if skipped else 'installed', path=str(destination))]))
""")
        installer.chmod(0o755)
        stub_env = {"PATH": str(stub_bin) + os.pathsep + env["PATH"]}
        requested = ("install", "--agent", "claude-code", "--agent", "codex", "--yes")
        partial = command(*requested, success=False, overrides=stub_env)
        assert b"codex" in partial.stderr
        assert (project / "receipts/claude-code/SKILL.md").read_bytes() == expected
        assert not (project / "receipts/codex").exists()
        (project / "retry-ready").touch()
        command(*requested, overrides=stub_env)
        assert (project / "receipts/codex/SKILL.md").read_bytes() == expected
        print("PASS: partial harness installation is reported and a retry finishes both targets")

        if matrix:
            command("install", "--agent", "claude-code", "--agent", "codex",
                    "--agent", "cursor", "--agent", "opencode", "--yes")
            for folder in (".claude/skills", ".agents/skills"):
                path = project / folder / "deskvm/SKILL.md"
                assert path.is_file() and not path.is_symlink() and path.read_bytes() == expected
            print("PASS: real four-target skills CLI install from the app bundle into an isolated project")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--matrix", action="store_true", help="Run the pinned Vercel installer via npx")
    options = parser.parse_args()
    check(options.binary.resolve(strict=True), options.matrix)
