"""Real binary upgrade scenarios. Every server, host and child belongs to a temporary home."""
import argparse
import fcntl
import base64
import http.client
import hashlib
import json
import os
from pathlib import Path
import signal
import secrets
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from pty_host_agent import process_start
from v1_peer import Peer


def until(check, seconds=30, label="condition"):
    deadline = time.monotonic() + seconds
    last = None
    while time.monotonic() < deadline:
        last = check()
        if last:
            return last
        time.sleep(.02)
    raise AssertionError(f"timed out: {label}; last={last}")


def read_json(path):
    return json.loads(path.read_text())


def journal(path):
    return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []


def same_process(pid, start):
    try:
        return process_start(pid) == start
    except (AssertionError, ProcessLookupError, FileNotFoundError):
        return False


class HTTP(http.client.HTTPConnection):
    def __init__(self, path):
        super().__init__("localhost", timeout=20)
        self.path = path

    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(self.timeout)
        self.sock.connect(str(self.path))


class WebSocket:
    def __init__(self, path, route, project=None):
        self.socket = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.socket.settimeout(10)
        self.socket.connect(str(path))
        key = base64.b64encode(secrets.token_bytes(16)).decode()
        headers = f"GET {route} HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n"
        if project:
            headers += f"X-Treadle-Project: {project}\r\n"
        self.socket.sendall((headers + "\r\n").encode())
        response = bytearray()
        while not response.endswith(b"\r\n\r\n"):
            response.extend(self.exact(1))
            assert len(response) < 16384
        assert response.startswith(b"HTTP/1.1 101"), response
        expected = base64.b64encode(hashlib.sha1((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()).digest())
        assert expected.lower() in bytes(response).lower()

    def exact(self, length):
        data = bytearray()
        while len(data) < length:
            part = self.socket.recv(length - len(data))
            if not part:
                raise EOFError("websocket disconnected")
            data.extend(part)
        return bytes(data)

    @staticmethod
    def packet(data, opcode=1):
        if isinstance(data, str):
            data = data.encode()
        mask = secrets.token_bytes(4)
        size = len(data)
        prefix = bytes([0x80 | opcode, 0x80 | (size if size < 126 else 126)])
        if size >= 126:
            prefix += struct.pack(">H", size)
        return prefix + mask + bytes(value ^ mask[n % 4] for n, value in enumerate(data))

    def send(self, data, opcode=1):
        self.socket.sendall(self.packet(data, opcode))

    def receive(self):
        flags, size = self.exact(2)
        assert flags & 0x80 and not size & 0x80
        size &= 127
        if size == 126:
            size, = struct.unpack(">H", self.exact(2))
        elif size == 127:
            size, = struct.unpack(">Q", self.exact(8))
        assert size <= 128 * 1024 * 1024
        return flags & 15, self.exact(size)

    def close(self):
        try:
            self.send(struct.pack(">H", 1000), opcode=8)
        except OSError:
            pass
        self.socket.close()


class AppLease:
    def __init__(self, path):
        self.websocket = WebSocket(path, "/api/lease")
        assert b"lease" in self.websocket.receive()[1]
        self.stopping = threading.Event()
        self.changed = threading.Condition()
        self.heartbeats = 0
        self.error = None
        self.closed = False
        self.thread = threading.Thread(target=self.heartbeat, name="fixture-app-lease", daemon=True)
        self.thread.start()

    def heartbeat(self):
        try:
            while not self.stopping.is_set():
                self.websocket.send(json.dumps({"heartbeat": True}))
                with self.changed:
                    self.heartbeats += 1
                    self.changed.notify_all()
                if self.stopping.wait(2):
                    return
        except OSError as error:
            with self.changed:
                self.error = error
                self.changed.notify_all()

    def healthy(self):
        assert self.error is None, f"fixture app lease heartbeat failed: {self.error}"

    def wait_for_heartbeats(self, count):
        with self.changed:
            assert self.changed.wait_for(lambda: self.heartbeats >= count or self.error is not None,
                                         timeout=30), "fixture app lease stopped heartbeating"
            self.healthy()
        received = 0
        while received < count:
            opcode, data = self.websocket.receive()
            assert opcode == 1, data
            message = json.loads(data)
            # Opens and closes push the project list between heartbeats.
            if set(message) == {"projects"}:
                continue
            assert message.get("heartbeat") is True, data
            received += 1

    def stop_heartbeats(self):
        self.stopping.set()
        self.thread.join(timeout=15)
        assert not self.thread.is_alive(), "fixture app lease heartbeat did not stop"

    def shutdown_now(self):
        self.stop_heartbeats()
        self.healthy()
        self.websocket.send(json.dumps({"shutdown_now": True}))

    def disconnect(self):
        self.stop_heartbeats()
        self.healthy()
        self.close()

    def close(self):
        if not self.closed:
            self.stop_heartbeats()
            self.websocket.close()
            self.closed = True


class Machine:
    def __init__(self, artifacts, build="a", hibernate="off", no_lease=True, grace=60, check_tasks=False, repos=("one", "two")):
        self.artifacts = artifacts
        self.no_lease, self.grace = no_lease, grace
        self.temp = tempfile.TemporaryDirectory(prefix="b7-", dir="/tmp")
        self.root = Path(self.temp.name)
        owner = dict(pid=os.getpid(), start=process_start(os.getpid()),
                     build_id=os.environ.get("TREADLE_TEST_BUILD_ID"))
        (self.root / ".treadle-test-owner.json").write_text(json.dumps(owner))
        if owner["build_id"]:
            registry = Path(f"/tmp/treadle-fixture-ownership-{os.geteuid()}")
            registry.mkdir(mode=0o700, exist_ok=True)
            provenance = registry / "provenance"
            provenance.mkdir(mode=0o700, exist_ok=True)
            identity = self.root.stat()
            record = dict(root=str(self.root.resolve()), device=identity.st_dev, inode=identity.st_ino,
                          owner_pid=owner["pid"], owner_start=owner["start"], build_id=owner["build_id"])
            fd = os.open(provenance / (owner["build_id"].encode().hex() + ".jsonl"),
                         os.O_WRONLY | os.O_APPEND | os.O_CREAT | os.O_NOFOLLOW, 0o600)
            with os.fdopen(fd, "a") as file:
                fcntl.flock(file, fcntl.LOCK_EX)
                file.write(json.dumps(record) + "\n")
        self.home = self.root / "home"
        self.home.mkdir(mode=0o700)
        (self.home / "config.json").write_text(json.dumps({"terminal": {"scrollback_lines": 100000}}))
        self.socket = self.home / "run/treadle.sock"
        self.servers, self.logs, self.identities, self.projects, self.commands = [], [], [], [], []
        self.script = Path(__file__).resolve().parents[1] / "pty_host_agent.py"
        for name in repos:
            repo = self.root / name
            dot = repo / ".treadle"
            dot.mkdir(parents=True)
            subprocess.run(["git", "init", "--quiet", "-b", "main", str(repo)], check=True)
            subprocess.run(["git", "config", "user.name", "Fixture"], cwd=repo, check=True)
            subprocess.run(["git", "config", "user.email", "fixture@example.invalid"], cwd=repo, check=True)
            (repo / ".git/info/exclude").write_text(".treadle/\n")
            (repo / "README").write_text("Disposable upgrade fixture\n")
            subprocess.run(["git", "add", "README"], cwd=repo, check=True)
            subprocess.run(["git", "commit", "--quiet", "-m", "Fixture"], cwd=repo, check=True)
            if check_tasks:
                # Production uses one machine pool. Existing CLI fixture mode
                # isolates each project's pool; alias only these disposable
                # tenants to the machine fixture admission directory.
                pool = self.home / "run/check-slots"
                pool.mkdir(parents=True, exist_ok=True)
                (dot / "check-slots").symlink_to(pool, target_is_directory=True)
                base = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True).strip()
                (dot / "state.json").write_text(json.dumps({"next_task": 1, "tasks": [{
                    "id": "t1", "title": "Fixture check", "module": "manual", "prompt": "", "agent": None,
                    "steps": [], "worktree": str(repo), "branch": "main", "base_branch": "main", "base_sha": base,
                    "created_at": 1, "dispatched_at": 1, "exit_code": 0}]}))
            wrapper = self.root / f"agent-{name}"
            wrapper.write_text(f'#!/bin/sh\nexec "{sys.executable}" "{self.script}" "$@"\n')
            wrapper.chmod(0o700)
            (dot / "task.json").write_text(json.dumps({"task_id": "root", "repo": str(repo)}))
            (dot / "config.json").write_text(json.dumps({"hibernate": hibernate, "review": {"enabled": False},
                "agents": {"claude": {"command": str(wrapper)}},
                "terminal": {"scrollback_lines": 100000},
                "workspaces": {"run": self.command(repo, "run")}}))
        try:
            self.start(build)
        except BaseException:
            self.close()
            raise

    def command(self, repo, kind):
        return f'exec "{sys.executable}" "{self.script}" --kind {kind} --journal "{repo}/.treadle/{kind}.jsonl"'

    def api(self, method, path, body=None, project=None, expected=200):
        connection = HTTP(self.socket)
        headers = {"Content-Type": "application/json"}
        if project:
            headers["X-Treadle-Project"] = project
        try:
            connection.request(method, path, json.dumps(body) if body is not None else None, headers)
            response = connection.getresponse()
            data = response.read()
            assert response.status == expected, (method, path, response.status, data)
            return json.loads(data) if data else None
        finally:
            connection.close()

    def environment(self):
        return {"PATH": os.environ["PATH"], "HOME": str(self.home), "TREADLE_HOME": str(self.home),
                "TREADLE_FIXTURE_RUN": "1", "TOKIO_WORKER_THREADS": "2", "TMPDIR": str(self.root)}

    def start(self, build):
        binary = self.artifacts["builds"][build]["binaries"]["treadle"]["path"]
        log = (self.root / f"server-{len(self.servers)}.log").open("wb")
        self.logs.append(log)
        flags = ["--no-lease"] if self.no_lease else []
        process = subprocess.Popen([binary, "server", "--no-root", "--no-restore", *flags,
                                    "--lease-grace", str(self.grace), "--repo", str(self.root / "one")],
                                   env=self.environment(), stdin=subprocess.DEVNULL,
                                   stdout=log, stderr=log)
        self.servers.append(process)
        def ready():
            assert process.poll() is None, (self.root / f"server-{len(self.servers)-1}.log").read_text()
            try:
                return self.api("GET", "/api/server")["pid"] == process.pid
            except (OSError, http.client.HTTPException):
                return False
        until(ready, label="server starts")
        self.build = build
        return process

    def populate(self):
        for name in ("one", "two"):
            repo = self.root / name
            project = self.api("POST", "/api/projects", {"repo": str(repo)})["id"]
            self.projects.append(project)
            self.api("POST", "/api/tasks/root/dispatch", {"agent": "claude"}, project)
            shell = self.api("POST", "/api/tasks/root/shells", {"command": self.command(repo, "shell"),
                "cols": 91, "rows": 27}, project)
            run = self.api("POST", "/api/tasks/root/run", {"cols": 91, "rows": 27}, project)
            for kind, target in (("agent", "root"), ("shell", shell["id"]), ("run", run["id"])):
                path = repo / f".treadle/{kind}.jsonl"
                until(lambda: any(e["event"] == "launch" for e in journal(path)), label=f"{name} {kind} launch")
                identity = next(e for e in journal(path) if e["event"] == "launch")
                identity.update(journal=path, project=project, target=target)
                if kind == "run":
                    identity["run_generation"] = run["run_generation"]
                self.identities.append(identity)
                until(lambda: "READY" in str(self.screen(identity)), label=f"{name} {kind} screen")
                until(lambda: path.with_suffix(".tools").joinpath("child.json").exists(), label="descendant listener")
        assert len(self.identities) == 6
        self.assert_identity()

    def screen(self, identity):
        value = self.api("GET", f'/api/terminals/{identity["target"]}/screen?lines=1000&scrollback=1000',
                         project=identity["project"])
        return screen_payload(value)

    def control(self, identity, op, **fields):
        path = identity["journal"].with_suffix(".tools") / "command.json"
        assert not path.exists()
        temporary = path.with_suffix(".tmp")
        temporary.write_text(json.dumps(dict(op=op, **fields)))
        temporary.replace(path)
        return path

    def assert_identity(self):
        for identity in self.identities:
            assert same_process(identity["pid"], identity["start"]), identity
            launches = [e for e in journal(identity["journal"]) if e["event"] == "launch"]
            assert len(launches) == identity.get("launch_count", 1), launches
            assert all(launch["session"] == identity["session"] for launch in launches), launches
            child = read_json(identity["journal"].with_suffix(".tools") / "child.json")
            assert same_process(child["pid"], child["start"]), child
            with socket.create_connection(("127.0.0.1", child["port"]), timeout=2) as listener:
                assert int(listener.recv(1024)) > 0
            if identity["port"]:
                with socket.create_connection(("127.0.0.1", identity["port"]), timeout=2) as listener:
                    assert int(listener.recv(1024)) == identity["pid"]

    def detach(self):
        prepared = self.api("POST", "/api/server/prepare-update")
        assert prepared["phase"] == "prepared", prepared
        handoff = prepared["handoff_id"]
        self.api("POST", f"/api/server/update/{handoff}/detach")
        self.servers[-1].wait(timeout=15)
        assert self.servers[-1].returncode == 0
        record = read_json(self.home / "run/last-exit.json")
        assert record["reason"] == f"update handoff {handoff}", record
        return handoff

    def attach(self, build, handoff):
        process = self.start(build)
        observed = self.api("GET", "/api/server")["update"]
        assert observed["phase"] == "attaching", observed
        assert observed["attached_hosts"] == observed["hosts"]
        assert self.api("POST", f"/api/server/update/{handoff}/ack")["phase"] == "complete"
        assert self.api("POST", f"/api/server/update/{handoff}/ack")["phase"] == "complete"
        return process

    def close(self):
        for hold in (self.home / "run/pty-hosts").glob("*/fixture-hold-idle"):
            hold.unlink(missing_ok=True)
        if sys.exc_info()[0] is not None:
            for path in self.root.glob("server-*.log"):
                print(path.name + ":\n" + path.read_text()[-12000:], file=sys.stderr)
        for process in reversed(self.servers):
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=12)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
        for process in self.commands:
            if process.poll() is None:
                process.kill()
            process.wait(timeout=10)
        host_root = self.home / "run/pty-hosts"
        for path in host_root.glob("*/host.json"):
            manifest = read_json(path)
            if same_process(manifest["pid"], manifest["process_start"]):
                os.kill(manifest["pid"], signal.SIGTERM)
        for identity in self.identities:
            if same_process(identity["pid"], identity["start"]):
                os.killpg(identity["pid"], signal.SIGKILL)
        for path in host_root.glob("*/host.json"):
            manifest = read_json(path)
            until(lambda: not same_process(manifest["pid"], manifest["process_start"]),
                  label="fixture host cleanup")
        for log in self.logs:
            log.close()
        if sys.exc_info()[0] is None:
            for path in self.root.glob("server-*.log"):
                assert "remove fixture" not in path.read_text(), "fixture server ran a global CUA sweep"
        self.temp.cleanup()

    def idle(self, identity):
        self.agent_state(identity, "Stop", "idle")
        time.sleep(1.6)

    def agent_state(self, identity, event, expected):
        repo = identity["journal"].parent.parent
        binary = self.artifacts["builds"][self.build]["binaries"]["treadle"]["path"]
        subprocess.run([binary, "hook", "claude"], cwd=repo, env=self.environment(),
                       input=json.dumps({"cwd": str(repo), "hook_event_name": event}).encode(), check=True)
        until(lambda: self.api("GET", "/api/state", project=identity["project"])["root"]["activity_status"] == expected,
              label=f"real Claude {event} hook makes agent {expected}")

    def extra_shell(self, name="new-shell"):
        repo = self.root / "one"
        path = repo / f".treadle/{name}.jsonl"
        command = f'exec "{sys.executable}" "{self.script}" --kind shell --journal "{path}"'
        shell = self.api("POST", "/api/tasks/root/shells", {"command": command}, self.projects[0])
        until(lambda: bool(journal(path)), label="new generation shell")
        identity = next(e for e in journal(path) if e["event"] == "launch")
        identity.update(journal=path, project=self.projects[0], target=shell["id"])
        self.identities.append(identity)
        until(lambda: path.with_suffix(".tools").joinpath("child.json").exists(), label="new shell descendant")
        return identity

    def orphan_timeout(self, milliseconds):
        root = self.home / "run/pty-hosts"
        root.mkdir(parents=True, exist_ok=True)
        (root / "fixture-orphan-ms").write_text(str(milliseconds))


