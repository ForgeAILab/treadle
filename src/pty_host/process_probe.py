"""An independent V1 client; run through the Cargo process test."""
import json
import os
import pathlib
import secrets
import socket
import struct
import subprocess
import sys
import tempfile
import time

CAPS = [
    "core-v1", "live-checkpoint-v1", "host-query-replies-v1",
    "input-receipts-v1", "pause-v1", "orphan-idle-v1",
]


def until(check, seconds=15):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        result = check()
        if result:
            return result
        time.sleep(0.02)
    raise AssertionError("host process probe deadline")


class Peer:
    def __init__(self, directory, server, token=None, major=1):
        manifest = json.loads((directory / "host.json").read_text())
        self.host = manifest["identity"]
        self.server = server
        self.sequence = 0
        self.socket = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.socket.settimeout(10)
        self.socket.connect(manifest["socket"])
        self.control({
            "type": "hello", "body": {
                "expected_host": self.host, "server": server,
                "credential": token or (directory / "credential").read_text(),
                "compatibility": {
                    "versions": [{"major": major, "min_minor": 0, "max_minor": 0}],
                    "supported": CAPS, "required": CAPS,
                },
            },
        })
        kind, welcome = self.receive()
        assert kind == 1 and welcome["type"] == "welcome"
        assert welcome["body"]["host"] == self.host
        assert welcome["body"]["server"] == server
        self.epoch = welcome["body"]["epoch"]

    def exact(self, count):
        result = bytearray()
        while len(result) < count:
            data = self.socket.recv(count - len(result))
            if not data:
                raise EOFError("host closed connection")
            result.extend(data)
        return bytes(result)

    def receive(self):
        size = struct.unpack(">I", self.exact(4))[0]
        assert 0 < size <= 1024 * 1024
        payload = self.exact(size)
        if payload[0] == 1:
            return 1, json.loads(payload[1:])
        assert payload[0] in (2, 3, 4)
        header_size = struct.unpack(">I", payload[1:5])[0]
        assert 0 < header_size <= 4096
        return payload[0], (json.loads(payload[5:5 + header_size]), payload[5 + header_size:])

    def control(self, value):
        payload = b"\x01" + json.dumps(value, separators=(",", ":")).encode()
        self.socket.sendall(struct.pack(">I", len(payload)) + payload)

    def context(self):
        self.sequence += 1
        return {
            "host": self.host, "server": self.server,
            "epoch": self.epoch, "sequence": self.sequence,
        }

    def send_request(self, command):
        context = self.context()
        self.control({"type": "request", "body": {"context": context, "command": command}})
        return {"epoch": self.epoch, "sequence": self.sequence}

    def reply(self, key):
        while True:
            kind, value = self.receive()
            if kind == 1 and value["type"] == "reply" and value["body"]["key"] == key:
                return value["body"]

    def response(self, key):
        value = self.reply(key)
        assert value["result"] != "error", value
        return value

    def rpc(self, command):
        return self.response(self.send_request(command))["data"]

    def input(self, target, text, generation, wait=True):
        context = self.context()
        header = json.dumps({
            "context": context, "target": target, "source": "human",
            "expected_generation": generation,
        }, separators=(",", ":")).encode()
        payload = b"\x02" + struct.pack(">I", len(header)) + header + text
        self.socket.sendall(struct.pack(">I", len(payload)) + payload)
        key = {"epoch": self.epoch, "sequence": self.sequence}
        return self.response(key)["receipt"] if wait else key

    def snapshot(self, target, cols=91, rows=27):
        result = self.rpc({"op": "attach", "target": target, "view": {"rows": rows, "cols": cols}})
        expected = result["checkpoint"]
        data = bytearray()
        started = False
        while len(data) < expected["bytes"]:
            kind, value = self.receive()
            if kind == 1 and value["type"] == "checkpoint":
                assert value["body"] == expected
                started = True
            elif kind == 4:
                header, part = value
                assert started and header["checkpoint"] == expected["id"]
                assert header["target"] == target and header["offset"] == len(data)
                data.extend(part)
        assert len(data) == expected["bytes"]
        return result["info"], bytes(data)

    def close(self):
        self.socket.close()


