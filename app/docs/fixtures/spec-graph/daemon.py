#!/usr/bin/env python3
"""Seed spec inputs only in the native app's disposable fixture project."""
import json
import os
from pathlib import Path
import sys

CLI = Path(__file__).resolve().parents[4] / "target/debug/treadle"


def seed(project):
    assert project.parent.name.startswith("treadle-fixture-")
    path = project / ".treadle/state.json"
    state = json.loads(path.read_text())
    template = next(task for task in state["tasks"] if task["id"] == "workspace")
    tasks = []
    for identifier, title, inputs, approval, settled in (
        ("contracts", "Contracts", [], "active", True),
        ("core-inputs", "Core inputs", ["contracts"], "draft", False),
        ("specs-graph", "Specs graph", ["core-inputs"], "active", False),
        ("old-renderer", "Old renderer", [], "active", True),
        ("publish-graph", "Publish graph", ["old-renderer"], "active", False),
        ("keyboard-polish", "Keyboard polish", ["specs-graph", "contracts"], "draft", False),
        ("tree-only", "Tree only", [], "draft", False),
    ):
        relative = Path(".treadle/tasks") / ("settled" if settled else "") / f"{identifier}.md"
        file = project / relative
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(
            f"---\nid: {identifier}\ntype: task-spec\ntitle: {title}\n"
            f"parent: fixture-app\nstatus: {approval}\nprofile: codex\n"
            f"after: {json.dumps(inputs)}\n---\n"
            "## Request\n\nDisposable native Specs graph fixture.\n\n"
            "## Acceptance\n\n- AC1: Keep input state visible.\n\n"
            "## Steps\n\n1. Implement\n2. Verify\n"
        )
        task = dict(template)
        task.update(
            id="request" if identifier == "specs-graph" else identifier,
            title=title, label=title, branch=None, worktree=None,
            spec=str(relative), spec_file=str(relative), settled=settled,
            settled_at=1700000060000 if settled else None,
            dispatched_at=1700000001000 if settled else None,
            exit_code=0 if settled else None,
            spec_inputs={"id": identifier, "after": inputs, "approved": approval == "active"},
            steps=[{"id": str(index + 1), "title": title, "status": "done" if settled else "pending"}
                   for index, title in enumerate(("Implement", "Verify"))],
        )
        if identifier == "contracts":
            task["merge"] = {"state": "merged"}
        tasks.append(task)
    state["tasks"] = tasks
    path.write_text(json.dumps(state))
    stub = project.parent / "spec-graph-agent"
    stub.write_text("""#!/bin/sh
if [ "$1" = --version ]; then printf '1.0.0\\n'; exit 0; fi
trap 'exit 0' TERM INT
printf 'Working (esc to interrupt)\\n'
while IFS= read -r line; do :; done
""")
    stub.chmod(0o755)
    path = project / ".treadle/config.json"
    config = json.loads(path.read_text())
    config["agents"] = {"codex": {"command": str(stub), "session": {
        "strategy": "assigned", "id": "uuid", "launch": ["--fixture-session", "{id}"],
        "resume": ["--fixture-resume", "{id}"], "scanner": None}}}
    path.write_text(json.dumps(config))


if "--repo" in sys.argv:
    seed(Path(sys.argv[sys.argv.index("--repo") + 1]).resolve())
os.execv(CLI, [str(CLI), *sys.argv[1:]])
