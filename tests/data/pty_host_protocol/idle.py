"""Quiet CPU/RPC attribution and unprofiled typing through disposable A/B hosts."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import socket
import struct
import sys
import threading
import time

sys.dont_write_bytecode = True

from diagnose import task
from measure import start
from upgrade import Machine, WebSocket, journal, read_json, until


class WireCounter:
    """Forward unchanged frames; count requests without enabling host profiling."""
    def __init__(self, manifest):
        self.path = Path(manifest["socket"])
        self.upstream = self.path.with_name("idle-upstream.sock")
        self.path.rename(self.upstream)
        self.listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.listener.bind(str(self.path))
        self.path.chmod(0o600)
        self.listener.listen()
        self.listener.settimeout(.1)
        self.lock = threading.Lock()
        self.count = 0
        self.by_terminal = {}
        self.pending = {}
        self.receipts = []
        self.connections = []
        self.threads = []
        self.errors = []
        self.stop = threading.Event()
        self.acceptor = threading.Thread(target=self.accept)
        self.acceptor.start()

    def accept(self):
        while not self.stop.is_set():
            try:
                client, _ = self.listener.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            host = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            host.connect(str(self.upstream))
            self.connections.extend([client, host])
            for source, target, outbound in [(client, host, True), (host, client, False)]:
                thread = threading.Thread(target=self.pump, args=(source, target, outbound))
                self.threads.append(thread)
                thread.start()

    def frame(self, frame, outbound):
        if frame[0] == 1:
            control = json.loads(frame[1:])
            body = control["body"]
            with self.lock:
                if outbound and control["type"] == "request" and body["command"]["op"] == "read_screen":
                    self.count += 1
                    terminal = body["command"]["target"]["terminal"]
                    self.by_terminal[terminal] = self.by_terminal.get(terminal, 0) + 1
                elif not outbound and control["type"] == "reply":
                    key = (body["key"]["epoch"], body["key"]["sequence"])
                    if key in self.pending:
                        assert body["result"] != "error", body
                        self.receipts.append((self.pending.pop(key), time.monotonic_ns()))
        elif outbound and frame[0] == 2:
            length, = struct.unpack(">I", frame[1:5])
            if frame[5 + length:] == b"k":
                context = json.loads(frame[5:5 + length])["context"]
                with self.lock:
                    self.pending[(context["epoch"], context["sequence"])] = time.monotonic_ns()

    def pump(self, source, target, outbound):
        data = bytearray()
        try:
            while chunk := source.recv(65536):
                data.extend(chunk)
                while len(data) >= 4:
                    length, = struct.unpack(">I", data[:4])
                    assert 0 < length <= 1024 * 1024
                    if len(data) < length + 4:
                        break
                    self.frame(data[4:4 + length], outbound)
                    del data[:4 + length]
                target.sendall(chunk)
        except (OSError, EOFError):
            pass
        except BaseException as error:
            self.errors.append(repr(error))
        finally:
            try:
                target.shutdown(socket.SHUT_WR)
            except OSError:
                pass

    def close(self):
        self.stop.set()
        self.listener.close()
        self.acceptor.join(timeout=2)
        for connection in self.connections:
            try:
                connection.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            connection.close()
        for thread in self.threads:
            thread.join(timeout=2)


class MeasuredMachine(Machine):
    def __init__(self, *args, profile=False, **kwargs):
        self.profile = profile
        super().__init__(*args, **kwargs)

    def environment(self):
        if self.profile:
            run = self.home / "run"
            run.mkdir(mode=0o700, exist_ok=True)
            (run / "fixture-profile-enable").write_text("1")
        return super().environment()


def distribution(values):
    ordered = sorted(values)
    median = (ordered[(len(values) - 1) // 2] + ordered[len(values) // 2]) / 2
    return dict(count=len(values), median_ms=median,
                p95_ms=ordered[math.ceil(len(values) * .95) - 1], max_ms=max(values), raw_ms=values)


def typing(machine, proxies, keys):
    identity = machine.identities[-1]
    viewer = WebSocket(machine.socket, f'/api/tasks/{identity["target"]}/term', identity["project"])
    until(lambda: viewer.receive()[0] == 2, label="typing checkpoint")
    viewer.socket.settimeout(None)
    stopped = threading.Event()
    def drain():
        while not stopped.is_set():
            try:
                viewer.receive()
            except (OSError, EOFError, AssertionError):
                return
    reader = threading.Thread(target=drain)
    reader.start()
    result = {}
    try:
        for phase in ["quiet", "busy"]:
            if phase == "busy":
                for agent in machine.identities:
                    machine.control(agent, "noise", seconds=12, bytes_per_second=1024 * 1024)
                for agent in machine.identities:
                    until(lambda: any(row["event"] == "noise_started" for row in journal(agent["journal"])), label="busy output starts")
            sent = []
            previous = sum(len(proxy.receipts) for proxy in proxies)
            for _ in range(keys):
                packet = viewer.packet(json.dumps({"type": "input", "data": "k"}))
                sent.append(time.monotonic_ns())
                viewer.socket.sendall(packet)
                time.sleep(.05)
            until(lambda: sum(len(proxy.receipts) for proxy in proxies) == previous + keys, label="native typing receipts")
            receipts = sorted(pair for proxy in proxies for pair in proxy.receipts)[previous:]
            native = [(receipt[1] - began) / 1e6 for began, receipt in zip(sent, receipts)]
            http = []
            for _ in range(keys):
                began = time.monotonic_ns()
                machine.api("POST", f'/api/terminals/{identity["target"]}/input',
                            dict(text="h", enter=False, force=True, typed=True), identity["project"])
                http.append((time.monotonic_ns() - began) / 1e6)
                time.sleep(.05)
            result[phase] = dict(native_to_host_receipt=distribution(native), http_receipt=distribution(http))
        for agent in machine.identities:
            until(lambda: any(row["event"] == "noise_finished" for row in journal(agent["journal"])), seconds=30, label="busy output finishes")
        return result
    finally:
        stopped.set()
        viewer.socket.shutdown(socket.SHUT_RDWR)
        viewer.close()
        reader.join(timeout=2)


def run(artifacts, count, seconds, profile=False, keys=0):
    names = ["one"] + [f"p{index}" for index in range(1, count)]
    machine = MeasuredMachine(artifacts, repos=names, profile=profile)
    proxies = []
    try:
        split = max(1, count // 2)
        for name in names[:split]:
            start(machine, name, "agent")
        machine.attach("b", machine.detach())
        for name in names[split:]:
            start(machine, name, "agent")
        handoff = machine.detach()
        manifests = [read_json(path) for path in (machine.home / "run/pty-hosts").glob("*/host.json")]
        proxies = [WireCounter(manifest) for manifest in manifests]
        machine.attach("b", handoff)
        time.sleep(3)
        roles = dict(server=[machine.servers[-1].pid], hosts=[manifest["pid"] for manifest in manifests])
        before = {role: [task(pid) for pid in pids] for role, pids in roles.items()}
        reads = sum(proxy.count for proxy in proxies)
        began = time.monotonic_ns()
        time.sleep(seconds)
        elapsed = (time.monotonic_ns() - began) / 1e9
        after = {role: [task(pid) for pid in pids] for role, pids in roles.items()}
        reads = sum(proxy.count for proxy in proxies) - reads
        cpu = {role: 100 * sum(end["cpu_ns"] - first["cpu_ns"] for first, end in zip(before[role], after[role])) / (elapsed * 1e9) for role in roles}
        row = dict(agents=count, profiled=profile, seconds=elapsed, server_cpu_percent=cpu["server"],
                   host_cpu_percent=cpu["hosts"], combined_cpu_percent=sum(cpu.values()),
                   read_screen_requests=reads, read_screen_per_second=reads / elapsed,
                   read_screen_per_agent_second=reads / elapsed / count, hosts=len(manifests),
                   process_before=before, process_after=after)
        if keys:
            row["typing"] = typing(machine, proxies, keys)
        assert all(not proxy.errors for proxy in proxies), [proxy.errors for proxy in proxies]
        return row
    finally:
        try:
            machine.close()
        finally:
            for proxy in proxies:
                proxy.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--artifacts", required=True, type=Path)
    parser.add_argument("--baseline-artifacts", type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--seconds", type=float, default=12)
    parser.add_argument("--counts", default="1,6,24")
    parser.add_argument("--keys", type=int, default=40)
    parser.add_argument("--baseline-profile", action="store_true")
    args = parser.parse_args()
    result = dict(schema=1, platform=platform.platform(), cpu_count=os.cpu_count(),
                  harness_sha256=hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
                  note="Mach ticks converted to ns. CPU excludes proxy/driver and producers. Wire proxy counts unchanged protocol frames; private server/host profiling is off except explicitly marked baseline rows. Native latency ends at the proxy receiving the host receipt; HTTP latency includes the full server response.", rows=[])
    cases = [("optimized", args.artifacts, False)]
    if args.baseline_artifacts:
        cases.insert(0, ("b7_unprofiled", args.baseline_artifacts, False))
        if args.baseline_profile:
            cases.insert(1, ("b7_profiled", args.baseline_artifacts, True))
    for name, path, profile in cases:
        artifacts = read_json(path)
        result.setdefault("builds", {})[name] = artifacts["builds"]
        for count in map(int, args.counts.split(",")):
            row = run(artifacts, count, args.seconds, profile, args.keys if name == "optimized" else 0)
            row["case"] = name
            result["rows"].append(row)
            args.output.write_text(json.dumps(result, indent=2) + "\n")
            print(json.dumps(row), flush=True)


if __name__ == "__main__":
    main()
