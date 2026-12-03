#!/usr/bin/env python3
"""Disable unrelated seeded reviews before starting the overlap capture fixture."""

import json
import os
from pathlib import Path
import sys


binary = os.environ["T439_REAL_BIN"]
args = sys.argv[1:]
if args and args[0] == "server" and "--repo" in args:
    project = Path(args[args.index("--repo") + 1]).resolve()
    run = Path(os.environ["TREADLE_FIXTURE_RUN"]).resolve()
    if not project.is_relative_to(run):
        raise RuntimeError("Expected the disposable fixture project")
    path = project / ".treadle/state.json"
    state = json.loads(path.read_text())
    for task in state["tasks"]:
        task["review_enabled"] = False
        task["review"] = None
    path.write_text(json.dumps(state))
os.execv(binary, [binary, *args])