def tenants(artifacts):
    machine = Machine(artifacts)
    try:
        machine.populate()
        manifests = [read_json(p) for p in (machine.home / "run/pty-hosts").glob("*/host.json")]
        assert len(manifests) == 1
        assert manifests[0]["compatibility"]["versions"] == [{"major": 1, "min_minor": 0, "max_minor": 0}]
        assert all(i["session"] != "shell" for i in machine.identities if i["kind"] == "agent")
        print(json.dumps(dict(case="tenants", tenants=2, terminals=6, launch_count=1,
                             server_pid=machine.servers[0].pid, host=manifests[0]["build_id"])))
    finally:
        machine.close()


def screen_payload(value):
    keys = ("lines", "cursor", "cursor_suffix_faint", "size", "bracketed_paste", "modes", "images")
    assert all(key in value for key in keys), value
    return {key: value[key] for key in keys}


def stdin_bytes(identity):
    return b"".join(base64.b64decode(e["bytes"]) for e in journal(identity["journal"]) if e["event"] == "stdin")


def accepted(identity):
    return [e["text"] for e in journal(identity["journal"]) if e["event"] == "accepted"]


def swap(artifacts):
    machine = Machine(artifacts)
    peers = []
    try:
        machine.populate()
        agents = [i for i in machine.identities if i["kind"] == "agent"]
        for identity in agents:
            machine.api("POST", "/api/terminals/root/input",
                        {"text": "HUMAN:1", "enter": True, "typed": True}, identity["project"])
            until(lambda: accepted(identity) == ["HUMAN:1"], label="first human input")
        split = agents[0]
        prefix = machine.control(split, "emit", bytes=base64.b64encode(b"\x1b[7;1HGAP \xe7\x95\x8c\x1b[5;9H\x1b[6").decode())
        until(lambda: not prefix.exists(), label="partial query emitted")
        beats = {i["pid"]: int(until(
                     lambda: (i["journal"].with_suffix(".tools") / "heartbeat").read_text(),
                     label="descendant heartbeat counter is written"))
                 for i in machine.identities}
        original = machine.servers[-1]
        handoff = machine.detach()
        for identity in machine.identities:
            until(lambda: int((identity["journal"].with_suffix(".tools") / "heartbeat").read_text() or "0") > beats[identity["pid"]],
                  label="descendant heartbeat advances without a server")
        machine.assert_identity()
        suffix = machine.control(split, "emit", bytes=base64.b64encode(b"n\x07\x1b]52;c;aGk=\x07\x1b]52;c;?\x07").decode())
        until(lambda: not suffix.exists(), label="query completed during gap")
        until(lambda: b"\x1b[5;9R" in stdin_bytes(split), label="host answers split query during server gap")
        host_directory = next((machine.home / "run/pty-hosts").glob("*/host.json")).parent
        peer = Peer(host_directory, "gap-before-b", minor=1)
        peers.append(peer)
        assert peer.welcome["negotiated"]["version"] == {"major": 1, "minor": 0}
        infos = peer.rpc({"op": "list"})["terminals"]
        cuts = {}
        for identity in machine.identities:
            info = next(i for i in infos if i["pid"] == identity["pid"])
            assert info["process_start"] == identity["start"]
            if identity["kind"] == "agent":
                assert info["conversation"]["session"] == identity["session"]
            snapshot, data = peer.snapshot(info["target"])
            assert b"\x07" not in data and b"\x1b]52" not in data
            view = peer.rpc(dict(op="read_screen", target=info["target"], lines=1000, history=1000))["view"]
            assert view["sequence"] == snapshot["checkpoint"]["cut"]
            cuts[identity["pid"]] = (info["target"], snapshot, data, screen_payload(view["screen"]))
        peer.close()
        replacement = machine.attach("b", handoff)
        assert original.pid != replacement.pid and original.returncode == 0
        assert machine.api("GET", "/api/server")["build_id"] != read_json(machine.home / "run/last-exit.json")["build_id"]
        machine.assert_identity()
        observation = machine.api("GET", "/api/server")["update"]
        projects = machine.api("GET", "/api/projects")
        assert projects["update"] == observation
        for project in machine.projects:
            state = machine.api("GET", "/api/state", project=project)
            assert state["update"] == observation
            agent = next(i for i in agents if i["project"] == project)
            assert state["root"]["session"]["id"] == agent["session"]
            run = next(i for i in machine.identities if i["project"] == project and i["kind"] == "run")
            tab = next(s for s in state["root"]["shells"] if s["id"] == run["target"])
            assert tab["run_generation"] == run["run_generation"]
        for identity in machine.identities:
            assert machine.screen(identity) == cuts[identity["pid"]][3], identity
        # Re-detach B to compare complete model exports at the same quiescent cut,
        # including hidden primary buffer, history, active buffer, cursor and modes.
        second_handoff = machine.detach()
        peer = Peer(host_directory, "gap-after-b", minor=1)
        peers.append(peer)
        for target, previous, data, _ in cuts.values():
            current, after = peer.snapshot(target)
            assert current["checkpoint"]["cut"] >= previous["checkpoint"]["cut"]
            assert after == data, "complete presentation changed across server replacement"
        peer.close()
        machine.attach("b", second_handoff)
        for identity in agents:
            machine.api("POST", "/api/terminals/root/input",
                        {"text": "HUMAN:2", "enter": True, "typed": True}, identity["project"])
            until(lambda: accepted(identity) == ["HUMAN:1", "HUMAN:2"], label="ordered human input after attach")
        time.sleep(1.7)
        for identity in agents:
            raw = stdin_bytes(identity)
            expected = b"HUMAN:1\r" + (b"\x1b[5;9R" if identity is split else b"") + b"HUMAN:2\r"
            assert raw == expected, (raw, expected)
        machine.assert_identity()
        print(json.dumps(dict(case="swap", old_server=original.pid, new_server=replacement.pid,
                             stable_terminals=6, identical_presentations=True, nonregressing_cuts=True,
                             query_replies=1)))
    finally:
        for peer in peers:
            peer.close()
        machine.close()


