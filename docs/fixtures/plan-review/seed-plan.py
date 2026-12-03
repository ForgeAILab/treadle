#!/usr/bin/env python3
"""Seed Plan controls in the disposable --fixture project, then forward the CLI."""
import json
import os
from pathlib import Path
import sys

binary = Path(__file__).resolve().parents[3] / "target/debug/treadle"
args = sys.argv[1:]
if args and args[0] == "server" and "--repo" in args:
    repo = Path(args[args.index("--repo") + 1]).resolve()
    assert any(repo.is_relative_to(root) for root in [Path("/private/tmp"), Path("/Volumes/Data/tmp")])
    state_file = repo / ".treadle/state.json"
    state = json.loads(state_file.read_text())
    proposal = next(task for task in state["tasks"] if task["id"] == "request")
    assert proposal["title"] == "Fix flaky login test"
    # Submit through the daemon after startup to isolate Plan rendering from startup.
    proposal["plan"]["state"] = "planning"
    proposal["owns"] = ["tests/login.test.ts"]
    proposal["shares"] = ["specs/app.md"]
    peer = next(task for task in state["tasks"] if task["id"] == "workspace")
    peer["title"] = "Session response handling"
    peer["owns"] = ["tests/login.test.ts"] if os.environ.get("T343_SHARED") == "1" else ["src/session.ts"]
    peer["dispatched_at"] = proposal["created_at"] - 1000
    peer["steps"][0]["status"] = "in_progress"
    for task in [proposal, peer]:
        for name in task["owns"]:
            path = Path(task["worktree"]) / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("// Disposable Plan-page fixture scope.\n")
    state_file.write_text(json.dumps(state))
    config_file = repo / ".treadle/config.json"
    config = json.loads(config_file.read_text())
    config["requests"] = {"approve_plan": True}
    config["profiles"]["shared"]["approve_plan"] = "off"
    stub = repo.parent / "bin/codex"
    stub.parent.mkdir(parents=True, exist_ok=True)
    stub.write_text("""#!/bin/sh
if [ "$1" = "--version" ]; then printf 'codex-cli fixture\\n'; exit 0; fi
trap 'exit 0' TERM INT
printf 'Working (esc to interrupt)\\n'
while :; do sleep 1; printf '\\rWorking (esc to interrupt)'; done
""")
    stub.chmod(0o755)
    config.setdefault("agents", {})["codex"] = {
        "command": str(stub),
        "session": {
            "strategy": "assigned", "id": "uuid",
            "launch": ["--fixture-session", "{id}"],
            "resume": ["--fixture-resume", "{id}"],
            "scanner": None, "command": [], "pattern": None,
        },
    }
    config_file.write_text(json.dumps(config))
os.execv(binary, [str(binary), *args])
