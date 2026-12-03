"""A fake app holding the private machine server's WebSocket lease."""
import base64
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import time

command = sys.argv[3:]
repo = Path(command[command.index("--repo") + 1])
environment = dict(os.environ, TREADLE_HOME=str(repo.parent / "private-home"))
server = subprocess.Popen(command, env=environment, start_new_session=True,
                          stdin=subprocess.DEVNULL)
Path(sys.argv[2]).write_text(str(server.pid))
marker_file = repo / ".treadle/daemon.json"
for _ in range(500):
    if marker_file.exists():
        break
    time.sleep(0.01)
marker = json.loads(marker_file.read_text())
lease = socket.socket(socket.AF_UNIX)
lease.connect(marker["socket"])
key = base64.b64encode(os.urandom(16)).decode()
lease.sendall(("GET /api/lease HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n"
               "Connection: Upgrade\r\nSec-WebSocket-Version: 13\r\n"
               f"Sec-WebSocket-Key: {key}\r\n\r\n").encode())
response = b""
while b"\r\n\r\n" not in response:
    response += lease.recv(4096)
assert response.startswith(b"HTTP/1.1 101"), response


def send(value):
    body = json.dumps(value).encode()
    mask = os.urandom(4)
    assert len(body) < 126
    lease.sendall(bytes([0x81, 0x80 | len(body)]) + mask +
                  bytes(byte ^ mask[index % 4] for index, byte in enumerate(body)))


def quit_normally(*_):
    send({"shutdown_now": True})
    server.wait(timeout=10)
    sys.exit(0)


signal.signal(signal.SIGTERM, quit_normally)
signal.signal(signal.SIGINT, quit_normally)
send({"heartbeat": True})
Path(sys.argv[2] + ".ready").write_text("lease held")
while True:
    send({"heartbeat": True})
    time.sleep(0.2)