def input_loss(artifacts):
    results = []
    for phase in ("before", "after"):
        machine = Machine(artifacts, build="b")
        peer = None
        try:
            machine.populate()
            identity = next(i for i in machine.identities if i["kind"] == "agent")
            directory = next((machine.home / "run/pty-hosts").glob("*/host.json")).parent
            (directory / "fixture-drop-input").write_text(phase)
            error = machine.api("POST", "/api/terminals/root/input", {
                "text": "HUMAN:1", "enter": False, "keys": ["enter"], "typed": True},
                identity["project"], expected=409)
            assert "input outcome uncertain; do not retry" in str(error), error
            assert not (directory / "fixture-drop-input").exists(), "fault was not exercised"
            expected = [] if phase == "before" else ["HUMAN:1"]
            if phase == "after":
                until(lambda: accepted(identity) == expected, label="input applied before acknowledgement loss")
            time.sleep(.2)
            assert accepted(identity) == expected
            machine.servers[-1].kill()
            machine.servers[-1].wait(timeout=5)
            machine.start("b")
            machine.assert_identity()
            viewer = WebSocket(machine.socket, "/api/tasks/root/term", identity["project"])
            try:
                until(lambda: viewer.receive()[0] == 2, label="viewer checkpoint before stale replies")
                viewer.send(b"\x1b[", opcode=2)
                viewer.send(b"5;9R\x1b]52;c;c3RhbGUtY2xpcGJvYXJk\x07", opcode=2)
                time.sleep(.1)
            finally:
                viewer.close()
            time.sleep(.3)
            assert accepted(identity) == expected, "unacknowledged input was automatically retried"
            machine.api("POST", "/api/terminals/root/input", {
                "text": "HUMAN:2", "enter": False, "keys": ["enter"], "typed": True}, identity["project"])
            until(lambda: accepted(identity) == expected + ["HUMAN:2"], label="new deliberate human input")
            machine.detach()
            peer = Peer(directory, "receipt-inspection", minor=1)
            assert peer.welcome["negotiated"]["version"] == {"major": 1, "minor": 1}
            info = next(i for i in peer.rpc({"op": "list"})["terminals"] if i["pid"] == identity["pid"])
            assert info["generation"] == (1 if phase == "before" else 2)
            frame, key = peer.input(info["target"], b"HUMAN:3\r", info["generation"], wait=False)
            until(lambda: accepted(identity) == expected + ["HUMAN:2", "HUMAN:3"], label="unread receipt applied once")
            peer.socket.sendall(frame)
            receipt = peer.reply(key)
            assert receipt["result"] == "input" and receipt["receipt"]["outcome"] == "applied", receipt
            final = next(i for i in peer.rpc({"op": "list"})["terminals"] if i["pid"] == identity["pid"])
            assert final["generation"] == info["generation"] + 1
            assert accepted(identity).count("HUMAN:3") == 1
            old_context = dict(host=peer.host, server=peer.server, epoch=peer.epoch, sequence=peer.sequence + 1)
            peer.close()
            peer = Peer(directory, "new-epoch", minor=1)
            stale, context = peer.input_frame(info["target"], b"HUMAN:STALE\r", final["generation"], old_context)
            peer.socket.sendall(stale)
            rejected = peer.reply({k: context[k] for k in ("epoch", "sequence")})
            assert rejected["result"] == "error", rejected
            assert "HUMAN:STALE" not in accepted(identity)
            raw = stdin_bytes(identity)
            assert raw == (b"" if phase == "before" else b"HUMAN:1\r") + b"HUMAN:2\rHUMAN:3\r", raw
            results.append(dict(phase=phase, reported_error=error, accepted=accepted(identity)))
        finally:
            if peer:
                peer.close()
            machine.close()
    print(json.dumps(dict(case="input_loss", results=results)))


