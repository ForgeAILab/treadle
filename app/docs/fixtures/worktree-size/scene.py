"""Set up the worktree-size fixture. Settle the seeded workspaces except the
launch-selected "workspace", set a worktree_setup that writes a sparse build
file (fake_build.py), grow "workspace" the same way and land a commit from it
so it is measured again, and create two workspaces. Their sizes put free space
below twice the median. Records the daemon facts in scene.json.

Usage: scene.py /private/tmp/<fixture-root>
"""
import http.client
import json
import pathlib
import socket
import statistics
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


def wait(what, check, seconds=120):
    deadline = time.time() + seconds
    while time.time() < deadline:
        state = request("GET", "/api/state")
        if check(state):
            return state
        time.sleep(0.5)
    raise RuntimeError(f"timed out waiting for {what}")


def owners(state):
    return [t for t in state["tasks"] if not t.get("settled") and not t.get("workspace")]


# The launch selects the seeded "workspace" and opens its Report; it stays,
# grown like the new ones, and is measured again when its merge lands.
shown = "workspace"
names = ["Lease expiry", "Format names"]
state = request("GET", "/api/state")
ours = {t["title"]: t["id"] for t in owners(state) if t["title"] in names}
# The seeded queued review would hold every new launch behind it.
if any(t["id"] == "reviewing" for t in state["tasks"]):
    request("POST", "/api/tasks/reviewing/review", {"enabled": False})
# Only this scene's workspaces stay measured, so the median is theirs.
seeded = [t["id"] for t in owners(state) if t["title"] not in names and t["id"] != shown]
fixture_ids = {t["id"] for t in state["tasks"] if not t["id"].startswith("t")}
for id in seeded:
    request("POST", f"/api/tasks/{id}/settle", {"settled": True, "force": True})
state = wait("free space", lambda state: state.get("disk_free_bytes"))
free = state["disk_free_bytes"]
shown_tree = pathlib.Path(task(state, shown)["worktree"])
# A Rust worktree is about 19 GB; grow the sizes only if this volume has room
# for two of them, so free space stays below twice the median.
base = max(19_000_000_000, int(free * 0.6))
sizes = {
    "lease-expiry": int(base * 1.15),
    shown_tree.name: base,
    "format-names": int(base * 0.9),
}
sizes_file = root / "sizes.json"
sizes_file.write_text(json.dumps(sizes))
build = pathlib.Path(__file__).resolve().with_name("fake_build.py")
setup = f"/usr/bin/python3 -I {build} {sizes_file}"
request(
    "PATCH",
    "/api/config/scopes",
    {"patches": [{"path": ["worktree_setup"], "value": setup}]},
)
subprocess.run(["/usr/bin/python3", "-I", str(build), str(sizes_file)], cwd=shown_tree, check=True)
# Landing its merge measures it again ("Merge, keep workspace").
note = shown_tree / "notes" / "worktree-size.md"
if not note.exists():
    note.parent.mkdir(exist_ok=True)
    note.write_text("# Worktree size\n\nFixture change so the merge lands.\n")
    for args in (["add", "notes/worktree-size.md"], ["commit", "-m", "Add worktree size notes"]):
        subprocess.run(
            ["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", *args],
            cwd=shown_tree,
            check=True,
            capture_output=True,
        )
if not task(request("GET", "/api/state"), shown).get("merge"):
    # Its seeded step is open and review is on; finish the step, turn review off.
    request("PATCH", f"/api/tasks/{shown}/steps/1", {"status": "done", "summary": "Added notes."})
    request("POST", f"/api/tasks/{shown}/review", {"enabled": False})
    request("POST", f"/api/tasks/{shown}/merge", {"settle": False, "when_ready": False})
wait(
    "the merge to land",
    lambda state: (task(state, shown).get("merge") or {}).get("state") == "merged",
    seconds=600,
)
for name in names:
    branch = name.lower().replace(" ", "-")
    ours[name] = ours.get(name) or request(
        "POST", "/api/workspaces", {"name": name, "branch": branch, "agent": "shell"}
    )["id"]
ours["Fixture workspace"] = shown
folders = {"Lease expiry": "lease-expiry", "Format names": "format-names", "Fixture workspace": shown_tree.name}


def measured(state):
    return all(
        (task(state, id).get("worktree_bytes") or 0) >= sizes[folders[name]]
        for name, id in ours.items()
    )


state = wait("measurements after setup and landing", measured, seconds=300)
bytes_by_name = {name: task(state, id)["worktree_bytes"] for name, id in ours.items()}
all_measured = [t["worktree_bytes"] for t in state["tasks"] if t.get("worktree_bytes") is not None]
median = statistics.median(all_measured)
facts = {
    "ids": ours,
    "settled_seeded": sorted(
        t["id"] for t in state["tasks"] if t.get("settled") and t["id"] in fixture_ids
    ),
    "disk_free_bytes": state["disk_free_bytes"],
    "worktree_bytes": bytes_by_name,
    "measured_owners": len(all_measured),
    "median_bytes": median,
    "warning_due": state["disk_free_bytes"] < 2 * median,
    "worktree_setup": request("GET", "/api/config").get("worktree_setup"),
    "shown_merge": task(state, shown)["merge"]["state"],
}
assert facts["warning_due"], facts
assert sorted(all_measured) == sorted(bytes_by_name.values()), facts
out = root / "scene.json"
out.write_text(json.dumps(facts, indent=2))
print(out)
