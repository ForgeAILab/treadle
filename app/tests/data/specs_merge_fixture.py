#!/usr/bin/env python3
"""Disposable captures; TREADLE_FIXTURE_MERGE=1 keeps the report task live."""
import json
import os
from pathlib import Path
import sys

CLI = Path(__file__).resolve().parents[3] / "target/release/treadle"


def seed(project):
    assert project.parent.name.startswith("treadle-fixture-")
    state_file = project / ".treadle/state.json"
    state = json.loads(state_file.read_text())
    state["tasks"] = [task for task in state["tasks"]
                      if task["id"] in ("workspace", "request", "done", "report")]
    for task in state["tasks"]:
        if task["id"] == "done":
            task["title"] = "Review pending fixture"
            task["review_enabled"] = False
            task["review"] = None
        if task["id"] == "report" and os.environ.get("TREADLE_FIXTURE_MERGE") == "1":
            task["settled"] = False
            task["settled_at"] = None
            task["steps"][0]["status"] = "pending"
            task["review"] = {"reviewer": "closed-reviewer", "state": "passed",
                              "at_steps": 1, "requested_at": task["created_at"],
                              "summary": "Previous fixture review"}
    state_file.write_text(json.dumps(state))
    config_file = project / ".treadle/config.json"
    config = json.loads(config_file.read_text())
    config["review"]["human"] = "instead_of_agent"
    config_file.write_text(json.dumps(config))


if "--repo" in sys.argv:
    seed(Path(sys.argv[sys.argv.index("--repo") + 1]).resolve())
os.execv(CLI, [str(CLI), *sys.argv[1:]])