def overflow(artifacts):
    machine = Machine(artifacts)
    peer = None
    try:
        machine.populate()
        handoff = machine.detach()
        directory = next((machine.home / "run/pty-hosts").glob("*/host.json")).parent
        peer = Peer(directory, "slow-consumer")
        peer.socket.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4096)
        identity = next(i for i in machine.identities if i["kind"] == "shell")
        info = next(i for i in peer.rpc({"op": "list"})["terminals"] if i["pid"] == identity["pid"])
        original, _ = peer.snapshot(info["target"])
        command = machine.control(identity, "history", blocks=128)
        until(lambda: any(e["event"] == "command" and e["op"] == "history" for e in journal(identity["journal"])),
              seconds=90, label="PTY keeps producing while consumer is blocked")
        assert not command.exists()
        peer.rpc({"op": "list"})
        peer.rpc({"op": "list"})
        assert any(kind == 1 and event["type"] == "event" and
                   event["body"].get("values", {}).get("resnapshot") for kind, event in peer.events), "overflow did not request a fresh checkpoint"
        recovered, frame = peer.snapshot(info["target"])
        assert recovered["checkpoint"]["cut"] > original["checkpoint"]["cut"]
        assert b"LIVE" in frame and b"\x1b]52" not in frame
        assert recovered["info"]["pid"] == identity["pid"]
        peer.rpc(dict(op="resize", target=info["target"], grid={"rows": 24, "cols": 80}))
        resized, _ = peer.snapshot(info["target"])
        assert resized["checkpoint"]["grid"] == {"rows": 24, "cols": 80}
        peer.events.clear()
        command = machine.control(identity, "emit", bytes=base64.b64encode(b"\x1b[8;1HLIVE_TAIL").decode())
        until(lambda: not command.exists(), label="post-checkpoint tail")
        def tail():
            peer.rpc({"op": "list"})
            return any(kind == 3 and value[0]["sequence"] > resized["checkpoint"]["cut"] and b"LIVE_TAIL" in value[1]
                       for kind, value in peer.events)
        until(tail, label="ordered tail after checkpoint")
        exited = next(i for i in machine.identities if i["kind"] == "run")
        exit_info = next(i for i in peer.rpc({"op": "list"})["terminals"] if i["pid"] == exited["pid"])
        peer.snapshot(exit_info["target"])
        machine.control(exited, "exit", code=23)
        def receipt():
            return next((i for i in peer.rpc({"op": "list"})["terminals"]
                         if i["pid"] == exited["pid"] and i["exit"] is not None), None)
        final = until(receipt, label="exit during server gap")
        assert final["exit"]["code"] == 23
        assert any(kind == 3 and b"FINAL" in value[1] for kind, value in peer.events)
        assert any(kind == 1 and value["type"] == "event" and value["body"].get("code") == 23
                   for kind, value in peer.events)
        peer.close()
        machine.attach("b", handoff)
        screen = machine.api("GET", f'/api/terminals/{exited["target"]}/screen', project=exited["project"])
        assert screen["status"] == "exited", screen
        assert accepted(identity) == []
        print(json.dumps(dict(case="overflow", lag_recovery=True, resize=True, final_exit=23)))
    finally:
        if peer:
            peer.close()
        machine.close()


