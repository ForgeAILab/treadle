"""Old daemon fixture. It persists its session only after receiving SIGTERM."""

import fcntl
import json
import os
from pathlib import Path
import signal
import sys
import time
import socket
from http.server import BaseHTTPRequestHandler, HTTPServer

repo, build, status, delay = sys.argv[1:]
repo = Path(repo).resolve()
dot = repo / ".treadle"
dot.mkdir(exist_ok=True)
lock = (dot / "daemon.lock").open("w")
fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
task = dict(id="t1", title="Saved agent", module="", prompt="", steps=[],
            agent="codex", session=dict(agent="codex", id="saved-session"),
            status=status, has_terminal=True, worktree=str(repo),
            created_at=1, dispatched_at=1, running=True, manual=True)
state = dict(repo=str(repo), name="Fixture", progress=dict(done=0, total=0),
             modules=[], tasks=[task], root=dict(id="root", status="exited",
                                               title="Root", has_terminal=False))
if build != "missing":
    state["build_id"] = build


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        value = state
        if self.path == "/api/projects":
            value = dict(build_id=build, busy_agents=int(status != "idle"), projects=[])
        body = json.dumps(value).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


class UnixHTTPServer(HTTPServer):
    address_family = socket.AF_UNIX

    def server_bind(self):
        self.socket.bind(self.server_address)
        self.server_name = "localhost"
        self.server_port = 0

sock = f"/tmp/tr-store-{os.getpid()}.sock"
server = UnixHTTPServer(sock, Handler)
os.chmod(sock, 0o600)
marker = dict(pid=os.getpid(), socket=sock)
if build != "missing":
    marker["build_id"] = build


def stop(*args):
    (dot / "sigterm").write_text("received")
    time.sleep(float(delay))
    task.update(running=False, hibernated=True)
    (dot / "state.json").write_text(json.dumps(dict(tasks=[task], next_task=2)))
    (dot / "finished-snapshot").write_text("saved")
    os.unlink(sock)
    sys.exit(0)


signal.signal(signal.SIGTERM, stop)
(dot / "daemon.json").write_text(json.dumps(marker))
server.serve_forever()
