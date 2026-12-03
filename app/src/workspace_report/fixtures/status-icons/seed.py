#!/usr/bin/env python3
"""Seed disposable Report states and hold a real merge queue for capture."""

import json
import copy
import http.client
import os
from pathlib import Path
import socket
import subprocess
import sys
import time


binary = os.environ["T367_REAL_BIN"]
args = sys.argv[1:]


def git(directory, *args):
    return subprocess.check_output(
        ["git", "-c", "user.name=Treadle fixture", "-c", "user.email=fixture@example.invalid", *args],
        cwd=directory, text=True,
    ).strip()


def request(project, method, route, body=None):
    info = json.loads((project / ".treadle/daemon.json").read_text())
    connection = http.client.HTTPConnection("localhost", timeout=5)
    connection.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    connection.sock.connect(info["socket"])
    connection.request(
        method, route, json.dumps(body) if body else None,
        {"Content-Type": "application/json", "X-Treadle-Project": info["project"]},
    )
    response = connection.getresponse()
    result = response.read().decode()
    connection.close()
    if response.status != 200:
        raise RuntimeError(result)
    return json.loads(result)


def wait_for(project, task, key):
    for _ in range(200):
        try:
            state = request(project, "GET", "/api/state")
            own = next(item for item in state["tasks"] if item["id"] == task)
            if own["workspace_status"]["key"] == key:
                return state
        except (OSError, ValueError):
            pass
        time.sleep(0.1)
    raise RuntimeError(f"Fixture {task} did not become {key}")


def enqueue(project):
    wait_for(project, "queue-head", "ready")
    request(project, "POST", "/api/merges", {"tasks": ["queue-head"], "when_ready": False})
    wait_for(project, "queue-head", "merging")
    request(project, "POST", "/api/merges", {"tasks": ["held"], "when_ready": False})
    state = wait_for(project, "held", "merge_queued")
    (project / ".treadle/status-icons-state.json").write_text(json.dumps(state))


if args and args[0] == "server" and "--repo" in args:
    project = Path(args[args.index("--repo") + 1])
    path = project / ".treadle/state.json"
    state = json.loads(path.read_text())
    now = int(time.time() * 1000)
    modes = {"report": "conflicts", "workspace": "needs-you", "held": "queued", "done": "merged"}
    plan = next((task["plan"] for task in state["tasks"] if task["id"] == "request"), {
        "required": True, "state": "pending", "documents": ["docs/research/login-plan.md"],
    })
    prototype = next(task for task in state["tasks"] if task["id"] == "workspace")
    for task_id in modes:
        if not any(task["id"] == task_id for task in state["tasks"]):
            task = copy.deepcopy(prototype)
            task.update(
                id=task_id,
                branch=f"treadle/fixture-{task_id}",
                worktree=str(project / f".treadle/worktrees/fixture-{task_id}"),
            )
            state["tasks"].append(task)
    for task in state["tasks"]:
        if task["id"] not in modes:
            continue
        mode = modes[task["id"]]
        tree = Path(task["worktree"])
        tip = git(tree, "rev-parse", "HEAD")
        task.update(
            title=f"Report status icon fixture: {mode}",
            settled=False,
            settled_at=None,
            manual=True,
            review_enabled=False,
            review=None,
            agent="codex",
            profile="codex",
            created_at=now - 120000,
            dispatched_at=now - 60000,
            steps=[{"id": "1", "title": "Inspect the Report status chip", "status": "done"}],
            merge=None,
        )
        if mode == "needs-you":
            task["plan"] = plan
        elif mode != "queued":
            task["merge"] = {
                "state": mode,
                "stage": "complete",
                "commit": tip if mode == "merged" else None,
                "error": "Fixture merge conflict" if mode == "conflicts" else None,
                "resolver_retry_at": now + 86400000,
            }
    state["tasks"] = [task for task in state["tasks"] if task["id"] in modes]
    queued = next(task for task in state["tasks"] if task["id"] == "held")
    tree = Path(queued["worktree"])
    git(tree, "reset", "--hard", "main")
    (tree / "queued-fixture.txt").write_text("Queued Report status fixture\n")
    git(tree, "add", "queued-fixture.txt")
    git(tree, "commit", "-m", "Add queued status fixture")
    head = copy.deepcopy(queued)
    head_tree = project / ".treadle/worktrees/status-queue-head"
    head.update(id="queue-head", title="Fixture queue head", branch="treadle/status-queue-head", worktree=str(head_tree))
    git(project, "worktree", "add", "-b", head["branch"], str(head_tree), "main")
    (head_tree / "queue-head.txt").write_text("Keep the fixture queue open for inspection\n")
    git(head_tree, "add", "queue-head.txt")
    git(head_tree, "commit", "-m", "Add fixture queue head")
    state["tasks"].append(head)
    path.write_text(json.dumps(state))
    config_path = project / ".treadle/config.json"
    config = json.loads(config_path.read_text())
    config.setdefault("profiles", {}).setdefault("shared", {})["agent"] = "codex"
    config["merge"]["check"] = [{"paths": ["queue-head.txt"], "run": "sleep 600"}]
    config_path.write_text(json.dumps(config))
    if os.fork() == 0:
        try:
            enqueue(project)
        except Exception as error:
            (project / ".treadle/status-icons-queue-error.txt").write_text(str(error))
            os._exit(1)
        os._exit(0)
os.execv(binary, [binary, *args])
