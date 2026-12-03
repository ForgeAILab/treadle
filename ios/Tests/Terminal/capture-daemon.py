#!/usr/bin/env python3
"""Regenerate replay evidence using a private daemon and one disposable shell."""
import base64
import http.client
import json
import os
from pathlib import Path
import shlex
import socket
import struct
import subprocess
import sys
import tempfile
import time

CLI = "/Applications/Treadle.app/Contents/MacOS/treadle"
OUTPUT = Path(__file__).parent / "Fixtures/daemon-capture.json"
PROGRAM = r'''
import os,sys,time
for i in range(35):
    print('history %02d café 界' % i)
sys.stdout.write('\033[?2004h\033[31mTreadle fixture\033[0m\r\nUnicode café 界 👩🏽‍💻\r\nREADY\r\n')
sys.stdout.flush()
while True:
    if os.path.exists(sys.argv[1]):
        sys.stdout.write('\033[?1049h\033[2J\033[HALTERNATE café 界\r\n')
        sys.stdout.flush()
        time.sleep(.2)
        sys.stdout.write('\033[?1049l\r\nLIVE café 界\r\n')
        sys.stdout.flush()
        os.unlink(sys.argv[1])
    time.sleep(.1)
'''


def capture(root):
    repo = root / "repo"
    repo.mkdir()
    subprocess.run(["git", "init", "-q", str(repo)], check=True)
    environment = {k: v for k, v in os.environ.items() if not k.startswith("TREADLE_")}
    environment["TREADLE_HOME"] = str(root / "private-home")
    endpoint = root / "private-home/run/treadle.sock"
    daemon = subprocess.Popen([CLI, "server", "--repo", str(repo), "--no-lease", "--no-restore"],
                              cwd=repo, env=environment, stdout=subprocess.DEVNULL)
    stream = None
    target = None

    def command(*arguments):
        return subprocess.check_output([CLI, "--socket", str(endpoint), *arguments],
                                       cwd=repo, env=environment, text=True).strip()

    def request_json(path):
        with socket.socket(socket.AF_UNIX) as connection:
            connection.settimeout(10)
            connection.connect(str(endpoint))
            connection.sendall(("GET " + path + " HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").encode())
            response = http.client.HTTPResponse(connection)
            response.begin()
            assert response.status == 200, response.status
            return json.loads(response.read())

    try:
        deadline = time.monotonic() + 15
        while not endpoint.exists():
            if daemon.poll() is not None or time.monotonic() > deadline:
                raise RuntimeError("Private fixture daemon did not start")
            time.sleep(.05)
        projects = request_json("/api/projects")
        project = next(p for p in projects["projects"] if p["repo"] == str(repo))
        prefix = "/p/" + project["id"]
        program = root / "output.py"
        program.write_text(PROGRAM)
        gate = root / "continue"
        target = command("shell", "new", "root", "--title", "Terminal fixture", "--command",
                         shlex.join([sys.executable, str(program), str(gate)]))
        screen_path = prefix + "/api/terminals/" + target + "/screen?lines=200&scrollback=200"
        while "READY" not in request_json(screen_path)["lines"]:
            if time.monotonic() > deadline:
                raise RuntimeError("Fixture output did not become ready")
            time.sleep(.05)
        stream = socket.socket(socket.AF_UNIX)
        stream.settimeout(10)
        stream.connect(str(endpoint))
        path = prefix + "/api/shells/" + target + "/term"
        stream.sendall(("GET " + path + " HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n"
                        "Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
                        "Sec-WebSocket-Version: 13\r\n\r\n").encode())

        def exact(count):
            data = b""
            while len(data) < count:
                part = stream.recv(count - len(data))
                if not part:
                    raise RuntimeError("Fixture stream ended")
                data += part
            return data

        header = b""
        while not header.endswith(b"\r\n\r\n"):
            header += exact(1)
        assert b"101 Switching Protocols" in header, header

        def binary_frame():
            while True:
                opcode, length = exact(2)
                assert not length & 128, "Server frames must not be masked"
                length &= 127
                if length == 126:
                    length = struct.unpack("!H", exact(2))[0]
                elif length == 127:
                    length = struct.unpack("!Q", exact(8))[0]
                assert length <= 4 * 1024 * 1024
                data = exact(length)
                if opcode & 15 == 2:
                    return data

        frames = [binary_frame()]
        initial = request_json(screen_path)
        gate.touch()
        while not any(b"LIVE" in frame for frame in frames[1:]):
            frames.append(binary_frame())
        final = request_json(screen_path)
        result = {"source": "Disposable Treadle daemon, Ghostty export then ordered PTY frames; no user agents",
                  "initial": initial, "final": final,
                  "frames_base64": [base64.b64encode(frame).decode() for frame in frames]}
        OUTPUT.write_text(json.dumps(result, indent=2) + "\n")
        print("Captured frame bytes:", [len(frame) for frame in frames])
    finally:
        if stream is not None:
            stream.close()
        if target is not None and daemon.poll() is None:
            command("shell", "close", target)
        daemon.terminate()
        try:
            daemon.wait(timeout=10)
        except subprocess.TimeoutExpired:
            daemon.kill()
            daemon.wait()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="treadle-terminal-", dir="/private/tmp") as directory:
        capture(Path(directory))