def lifecycle(artifacts):
    results = []
    for mode in ("pause", "close"):
        machine = Machine(artifacts, hibernate=mode)
        try:
            machine.populate()
            identity = next(i for i in machine.identities if i["kind"] == "agent")
            old_pid, old_start, session = identity["pid"], identity["start"], identity["session"]
            host_directory = next((machine.home / "run/pty-hosts").glob("*/host.json")).parent
            old_host = read_json(host_directory / "host.json")
            machine.idle(identity)
            slept = machine.api("POST", "/api/tasks/root/hibernate", project=identity["project"])
            assert slept["paused"] == (mode == "pause"), slept
            if mode == "close":
                until(lambda: not same_process(old_pid, old_start), label="close hibernation reaps old process")
            else:
                assert same_process(old_pid, old_start)
            handoff = machine.detach()
            machine.attach("b", handoff)
            state = machine.api("GET", "/api/state", project=identity["project"])["root"]
            assert state["paused"] == (mode == "pause") and state["session"]["id"] == session
            before = stdin_bytes(identity)
            machine.api("POST", "/api/tasks/root/wake", project=identity["project"])
            if mode == "close":
                until(lambda: len([e for e in journal(identity["journal"]) if e["event"] == "launch"]) == 2,
                      label="explicit close wake launches once")
                new = [e for e in journal(identity["journal"]) if e["event"] == "launch"][-1]
                assert new["pid"] != old_pid and new["start"] != old_start and new["session"] == session
                assert "--resume" in new["argv"]
                identity.update(new, launch_count=2)
            else:
                assert same_process(old_pid, old_start)
            time.sleep(1.7)
            assert stdin_bytes(identity) == before, "wake replayed kickoff or a restart nudge"
            machine.assert_identity()
            if mode == "close":
                manifests = [read_json(p) for p in (machine.home / "run/pty-hosts").glob("*/host.json")]
                assert len(manifests) == 2
                assert {v["compatibility"]["versions"][0]["max_minor"] for v in manifests} == {0, 1}
                for other in list(machine.identities):
                    if other is identity:
                        continue
                    if other["kind"] == "agent":
                        machine.api("POST", "/api/tasks/root/kill", project=other["project"])
                    else:
                        machine.api("DELETE", f'/api/shells/{other["target"]}', project=other["project"])
                    until(lambda: not same_process(other["pid"], other["start"]), label="old host child exits")
                until(lambda: (host_directory / "retired").exists() and
                      not same_process(old_host["pid"], old_host["process_start"]), label="actual old host retirement")
                assert len(list(host_directory.glob("reconciled-*.json"))) == 6
                machine.identities = [identity]
                machine.assert_identity()
            results.append(dict(mode=mode, old_pid=old_pid, new_pid=identity["pid"], session=session,
                                launch_count=identity.get("launch_count", 1)))
        finally:
            machine.close()
    print(json.dumps(dict(case="lifecycle", results=results)))


