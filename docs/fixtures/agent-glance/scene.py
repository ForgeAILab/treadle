"""Set up the agent-glance fixture: three `workspace new` workspaces, each
with the stand-in claude, one working, one asking a question and one
hibernated. Verifies the daemon facts and writes them to scene.json.

Usage: scene.py /private/tmp/<fixture-root>
"""
import http.client
import json
import pathlib
import socket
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


def request(method, path, body=None, timeout=30):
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


def wait(what, check, seconds=30):
    deadline = time.time() + seconds
    while time.time() < deadline:
        state = request("GET", "/api/state")
        if check(state):
            return state
        time.sleep(0.25)
    raise RuntimeError(f"timed out waiting for {what}")


home = run / "home"
# The seeded queued review would hold every new launch behind it.
request("POST", "/api/tasks/reviewing/review", {"enabled": False})
existing = {t["title"]: t["id"] for t in request("GET", "/api/state")["tasks"]}
ids = {}
for mode, name in [("working", "Lease fix"), ("question", "Migration"), ("idle", "Retry docs")]:
    if name in existing:
        ids[mode] = existing[name]
    else:
        ids[mode] = request("POST", "/api/workspaces", {"name": name, "agent": "claude"})["id"]
    # The stand-in claude waits for its mode, keyed by its task id.
    (home / "glance-modes.json").write_text(
        json.dumps({id: mode for mode, id in ids.items()})
    )

state = wait(
    "titled agents",
    lambda state: all(task(state, id).get("chat_title") for id in ids.values()),
)
wait("working, waiting and idle", lambda state: [
    task(state, ids["working"])["status"],
    task(state, ids["question"])["status"],
    task(state, ids["idle"])["status"],
] == ["working", "waiting", "idle"])
request("POST", f"/api/tasks/{ids['idle']}/hibernate")
state = wait("hibernation", lambda state: task(state, ids["idle"])["status"] == "hibernated")
facts = {"ids": ids, "agents": {}}
for mode, id in ids.items():
    view = task(state, id)
    glance = request("GET", f"/api/tasks/{id}/glance")
    started = time.perf_counter()
    request("GET", f"/api/tasks/{id}/glance")
    facts["agents"][mode] = {
        "status": view["status"],
        "chat_title": view.get("chat_title"),
        "need_id": view.get("need_id"),
        "glance": glance,
        "cached_glance_ms": round((time.perf_counter() - started) * 1000, 2),
        "state_has_words": glance["text"] in json.dumps(state) if glance["source"] != "snapshot" else None,
    }
terminals = request("GET", "/api/terminals")
facts["terminals"] = {t["id"]: t.get("chat_title") for t in terminals if t["id"] in ids.values()}
assert facts["agents"]["working"]["glance"]["source"] == "claude_transcript", facts
assert facts["agents"]["question"]["need_id"], facts
assert facts["agents"]["idle"]["glance"]["source"] == "snapshot", facts
assert not any(agent["state_has_words"] for agent in facts["agents"].values()), facts
out = root / "scene.json"
out.write_text(json.dumps(facts, indent=2))
print(out)
