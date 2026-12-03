"""Disposable raw-terminal agent, descendant heartbeat and workspace listener."""
import argparse
import base64
import ctypes
import json
import os
from pathlib import Path
import re
import select
import signal
import socket
import subprocess
import sys
import time
import tty


def process_start(pid):
    if sys.platform == "darwin":
        library = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True)
        data = ctypes.create_string_buffer(136)
        assert library.proc_pidinfo(pid, 3, 0, data, len(data)) == len(data), pid
        return "%d.%06d" % (int.from_bytes(data.raw[120:128], sys.byteorder),
                             int.from_bytes(data.raw[128:136], sys.byteorder))
    return Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1].split()[19]


def record(path, event, **data):
    with path.open("a") as stream:
        stream.write(json.dumps(dict(event=event, at=time.monotonic_ns(), **data)) + "\n")


def heartbeat(directory):
    listener = socket.socket()
    listener.bind(("127.0.0.1", 0))
    listener.listen()
    (directory / "child.json").write_text(json.dumps(dict(pid=os.getpid(),
        start=process_start(os.getpid()), port=listener.getsockname()[1])))
    counter = 0
    while True:
        (directory / "heartbeat").write_text(str(counter))
        counter += 1
        ready, _, _ = select.select([listener], [], [], .03)
        if ready:
            connection, _ = listener.accept()
            with connection:
                connection.sendall(str(counter).encode())


def agent(args):
    journal = args.journal or Path.cwd() / ".treadle/agent.jsonl"
    directory = journal.with_suffix(".tools")
    directory.mkdir(parents=True, exist_ok=True)
    tty.setraw(0)
    session = next((sys.argv[n + 1] for n, arg in enumerate(sys.argv[:-1])
                    if arg in ("--session-id", "--resume")), "shell")
    child = subprocess.Popen([sys.executable, __file__, "--heartbeat", str(directory)],
                             stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
    listener = None
    if args.kind == "run":
        listener = socket.socket()
        listener.bind(("127.0.0.1", int(os.environ["TREADLE_PORT"])))
        listener.listen()
    record(journal, "launch", pid=os.getpid(), start=process_start(os.getpid()),
           session=session, child=child.pid, kind=args.kind,
           port=listener.getsockname()[1] if listener else None, argv=sys.argv[1:])
    def output(data):
        return os.write(1, data)
    output(b"\x1b[36mPRIMARY \xe7\x95\x8c\x1b[0m\r\n" + b"history-row\r\n" * 80
           + b"\x1b[?1049h\x1b[2J\x1b[2;4H\x1b[33mREADY LIVE\x1b[0m\x1b[?2004h\x1b[?1004h\x1b[5;9H")
    buffer = b""
    noisy_until = 0
    noise_payload = b"\x1b[10;1Hworking\x1b[5;9H"
    noise_rate = noise_bytes = 0
    noise_next = 0
    history_serial = 0
    try:
        while True:
            ready, _, _ = select.select([0] + ([listener] if listener else []), [], [], .02)
            if listener in ready:
                connection, _ = listener.accept()
                with connection:
                    connection.sendall(str(os.getpid()).encode())
            now = time.monotonic()
            if now < noisy_until and now >= noise_next:
                noise_bytes += output(noise_payload)
                noise_next = now + .02
            elif noise_rate and now >= noisy_until:
                record(journal, "noise_finished", bytes=noise_bytes, rate_requested=noise_rate)
                noise_rate = 0
            control = directory / "command.json"
            if control.exists():
                command = json.loads(control.read_text())
                control.unlink()
                op = command["op"]
                if op == "emit":
                    output(base64.b64decode(command["bytes"]))
                elif op == "noise":
                    noisy_until = time.monotonic() + command["seconds"]
                    noise_rate = command.get("bytes_per_second", 0)
                    piece = b"\x1b[10;1H\x1b[38;2;120;180;220m" + b"x" * 80 + b"\x1b[0m\x1b[5;9H"
                    noise_payload = (piece * max(1, int(noise_rate * .02 / len(piece)))) if noise_rate else b"\x1b[10;1Hworking\x1b[5;9H"
                    noise_bytes = 0
                    noise_next = 0
                    if noise_rate:
                        record(journal, "noise_started", seconds=command["seconds"], rate_requested=noise_rate, chunk_bytes=len(noise_payload))
                elif op == "history":
                    output(b"\x1b[?1049l\x1b[H")
                    for block in range(command.get("blocks", 128)):
                        rows = []
                        for row in range(512):
                            number = history_serial + block * 512 + row
                            body = "".join(f"\x1b[38;2;{40+segment*20};{180-segment*10};220m" + "x" * 10 for segment in range(8))
                            rows.append((f"{number:08d}:" + body + "\x1b[0m\r\n").encode())
                        output(b"".join(rows))
                    history_serial += command.get("blocks", 128) * 512
                    output(b"\x1b[?1049h\x1b[2J\x1b[2;4H\x1b[33mREADY LIVE\x1b[0m\x1b[?2004h\x1b[5;9H")
                elif op == "exit":
                    output(b"\x1b[8;1HFINAL")
                    return command["code"]
                elif op == "reset_input":
                    buffer = b""
                record(journal, "command", op=op)
            if 0 not in ready:
                continue
            data = os.read(0, 65536)
            if not data:
                return 0
            record(journal, "stdin", bytes=base64.b64encode(data).decode())
            buffer += data
            buffer = re.sub(rb"\x1b\[[0-9;?]*R", b"", buffer)
            while b"\r" in buffer or b"\n" in buffer:
                end = min(pos for pos in (buffer.find(b"\r"), buffer.find(b"\n")) if pos >= 0)
                line, buffer = buffer[:end], buffer[end + 1:]
                if line.startswith(b"HUMAN:"):
                    record(journal, "accepted", text=line.decode())
    finally:
        child.terminate()
        child.wait(timeout=5)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--heartbeat", type=Path)
    parser.add_argument("--kind", default="agent")
    parser.add_argument("--journal", type=Path)
    args, _ = parser.parse_known_args()
    if args.heartbeat:
        heartbeat(args.heartbeat)
    else:
        raise SystemExit(agent(args))
