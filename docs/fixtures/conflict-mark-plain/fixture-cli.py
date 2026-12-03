#!/usr/bin/env python3
import json
import os
from pathlib import Path
import sys

args = sys.argv[1:]
run = os.environ.get("TREADLE_FIXTURE_RUN")
if run and args and args[0] == "server" and "--repo" in args:
    repo = Path(args[args.index("--repo") + 1]).resolve()
    if repo.parent == Path(run).resolve():
        state_path = repo / ".treadle/state.json"
        state = json.loads(state_path.read_text())
        state["tasks"] = [
            task for task in state["tasks"]
            if task["id"] in ("workspace", "t247", "t248")
        ]
        state_path.write_text(json.dumps(state))
        config_path = repo / ".treadle/config.json"
        config = json.loads(config_path.read_text())
        config.setdefault("collisions", {})["mode"] = "show"
        config_path.write_text(json.dumps(config))
        if os.environ.get("TREADLE_FIXTURE_OVERLAP_PEERS") != "1":
            for file in ("src/app/views.rs", "src/daemon/views.rs"):
                peer = repo / ".treadle/worktrees/fixture-t248" / file
                peer.write_text(peer.read_text().replace("let value = 1;", "let value = 4;"))

binary = Path(__file__).resolve().parents[3] / "target/debug/treadle"
os.execv(binary, [str(binary), *args])
