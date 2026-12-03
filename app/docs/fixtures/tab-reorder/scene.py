"""Set up the tab-reorder fixture: three shells (Build, Tests, Logs) in Fixture
workspace, so its strip holds enough tabs to reorder. Prints the shell ids.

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
marker = json.loads((run / "treadle/.treadle/daemon.json").read_text())
sock = marker["socket"]
project = marker.get("project")


class Connection(http.client.HTTPConnection):
    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(self.timeout)
        self.sock.connect(sock)


def request(method, path, body=None):
    connection = Connection("localhost", timeout=60)
    headers = {"Content-Type": "application/json"}
    if project:
        headers["X-Treadle-Project"] = project
    connection.request(method, path, None if body is None else json.dumps(body), headers)
    response = connection.getresponse()
    data = response.read()
    if response.status >= 400:
        raise RuntimeError((method, path, response.status, data.decode()))
    return json.loads(data) if data else None


def shells(state):
    workspace = next(t for t in state["tasks"] if t["id"] == "workspace")
    return {shell["title"]: shell["id"] for shell in workspace.get("shells", [])}


existing = shells(request("GET", "/api/state"))
for title in ["Build", "Tests", "Logs"]:
    if title not in existing:
        request("POST", "/api/tasks/workspace/shells", {"title": title})
deadline = time.time() + 60
while len(shells(request("GET", "/api/state"))) < 3:
    if time.time() > deadline:
        raise SystemExit("timed out waiting for the three shells")
    time.sleep(0.5)
print(json.dumps(shells(request("GET", "/api/state"))))
