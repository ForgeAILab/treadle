"""Set up the merged-last fixture: four `workspace new` workspaces, each with
one commit, merged with "Merge, keep workspace". Lease expiry then gets the
stand-in claude from docs/fixtures/agent-glance in working mode, so Settle
merged must skip it. Records the daemon facts in scene.json.

Usage: scene.py /private/tmp/<fixture-root>
"""
import http.client
import json
import pathlib
import socket
import subprocess
import sys
import time

if len(sys.argv) != 2:
    raise SystemExit("Usage: scene.py /private/tmp/<fixture-root>")
root = pathlib.Path(sys.argv[1]).resolve()
if not root.is_relative_to(pathlib.Path("/tmp").resolve()):
    raise SystemExit("The fixture root must be below /private/tmp")
run = max(root.glob("treadle-fixture-*"), key=lambda path: path.stat().st_mtime_ns)
repo = run / "treadle"
marker = json.loads((repo / ".treadle/daemon.json").read_text())
sock = marker["socket"]
project = marker.get("project")


class Connection(http.client.HTTPConnection):
    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(self.timeout)
        self.sock.connect(sock)


def request(method, path, body=None, timeout=60):
    connection = Connection("localhost", timeout=timeout)
    headers = {"Content-Type": "application/json"}
    if project:
        headers["X-Treadle-Project"] = project
    connection.request(method, path, None if body is None else json.dumps(body), headers)
    response = connection.getresponse()
    data = response.read()
    if response.status >= 400:
        raise RuntimeError((method, path, response.status, data.decode()))
    return json.loads(data) if data else None


def task(state, id):
    return next(t for t in state["tasks"] if t["id"] == id)


def wait(what, check, seconds=60):
    deadline = time.time() + seconds
    while time.time() < deadline:
        state = request("GET", "/api/state")
        if check(state):
            return state
        time.sleep(0.5)
    raise RuntimeError(f"timed out waiting for {what}")


def merged(view):
    status = view["workspace_status"]
    return status.get("gate") == "merged" or status.get("merge", {}).get("key") == "merged"


def git(cwd, *args):
    subprocess.run(
        ["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", *args],
        cwd=cwd,
        check=True,
        capture_output=True,
    )


home = run / "home"
# The seeded queued review would hold every new launch and merge behind it.
request("POST", "/api/tasks/reviewing/review", {"enabled": False})
existing = {t["title"]: t["id"] for t in request("GET", "/api/state")["tasks"]}
names = ["Format names", "Retry docs", "Tooltips", "Lease expiry"]
ids = {}
for name in names:
    branch = name.lower().replace(" ", "-")
    ids[name] = existing.get(name) or request(
        "POST", "/api/workspaces", {"name": name, "branch": branch, "agent": "shell"}
    )["id"]
state = wait(
    "worktrees",
    lambda state: all(task(state, id).get("worktree") for id in ids.values()),
)
for name, id in ids.items():
    view = task(state, id)
    if merged(view):
        continue
    worktree = pathlib.Path(view["worktree"])
    note = worktree / "notes" / f"{id}.md"
    if not note.exists():
        note.parent.mkdir(exist_ok=True)
        note.write_text(f"# {name}\n\nFixture change for the merged-last captures.\n")
        git(worktree, "add", str(note.relative_to(worktree)))
        git(worktree, "commit", "-m", f"Add {name} notes")
    # A fresh shell reports working for a moment, and merge refuses working workspaces.
    deadline = time.time() + 300
    while not (view.get("merge") or {}).get("queued") and not merged(view):
        try:
            request("POST", f"/api/tasks/{id}/merge", {"settle": False, "when_ready": False})
            break
        except RuntimeError as error:
            if "is working" not in str(error) or time.time() > deadline:
                raise
            time.sleep(1)
            view = task(request("GET", "/api/state"), id)
state = wait(
    "four kept merges",
    lambda state: all(merged(task(state, id)) for id in ids.values()),
    seconds=1800,
)
# A working agent in one merged workspace; Settle merged must skip it.
busy = ids["Lease expiry"]
agents = [t for t in state["tasks"] if t.get("workspace") == busy and t.get("agent") == "claude"]
agent = agents[0]["id"] if agents else request(
    "POST", f"/api/tasks/{busy}/agents", {"agent": "claude"}
)["id"]
(home / "glance-modes.json").write_text(json.dumps({agent: "working"}))
state = wait("the working agent", lambda state: task(state, agent)["status"] == "working")
# Live work created after the merges comes later in daemon order but sorts above them.
late = existing.get("Late work") or request(
    "POST", "/api/workspaces", {"name": "Late work", "branch": "late-work", "agent": "shell"}
)["id"]
state = wait("the late workspace", lambda state: task(state, late).get("worktree"))
order = [t["id"] for t in state["tasks"] if not t.get("workspace") and not t.get("settled")]
assert order.index(late) > max(order.index(id) for id in ids.values()), order
facts = {
    "ids": ids,
    "late_live_workspace": late,
    "daemon_order": order,
    "working_agent": agent,
    "workspaces": {
        name: {
            "gate": task(state, id)["workspace_status"].get("gate"),
            "merge": task(state, id)["workspace_status"].get("merge", {}).get("key"),
            "settled": task(state, id).get("settled", False),
        }
        for name, id in ids.items()
    },
    "agent_status": task(state, agent)["status"],
    "config_settle_cleanup": request("GET", "/api/config").get("settle_cleanup"),
}
assert all(view["gate"] == "merged" and not view["settled"] for view in facts["workspaces"].values()), facts
out = root / "scene.json"
out.write_text(json.dumps(facts, indent=2))
print(out)