def failures(artifacts):
    machine = Machine(artifacts)
    try:
        machine.populate()
        directory = next((machine.home / "run/pty-hosts").glob("*/host.json")).parent
        manifest = read_json(directory / "host.json")
        handoff = machine.detach()
        binary_b = artifacts["builds"]["b"]["binaries"]["treadle"]["path"]
        failed = subprocess.run([binary_b, "server", "--fixture-invalid-startup"], env=machine.environment(),
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        assert failed.returncode != 0
        machine.assert_identity()
        try:
            Peer(directory, "unsupported-major", major=2)
            raise AssertionError("unsupported major was accepted")
        except (EOFError, ConnectionResetError):
            pass
        machine.assert_identity()
        incompatible = json.loads(json.dumps(manifest))
        incompatible["compatibility"]["versions"][0]["major"] = 2
        (directory / "host.json").write_text(json.dumps(incompatible))
        machine.start("b")
        observed = machine.api("GET", "/api/server")["update"]
        assert observed["phase"] == "failed" and not observed["compatible"], observed
        assert observed["blockers"]
        machine.assert_identity()
        (directory / "host.json").write_text(json.dumps(manifest))
        machine.api("POST", f"/api/server/update/{handoff}/retry")
        machine.servers[-1].wait(timeout=10)
        machine.attach("b", handoff)
        extra = machine.extra_shell()
        machine.assert_identity()
        manifests = [read_json(p) for p in (machine.home / "run/pty-hosts").glob("*/host.json")]
        assert len(manifests) == 2
        rollback = machine.detach()
        machine.attach("a", rollback)
        machine.assert_identity()
        assert len(list((machine.home / "run/pty-hosts").glob("*/host.json"))) == 2
        machine.servers[-1].kill()
        machine.servers[-1].wait(timeout=5)
        machine.assert_identity()
        machine.start("b")
        machine.assert_identity()
        os.kill(manifest["pid"], signal.SIGKILL)
        until(lambda: not same_process(manifest["pid"], manifest["process_start"]), label="host hard kill")
        def lost():
            update = machine.api("GET", "/api/server")["update"]
            return update if update["phase"] in ("blocked", "failed") and update["blockers"] else None
        loss = until(lost, label="host loss is reported")
        assert "host" in str(loss).lower(), loss
        assert same_process(extra["pid"], extra["start"]), "other generation was affected by host loss"
        for identity in machine.identities:
            assert len([e for e in journal(identity["journal"]) if e["event"] == "launch"]) == 1
        for path in directory.glob("*.json"):
            value = read_json(path)
            if isinstance(value, dict) and "target" in value and "exit" in value:
                assert value["exit"] is None, "host loss fabricated an exit code"
        print(json.dumps(dict(case="failures", failed_launch=True, incompatible_attach=True,
                             rollback=True, server_hard_kill=True, host_hard_kill=True, blockers=loss["blockers"])))
    finally:
        machine.close()


def lease_heartbeats(artifacts):
    machine = Machine(artifacts, no_lease=False)
    started = time.monotonic()
    lease = None
    try:
        lease = AppLease(machine.socket)
        lease.wait_for_heartbeats(7)
        assert time.monotonic() - started >= 10, "lease must stay held beyond the old silence timeout"
        assert machine.servers[-1].poll() is None
        assert machine.api("GET", "/api/server")["lease_state"] == "connected"
        lease.shutdown_now()
        machine.servers[-1].wait(timeout=15)
        assert machine.servers[-1].returncode == 0
        assert read_json(machine.home / "run/last-exit.json")["reason"] == "app quit"
        print(json.dumps(dict(case="lease_heartbeats", acknowledged_heartbeats=7, interval_seconds=2)))
    finally:
        try:
            if lease is not None:
                lease.close()
        finally:
            machine.close()


def checks_quit(artifacts):
    machine = Machine(artifacts, check_tasks=True)
    try:
        machine.populate()
        binary = artifacts["builds"]["a"]["binaries"]["treadle"]["path"]
        for name in ("one", "two"):
            config_path = machine.root / name / ".treadle/config.json"
            config = read_json(config_path)
            command = "touch .treadle/check-started; "
            if name == "one":
                command += "while [ ! -f .treadle/check-release ]; do sleep 0.02; done"
            else:
                command += "true"
            config["merge"] = {"check": command}
            config_path.write_text(json.dumps(config))
        def check(name):
            log = (machine.root / f"check-{name}.log").open("wb")
            machine.logs.append(log)
            process = subprocess.Popen([binary, "check", "--task", "t1", "--all", "--focused"],
                cwd=machine.root / name, env=machine.environment(), stdout=log, stderr=log)
            machine.commands.append(process)
            return process
        first = check("one")
        until(lambda: (machine.root / "one/.treadle/check-started").exists() or first.poll() is not None,
              label="real check runner starts")
        assert first.poll() is None, (machine.root / "check-one.log").read_text()
        waiting = machine.api("POST", "/api/server/prepare-update")
        assert waiting["phase"] == "waiting_checks", waiting
        handoff = waiting["handoff_id"]
        machine.api("POST", f"/api/server/update/{handoff}/detach", expected=409)
        queued = check("two")
        time.sleep(.3)
        assert queued.poll() is None and not (machine.root / "two/.treadle/check-started").exists()
        (machine.root / "one/.treadle/check-release").touch()
        assert first.wait(timeout=30) == 0, (machine.root / "check-one.log").read_text()
        prepared = machine.api("POST", "/api/server/prepare-update")
        assert prepared["phase"] == "prepared" and prepared["handoff_id"] == handoff
        assert queued.poll() is None and not (machine.root / "two/.treadle/check-started").exists()
        machine.api("DELETE", f"/api/server/update/{handoff}")
        assert queued.wait(timeout=30) == 0, (machine.root / "check-two.log").read_text()
        assert (machine.root / "two/.treadle/check-started").exists()
        assert "focused (not a landing proof)" in (machine.root / "check-one.log").read_text()
        machine.assert_identity()
    finally:
        machine.close()
    for deliberate in (True, False):
        machine = Machine(artifacts, no_lease=False, grace=1 if not deliberate else 60)
        lease = None
        try:
            lease = AppLease(machine.socket)
            machine.populate()
            lease.healthy()
            agents = [identity for identity in machine.identities if identity["kind"] == "agent"]
            if deliberate:
                lease.shutdown_now()
            else:
                for identity in agents:
                    machine.agent_state(identity, "UserPromptSubmit", "working")
                lease.disconnect()
                disconnected = time.monotonic()
                def busy_past_grace():
                    assert machine.servers[-1].poll() is None, "busy tenants must survive lease loss"
                    held = machine.api("GET", "/api/server")["lease_state"]
                    return held.startswith("held:") and time.monotonic() - disconnected >= machine.grace
                until(busy_past_grace, label="busy tenants hold the server past its lease grace")
                machine.assert_identity()
                for identity in agents[:-1]:
                    machine.agent_state(identity, "Stop", "idle")
                idle = time.monotonic()
                machine.agent_state(agents[-1], "Stop", "idle")
            machine.servers[-1].wait(timeout=15)
            if not deliberate:
                assert time.monotonic() - idle >= machine.grace, "idle expiry must wait a full grace"
            assert machine.servers[-1].returncode == 0
            reason = read_json(machine.home / "run/last-exit.json")["reason"]
            assert reason == ("app quit" if deliberate else "no app for 1s and nothing running"), reason
            for identity in machine.identities:
                until(lambda: not same_process(identity["pid"], identity["start"]),
                      label=f"Quit or idle expiry closes {identity['kind']} in every tenant")
            for name in ("one", "two"):
                assert read_json(machine.root / name / ".treadle/root.json")["hibernated"]
        finally:
            try:
                if lease is not None:
                    lease.close()
            finally:
                machine.close()
    print(json.dumps(dict(case="checks_quit", running_and_queued_checks=True, normal_quit=True,
                         busy_lease_hold=True, full_idle_grace=True, idle_shells_closed=True)))


def timer_races(artifacts):
    machine = Machine(artifacts, build="b")
    peer = None
    try:
        machine.orphan_timeout(1200)
        project = machine.api("POST", "/api/projects", {"repo": str(machine.root / "one")})["id"]
        machine.projects.append(project)
        identity = machine.extra_shell("timer")
        until(lambda: "READY" in str(machine.screen(identity)), label="quiet timer fixture ready")
        time.sleep(1.4)
        machine.assert_identity()
        machine.detach()
        directory = next((machine.home / "run/pty-hosts").glob("*/host.json")).parent
        time.sleep(.35)
        assert same_process(identity["pid"], identity["start"]), "orphan closed early"
        command = machine.control(identity, "emit", bytes=base64.b64encode(b"RESET").decode())
        until(lambda: not command.exists(), label="PTY output resets orphan timer")
        time.sleep(.9)
        assert same_process(identity["pid"], identity["start"]), "original deadline ignored PTY output"
        peer = Peer(directory, "timer-reconnect", minor=1)
        info = peer.rpc({"op": "list"})["terminals"][0]
        assert info["exit"] is None
        time.sleep(1.4)
        machine.assert_identity()
        target = info["target"]["terminal"]
        hold = directory / "fixture-hold-idle"
        candidate = directory / f"fixture-idle-candidate-{target}"
        observed = directory / f"fixture-idle-observed-{target}"
        cancelled = directory / f"fixture-idle-cancelled-{target}"
        hold.touch()
        peer.close()
        until(candidate.exists, label="checkpoint saved at real expiry before commit")
        original = read_json(candidate)["sequence"]
        command = machine.control(identity, "emit", bytes=base64.b64encode(b"AT_DEADLINE").decode())
        until(lambda: observed.exists() and read_json(observed)["sequence"] > original,
              label="PTY output reaches ordered lane while expiry is held")
        assert read_json(observed)["connected"] is False
        hold.unlink()
        until(cancelled.exists, label="output cancels stale idle-close candidate")
        assert same_process(identity["pid"], identity["start"])
        peer = Peer(directory, "after-output-race", minor=1)
        assert peer.rpc({"op": "list"})["terminals"][0]["exit"] is None
        time.sleep(1.4)
        machine.assert_identity()
        command = machine.control(identity, "noise", seconds=4)
        until(lambda: not command.exists(), label="continuous output begins")
        peer.close()
        time.sleep(1.6)
        machine.assert_identity()
        peer = Peer(directory, "after-noisy-gap", minor=1)
        assert peer.rpc({"op": "list"})["terminals"][0]["exit"] is None
        command = machine.control(identity, "noise", seconds=0)
        until(lambda: not command.exists(), label="fixture returns to quiet")
        for marker in (candidate, observed, cancelled):
            marker.unlink(missing_ok=True)
        hold.touch()
        peer.close()
        until(candidate.exists, label="second expiry reaches commit barrier")
        peer = Peer(directory, "deadline-reconnect", minor=1)
        hold.unlink()
        until(cancelled.exists, label="reconnect cancels stale idle-close candidate")
        time.sleep(1.4)
        assert peer.rpc({"op": "list"})["terminals"][0]["exit"] is None
        machine.assert_identity()
        assert stdin_bytes(identity) == b"", "timer/reconnect wrote synthetic input"
        print(json.dumps(dict(case="timer_races", timeout_ms=1200, connected_quiet=True, no_early_close=True,
                             output_reset=True, output_at_deadline=True, reconnect_at_deadline=True,
                             noisy_gap_survives=True)))
    finally:
        if peer:
            peer.close()
        machine.close()


def orphan_receipts(artifacts):
    machine = Machine(artifacts, build="b", hibernate="pause")
    try:
        machine.orphan_timeout(1800)
        machine.populate()
        agents = [i for i in machine.identities if i["kind"] == "agent"]
        paused, noisy = agents
        machine.idle(paused)
        assert machine.api("POST", "/api/tasks/root/hibernate", project=paused["project"])["paused"]
        command = machine.control(noisy, "noise", seconds=20)
        until(lambda: not command.exists(), label="output-producing agent ready")
        directory = next((machine.home / "run/pty-hosts").glob("*/host.json")).parent
        host = read_json(directory / "host.json")
        initial = {}
        for path in directory.glob("*.json"):
            record = read_json(path)
            if isinstance(record, dict) and "target" in record and "pid" in record:
                initial[record["pid"]] = record
        handoff = machine.detach()
        time.sleep(.4)
        for identity in machine.identities:
            assert same_process(identity["pid"], identity["start"]), "orphan timer closed early"
        time.sleep(1.8)
        assert same_process(noisy["pid"], noisy["start"]), "continued output did not prevent closure"
        quiet = [i for i in machine.identities if i is not noisy]
        for identity in quiet:
            terminal = initial[identity["pid"]]["target"]["terminal"]
            path = directory / f"{terminal}.json"
            info = until(lambda: read_json(path) if read_json(path).get("exit") else None,
                         label="quiet agent/shell/Run durable idle-close receipt")
            assert info["exit"]["reason"] == "closed_when_idle", info
            assert info["checkpoint"] and (directory / info["checkpoint"]).is_file()
            until(lambda: not same_process(identity["pid"], identity["start"]), label="idle child actually reaped")
        before = stdin_bytes(paused)
        machine.attach("a", handoff)
        observation = machine.api("GET", "/api/server")["update"]
        assert observation["closed_when_idle"], observation
        saved = machine.api("GET", "/api/state", project=paused["project"])["root"]
        assert saved["status"] == "hibernated" and saved["saved_screen"]
        assert saved["session"]["id"] == paused["session"]
        assert "READY" in str(machine.screen(paused))
        time.sleep(1.7)
        for identity in quiet:
            assert len([e for e in journal(identity["journal"]) if e["event"] == "launch"]) == 1
            if identity["kind"] != "agent":
                screen = machine.api("GET", f'/api/terminals/{identity["target"]}/screen', project=identity["project"])
                assert screen["status"] == "closed_when_idle", screen
        extra = machine.extra_shell("receipt-generation")
        for identity in quiet:
            if identity["kind"] != "agent":
                machine.api("DELETE", f'/api/shells/{identity["target"]}', project=identity["project"])
        machine.api("POST", "/api/tasks/root/kill", project=noisy["project"])
        try:
            until(lambda: (directory / "retired").exists() and not same_process(host["pid"], host["process_start"]),
                  label="idle-close receipts survive actual old-host retirement")
        except AssertionError:
            if same_process(host["pid"], host["process_start"]):
                diagnostic = Peer(directory, "retirement-diagnostic", minor=1)
                try:
                    print("Unretired host slots: " + json.dumps(diagnostic.rpc({"op": "list"})), file=sys.stderr)
                    print("Saved agent: " + json.dumps(read_json(machine.root / "one/.treadle/root.json")), file=sys.stderr)
                finally:
                    diagnostic.close()
            raise
        assert len(list(directory.glob("reconciled-*.json"))) == 6
        assert "READY" in str(machine.screen(paused)), "retirement lost the saved agent checkpoint"
        cold_handoff = machine.detach()
        machine.attach("b", cold_handoff)
        assert "READY" in str(machine.screen(paused)), "cold reconciliation lost the consumed preview"
        assert len([e for e in journal(paused["journal"]) if e["event"] == "launch"]) == 1
        old_pid = paused["pid"]
        machine.api("POST", "/api/tasks/root/wake", project=paused["project"])
        until(lambda: len([e for e in journal(paused["journal"]) if e["event"] == "launch"]) == 2,
              label="explicit same-conversation wake after retirement")
        new = [e for e in journal(paused["journal"]) if e["event"] == "launch"][-1]
        assert new["pid"] != old_pid and new["session"] == paused["session"] and "--resume" in new["argv"]
        paused.update(new, launch_count=2)
        time.sleep(1.7)
        assert stdin_bytes(paused) == before, "idle close/wake replayed input or a restart nudge"
        machine.identities = [paused, extra]
        machine.assert_identity()
        again = machine.detach()
        until(lambda: not same_process(paused["pid"], paused["start"]), label="second quiet idle closure")
        machine.attach("a", again)
        stopped_input = stdin_bytes(paused)
        machine.api("POST", "/api/tasks/root/kill", project=paused["project"])
        saved = read_json(machine.root / "one/.treadle/root.json")
        assert saved.get("hosted") is None and saved["stopped"] and not saved["hibernated"]
        assert stdin_bytes(paused) == stopped_input
        machine.identities = [extra]
        print(json.dumps(dict(case="orphan_receipts", timeout_ms=1800, durable_closed=5,
                             paused_agent_closed=True, old_host_retired=True, same_session_wake=True,
                             cold_reconcile=True, consumed_stop=True, old_pid=old_pid, new_pid=new["pid"])))
    finally:
        machine.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--artifacts", type=Path, required=True)
    parser.add_argument("--case", choices=["tenants", "swap", "input_loss", "overflow", "lifecycle", "failures", "lease_heartbeats", "checks_quit", "timer_races", "orphan_receipts"], required=True)
    args = parser.parse_args()
    globals()[args.case](read_json(args.artifacts))
