#!/usr/bin/env python3
"""Real disposable gateway smoke. Seeded credential is not QR/TLS verification."""
import argparse
import base64
import hashlib
import http.client
import json
import os
from pathlib import Path
import secrets
import socket
import struct
import subprocess
import tempfile
import time
import uuid

CLI = "/Applications/Treadle.app/Contents/MacOS/treadle"


class StaleContext(Exception):
    pass


def run(root, *, cli=CLI, checks=False):
    repo = root / "repo"
    repo.mkdir()
    env = {k: v for k, v in os.environ.items() if not k.startswith("TREADLE_")}
    env["TREADLE_HOME"] = str(root / "home")
    env["TREADLE_FIXTURE_RUN"] = str(root)
    endpoint = root / "home/run/treadle.sock"
    remote = root / "home/remote"
    remote.mkdir(parents=True, mode=0o700)
    token = secrets.token_urlsafe(32)
    device = str(uuid.uuid4())
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        port = listener.getsockname()[1]
    configuration = {"enabled": True, "port": port, "origin": "https://i4.invalid:8443", "machine_id": str(uuid.uuid4())}
    devices = [{"device_id": device, "name": "Disposable I4 phone", "scope": {
        "projects": "all_open", "actions": ["needs", "approvals", "merge", "terminal"]},
        "created_at": int(time.time() * 1000), "last_seen_at": None, "revoked_at": None,
        "digest": hashlib.sha256(token.encode()).hexdigest()}]
    for name, body in [("config.json", configuration), ("devices.json", devices)]:
        path = remote / name
        path.write_text(json.dumps(body))
        path.chmod(0o600)
    def git(*args, cwd=repo):
        return subprocess.check_output(["git", "-c", "user.name=I4 Fixture", "-c", "user.email=i4@example.invalid", *args], cwd=cwd, text=True).strip()
    git("init", "-q", "-b", "main")
    (repo / "README").write_text("Disposable I4 gateway fixture\n")
    git("add", "README")
    git("commit", "-qm", "Fixture baseline")
    daemon = None
    streams = []
    def start():
        nonlocal daemon
        daemon = subprocess.Popen([cli, "server", "--repo", str(repo), "--no-lease", "--no-restore"],
                                  cwd=repo, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            try:
                return request("GET", "/api/remote/settings", local=True)
            except (OSError, http.client.HTTPException):
                if daemon.poll() is not None:
                    raise RuntimeError("Disposable daemon exited")
                time.sleep(.05)
        raise RuntimeError("Disposable daemon did not start")
    def stop():
        daemon.terminate()
        try:
            daemon.wait(timeout=10)
        except subprocess.TimeoutExpired:
            daemon.kill()
            daemon.wait()
    def request(method, path, body=None, *, local=False, project=None, expected=200, timeout=15):
        connection = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
        if local:
            connection.sock = socket.socket(socket.AF_UNIX)
            connection.sock.settimeout(timeout)
            connection.sock.connect(str(endpoint))
        headers = {"Content-Type": "application/json"}
        if not local:
            headers["Authorization"] = "Bearer " + token
        if project:
            headers["X-Treadle-Project"] = project
        try:
            connection.request(method, path, json.dumps(body) if body is not None else None, headers)
            response = connection.getresponse()
            value = json.loads(response.read())
            assert response.status in (expected if isinstance(expected, tuple) else (expected,)), (method, path, response.status, value)
            return value
        finally:
            connection.close()
    def websocket(path, project=None):
        stream = socket.create_connection(("127.0.0.1", port), timeout=10)
        headers = "Authorization: Bearer " + token + "\r\n"
        if project:
            headers += "X-Treadle-Project: " + project + "\r\n"
        stream.sendall(("GET " + path + " HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n"
                        "Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
                        "Sec-WebSocket-Version: 13\r\n" + headers + "\r\n").encode())
        header = b""
        while not header.endswith(b"\r\n\r\n"):
            header += stream.recv(1)
        assert b"101 Switching Protocols" in header, "WebSocket upgrade refused"
        streams.append(stream)
        return stream
    def frame(stream):
        def exact(count):
            data = b""
            while len(data) < count:
                part = stream.recv(count - len(data))
                if not part:
                    raise RuntimeError("WebSocket closed")
                data += part
            return data
        opcode, length = exact(2)
        length &= 127
        if length == 126:
            length = struct.unpack("!H", exact(2))[0]
        elif length == 127:
            length = struct.unpack("!Q", exact(8))[0]
        assert length <= 8 * 1024 * 1024
        return opcode & 15, exact(length)
    def action(task, kind, fields, body):
        detail = request("GET", "/api/tasks/" + task + ("/merge/preview" if "preview_revision" in fields else ""), project=project)
        context = detail["remote_context"]
        value = {"request_id": str(uuid.uuid4()), "project_id": project, "target": task,
                 "action": kind, "expected": {k: context[k] for k in fields}, "body": body}
        request("POST", "/api/remote/v1/actions", value, expected=202)
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            result = request("GET", "/api/remote/v1/actions/" + value["request_id"], expected=(200, 202, 409))
            if result.get("error", {}).get("code") == "stale_context":
                raise StaleContext(kind)
            if result["state"] != "pending":
                return result
            time.sleep(.05)
        raise RuntimeError("Action did not complete")
    try:
        start()
        settings = request("GET", "/api/remote/settings", local=True)
        assert settings["availability"] == "https_not_verified"
        request("POST", "/api/remote/pairings", {}, local=True, expected=409)
        print("PASS: real pairing gate refuses QR without verified HTTPS", flush=True)
        session = request("GET", "/api/remote/v1/session")
        assert session["device"]["device_id"] == device
        snapshot = request("GET", "/api/remote/v1/snapshot")
        project = snapshot["projects"][0]["project_id"]
        if checks:
            request("GET", "/api/state", local=True, project=project)
            assert (repo / ".treadle/check-slots/gate").is_file(), "Installed daemon lacks fixture check-pool isolation"
            print("PASS: fixture daemon uses a private check-slot pool", flush=True)
        events = websocket("/api/remote/v1/events")
        assert json.loads(frame(events)[1])["type"] == "snapshot"
        print("PASS: authenticated session, snapshot and event WebSocket", flush=True)
        task = request("POST", "/api/tasks", {"title": "I4 plan", "name": "i4-plan", "module": "manual", "prompt": "Disposable plan", "steps": ["Implement fixture"], "review": False}, local=True, project=project)
        task_id = task["id"]
        request("POST", "/api/tasks/" + task_id + "/plan/ready", {}, local=True, project=project)
        result = action(task_id, "plan_approve", ["task_revision", "plan_revision"], {})
        assert result["result"]["kind"] == "task"
        assert request("GET", "/api/tasks/" + task_id, project=project)["plan"]["state"] == "approved"
        print("PASS: real guarded plan approval from inspected remote context", flush=True)
        request("PATCH", "/api/tasks/" + task_id + "/steps/1", {"status": "done", "summary": "Disposable step", "verification": "fixture"}, local=True, project=project)
        result = action(task_id, "review_verdict", ["task_revision", "review_revision", "work_revision", "head_sha", "base_sha"], {"verdict": "pass", "note": "Disposable human review"})
        assert result["result"]["kind"] == "task"
        assert request("GET", "/api/tasks/" + task_id, project=project)["review"]["state"] == "passed"
        print("PASS: real guarded human review verdict", flush=True)
        config = request("GET", "/api/config", local=True, project=project)
        config.setdefault("merge", {})["check"] = [{"paths": ["**"], "run": "printf 'I4 real check log\\n'"}]
        request("PUT", "/api/config", config, local=True, project=project)
        workspace = request("POST", "/api/workspaces", {"name": "I4 merge", "branch": "i4-merge", "prompt": ""}, local=True, project=project)
        workspace_id = workspace["id"]
        worktree = Path(workspace["worktree"])
        (worktree / "change.txt").write_text("I4 merge fixture\n")
        git("add", "change.txt", cwd=worktree)
        git("commit", "-qm", "Fixture change", cwd=worktree)
        step = request("POST", "/api/tasks/" + workspace_id + "/steps", {"title": "Hold until cancel"}, local=True, project=project)
        merge_fields = ["task_revision", "merge_revision", "preview_revision", "head_sha", "base_sha"]
        result = action(workspace_id, "merge_when_ready", merge_fields, {"settle": False})
        assert result["result"]["kind"] == "merge"
        print("PASS: real merge-when-ready authorization", flush=True)
        try:
            result = action(workspace_id, "cancel", ["task_revision", "merge_revision"], {})
            assert result["result"]["kind"] == "merge"
            print("PASS: real guarded cancel", flush=True)
        except StaleContext:
            print("PASS: stale cancel refused; lead authorized a fresh-context cancellation", flush=True)
            time.sleep(.5)
            result = action(workspace_id, "cancel", ["task_revision", "merge_revision"], {})
            assert result["result"]["kind"] == "merge"
            print("PASS: real guarded cancel after fresh inspection and new authorization", flush=True)
        cancelled = request("GET", "/api/tasks/" + workspace_id, local=True, project=project)
        assert cancelled["merge"]["queued"] is False
        print("PASS: canonical local queue record confirms cancellation", flush=True)
        if checks:
            request("PATCH", "/api/tasks/" + workspace_id + "/steps/" + step["id"], {"status": "done", "verification": "fixture"}, local=True, project=project)
            request("POST", "/api/tasks/" + workspace_id + "/kill", {}, local=True, project=project)
            print("Waiting for private fixture check pool (up to 30 minutes)", flush=True)
            request("POST", "/api/tasks/" + workspace_id + "/check", {}, local=True, project=project, timeout=1800)
            assert int((repo / ".treadle/check-slots/sequence").read_text()) > 0
            log = request("GET", "/api/remote/v1/tasks/" + workspace_id + "/log?kind=check", project=project)
            assert b"I4 real check log" in base64.b64decode(log["data_base64"])
            print("PASS: real check execution and retained check-log read", flush=True)
            preview = request("GET", "/api/tasks/" + workspace_id + "/merge/preview", project=project)
            assert not preview["blockers"], preview["blockers"]
            action(workspace_id, "merge", merge_fields, {"settle": False})
            deadline = time.monotonic() + 1800
            while time.monotonic() < deadline:
                if (repo / "change.txt").exists():
                    landed = request("GET", "/api/tasks/" + workspace_id, local=True, project=project)
                    if landed["workspace_status"]["key"] == "merged":
                        assert git("show", "main:change.txt") == "I4 merge fixture"
                        break
                time.sleep(.25)
            else:
                raise RuntimeError("Disposable merge did not reach canonical merged state")
            print("PASS: real check/log and checked merge landed the disposable commit", flush=True)
        else:
            print("NOT VERIFIED: check/log/land; enable --checks for the private fixture pass", flush=True)
        shell = request("POST", "/api/tasks/root/shells", {"title": "I4 terminal", "command": "/bin/cat"}, local=True, project=project)
        target = shell["id"]
        terminal = websocket("/api/shells/" + target + "/term", project)
        while frame(terminal)[0] != 2:
            pass
        control = "/api/remote/v1/terminals/" + target + "/control"
        request("POST", control, {"mode": "type"}, project=project)
        assert request("GET", control, project=project)["control"]["controller"]["device_id"] == device
        request("POST", "/api/terminals/" + target + "/input", {"text": "I4 typed\n", "paste": True}, project=project)
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            screen = request("GET", "/api/terminals/" + target + "/screen", project=project)
            if "I4 typed" in str(screen["lines"]):
                break
        else:
            raise RuntimeError("Typed text not observed")
        request("POST", "/api/terminals/" + target + "/input", {"text": "Mac takeover\n", "paste": True}, local=True, project=project)
        assert request("GET", control, project=project)["control"]["controller"]["kind"] == "mac"
        request("POST", "/api/terminals/" + target + "/input", {"text": "must refuse"}, project=project, expected=409)
        request("DELETE", control, project=project)
        print("PASS: real terminal export, Type, observed typing, Mac takeover and refused stale input", flush=True)
        request("DELETE", "/api/shells/" + target, local=True, project=project)
        for stream in streams:
            stream.close()
        streams.clear()
        old_epoch = snapshot["cursor"]["epoch"]
        stop()
        start()
        assert request("GET", "/api/remote/v1/snapshot")["cursor"]["epoch"] != old_epoch
        print("PASS: restart retains credential and changes snapshot epoch", flush=True)
        request("DELETE", "/api/remote/devices/" + device, local=True)
        request("GET", "/api/remote/v1/session", expected=401)
        print("PASS: local revoke refuses subsequent authenticated request", flush=True)
        print("NOT VERIFIED: QR/confirm success, prompt/permission, HTTPS/WSS phone reachability", flush=True)
    finally:
        for stream in streams:
            stream.close()
        if daemon is not None and daemon.poll() is None:
            stop()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--checks", action="store_true")
    parser.add_argument("--cli", type=Path, default=Path(CLI), help="Real daemon binary; defaults to installed Treadle")
    arguments = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="treadle-i4-", dir="/private/tmp") as directory:
        run(Path(directory), cli=str(arguments.cli.resolve(strict=True)), checks=arguments.checks)