def run(binary):
    with tempfile.TemporaryDirectory(prefix="thp-", dir="/tmp") as temporary:
        root = pathlib.Path(temporary)
        directory = root / "host"
        directory.mkdir(mode=0o700)
        descriptor = os.open(directory / "credential", os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(descriptor, "w") as token:
            token.write(secrets.token_hex(32))
        log = open(root / "host.log", "wb")
        process = subprocess.Popen([
            str(pathlib.Path(binary).resolve()), "--directory", str(directory.resolve()),
            "--machine", "machine", "--host", "host",
        ], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=log,
            env={"PATH": "/usr/bin:/bin"}, start_new_session=True)
        peers = []
        try:
            until(lambda: (directory / "host.json").exists() or process.poll() is not None)
            assert process.poll() is None, (root / "host.log").read_text()
            assert os.getsid(process.pid) == process.pid
            command = {
                "op": "create", "nonce": "lost-create-ack", "kind": "agent",
                "owner": {"tenant": "project", "workspace": "root"},
                "launch": {
                    "program": "/bin/sh", "cwd": str(root.resolve()),
                    "env": [["PATH", "/usr/bin:/bin"], ["TERM", "xterm-256color"]],
                    "grid": {"rows": 27, "cols": 91},
                    "args": ["-c", r"""stty raw -echo; printf 'BEFORE\033[6'; sleep 0.05; printf 'n'; dd bs=1 count=6 of=reply 2>/dev/null; printf '\r\nREADY'; while IFS= read -r line; do printf '%s\n' "$line" >> inputs; printf '\r\nPAINT:%s\r\n' "$line"; done"""],
                },
            }
            first = Peer(directory, "server-a")
            peers.append(first)
            first.send_request(command)
            def created():
                for path in directory.glob("*.json"):
                    value = json.loads(path.read_text())
                    if value.get("nonce") == command["nonce"]:
                        return value
            original = until(created)
            first.close()
            time.sleep(0.15)
            second = Peer(directory, "server-b")
            peers.append(second)
            assert second.epoch > first.epoch
            info = second.rpc(command)
            target, pid, stamp = info["target"], info["pid"], info["process_start"]
            assert pid == original["pid"] and target == original["target"]
            assert stamp == original["process_start"]
            reused = dict(command, nonce="wrong-key-reuse")
            second.control({"type": "request", "body": {
                "context": {"host": second.host, "server": second.server,
                            "epoch": second.epoch, "sequence": second.sequence},
                "command": reused,
            }})
            assert second.reply({"epoch": second.epoch, "sequence": second.sequence})["result"] == "error"
            assert len(second.rpc({"op": "list"})["terminals"]) == 1
            until(lambda: (root / "reply").exists() and (root / "reply").stat().st_size == 6)
            assert (root / "reply").read_bytes() == b"\x1b[1;7R"
            second.rpc({"op": "bind_session", "target": target,
                        "conversation": {"agent": "fake", "session": "same-conversation"}})
            second.input(target, b"once\n", 0, wait=False)
            until(lambda: (root / "inputs").exists() and (root / "inputs").read_text() == "once\n")
            second.close()
            third = Peer(directory, "server-c")
            peers.append(third)
            records = third.rpc({"op": "list"})["terminals"]
            assert len(records) == 1
            assert records[0]["pid"] == pid and records[0]["process_start"] == stamp
            assert records[0]["conversation"]["session"] == "same-conversation"
            assert records[0]["generation"] == 1
            current, screen = third.snapshot(target, 40, 10)
            assert current["grid"] == {"rows": 27, "cols": 91}
            assert b"PAINT:once" in screen
            assert (root / "inputs").read_text() == "once\n"
            for token, major in [("b" * 64, 1), (None, 2)]:
                try:
                    unexpected = Peer(directory, "rejected", token=token, major=major)
                except (EOFError, ConnectionResetError):
                    pass
                else:
                    unexpected.close()
                    raise AssertionError("invalid handshake was accepted")
            assert third.rpc({"op": "list"})["terminals"][0]["pid"] == pid
            third.rpc({"op": "kill", "target": target})
            closed = until(lambda: next((item for item in third.rpc({"op": "list"})["terminals"] if item["exit"]), None))
            assert closed["exit"]["code"] is None and closed["exit"]["signal"] is not None
            third.rpc({"op": "ack_exit", "target": target, "sequence": closed["sequence"]})
            third.rpc({"op": "retire_when_empty"})
            process.wait(timeout=10)
            assert process.returncode == 0
            assert (directory / "retired").exists()
            print(json.dumps({"host_pid": process.pid, "agent_pid": pid,
                              "same_process_start": stamp, "session": "same-conversation",
                              "input_count": 1, "retired": True}))
        finally:
            for peer in peers:
                peer.close()
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
            log.close()
            if process.returncode:
                sys.stderr.write((root / "host.log").read_text())


if __name__ == "__main__":
    run(sys.argv[1])
