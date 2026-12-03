"""Worktree setup for the worktree-size fixture: stands in for a build by
writing one sparse file under the worktree's ignored target/ folder. File
lengths count it in full, but it allocates no disk blocks.

Usage (as worktree_setup, run in the new worktree): fake_build.py sizes.json
"""
import json
import pathlib
import subprocess
import sys

worktree = pathlib.Path.cwd()
size = json.loads(pathlib.Path(sys.argv[1]).read_text())[worktree.name]
exclude = pathlib.Path(
    subprocess.run(
        ["git", "rev-parse", "--path-format=absolute", "--git-path", "info/exclude"],
        check=True,
        capture_output=True,
        text=True,
    ).stdout.strip()
)
exclude.parent.mkdir(parents=True, exist_ok=True)
lines = exclude.read_text().splitlines() if exclude.exists() else []
if "target/" not in lines:
    exclude.write_text("\n".join([*lines, "target/"]) + "\n")
output = worktree / "target" / "debug" / "deps"
output.mkdir(parents=True, exist_ok=True)
with open(output / "fixture-build.rlib", "wb") as build:
    build.truncate(size)
