#!/usr/bin/env python3
"""TREADLE_BIN wrapper for a disposable Specs activity capture."""
import json
import os
from pathlib import Path
import subprocess
import sys
import time

CLI = Path(__file__).resolve().parents[3] / "target/debug/treadle"


def dispatch(project):
    environment = dict(os.environ)
    for key in ("TREADLE_SOCKET", "TREADLE_URL", "TREADLE_TASK"):
        environment.pop(key, None)
    with (project.parent / "activity-dispatch.log").open("w") as log:
        for _ in range(200):
            if (project / ".treadle/daemon.json").exists():
                break
            time.sleep(0.1)
        for task in ("workspace", "request", "reviewing"):
            subprocess.run([CLI, "dispatch", task, "--agent", "codex"],
                           cwd=project, env=environment, stdout=log, stderr=log,
                           check=True)


def seed(project):
    assert project.parent.name.startswith("treadle-fixture-")
    specs = project / "specs"
    for file, identifier, title, parent in (
        ("app", "fixture-app", "Core", "fixture-goal"),
        ("board", "fixture-board", "Board", "fixture-app"),
        ("cli", "fixture-cli", "CLI", "fixture-app"),
        ("terminal", "fixture-terminal", "Terminals", "fixture-app"),
    ):
        kind = "module-design" if file == "app" else "submodule-design"
        (specs / (file + ".md")).write_text(
            f"---\nid: {identifier}\ntype: {kind}\ntitle: {title}\n"
            f"parent: {parent}\nstatus: draft\n---\nDisposable activity fixture.\n")
    state_file = project / ".treadle/state.json"
    state = json.loads(state_file.read_text())
    state["tasks"] = [task for task in state["tasks"]
                      if task["id"] in ("workspace", "request", "reviewing", "report")]
    for task in state["tasks"]:
        if task["id"] == "report":
            continue
        task["module"] = "fixture-cli" if task["id"] == "reviewing" else "fixture-board"
        task["label"] = {"workspace": "Collision radar", "request": "Confirm release",
                         "reviewing": "Verify commands"}[task["id"]]
        task["title"] = task["label"]
        task["review_enabled"] = False
        task["review"] = None
        task["plan"] = {"required": False, "state": "approved"}
        task["steps"] = [{"id": "1", "title": "Check fixture state", "status": "pending"},
                         {"id": "2", "title": "Verify result", "status": "pending"}]
    state_file.write_text(json.dumps(state))
    stub = project.parent / "activity-agent"
    stub.write_text("""#!/bin/sh
if [ "$1" = --version ]; then printf '1.0.0\\n'; exit 0; fi
trap 'exit 0' TERM INT
stty -echo
case "$PWD" in
  *fixture-request)
    printf 'Would you like to run the following command?\\n$ make release\\n\\n› 1. Yes, proceed (y)\\n  2. No, and tell Codex what to do differently (esc)\\n'
    while IFS= read -r line; do :; done ;;
  *)
    while :; do printf '\\rWorking (esc to interrupt)'; sleep 1; done ;;
esac
""")
    stub.chmod(0o755)
    config_file = project / ".treadle/config.json"
    config = json.loads(config_file.read_text())
    config["agents"] = {"codex": {"command": str(stub), "session": {
        "strategy": "assigned", "id": "uuid", "launch": ["--fixture-session", "{id}"],
        "resume": ["--fixture-resume", "{id}"], "scanner": None}}}
    config_file.write_text(json.dumps(config))


if sys.argv[1:2] == ["--dispatch"]:
    dispatch(Path(sys.argv[2]))
else:
    if "--repo" in sys.argv:
        project = Path(sys.argv[sys.argv.index("--repo") + 1]).resolve()
        seed(project)
        subprocess.Popen([sys.executable, __file__, "--dispatch", str(project)])
    os.execv(CLI, [str(CLI), *sys.argv[1:]])
