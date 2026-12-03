"""Attribute the upgrade fixture's process memory and request latency."""
import argparse
import base64
import ctypes
import hashlib
import json
import os
from pathlib import Path
import shlex
import socket
import subprocess
import sys
import threading
import time

sys.dont_write_bytecode = True
import measure
from upgrade import Machine, accepted, journal, read_json, until


class MachTimebase(ctypes.Structure):
    _fields_ = [("numerator", ctypes.c_uint32), ("denominator", ctypes.c_uint32)]


_timebase = MachTimebase()
assert ctypes.CDLL("/usr/lib/libSystem.B.dylib").mach_timebase_info(ctypes.byref(_timebase)) == 0


def task(pid):
    data = ctypes.create_string_buffer(96)
    library = ctypes.CDLL("/usr/lib/libproc.dylib")
    if library.proc_pidinfo(pid, 4, 0, data, len(data)) != len(data):
        return None
    return {"pid": pid, "rss": int.from_bytes(data.raw[8:16], sys.byteorder),
            "cpu_ns": (int.from_bytes(data.raw[16:24], sys.byteorder) + int.from_bytes(data.raw[24:32], sys.byteorder)) * _timebase.numerator // _timebase.denominator}


class TimedMachine(Machine):
    def __init__(self, *args, **kwargs):
        self.timings = []
        self.phase = "construct"
        super().__init__(*args, **kwargs)

    def environment(self):
        values = super().environment()
        if os.environ.get("TREADLE_FIXTURE_INPUT_STACKS"):
            values.update(TREADLE_FIXTURE_SYNC_STACKS="1", TREADLE_FIXTURE_INPUT_STACKS="1")
        return values

    def api(self, method, path, body=None, project=None, expected=200):
        began = time.monotonic_ns()
        try:
            return super().api(method, path, body, project, expected)
        finally:
            self.timings.append(dict(phase=self.phase, method=method, path=path,
                project=project, began=began, elapsed_ms=(time.monotonic_ns()-began)/1e6))


class Sampler:
    def __init__(self, machine):
        self.machine = machine
        self.samples = []
        self.stop = threading.Event()
        self.thread = threading.Thread(target=self.run)

    def snapshot(self):
        machine = self.machine
        pids = {"driver": [os.getpid()], "server": [machine.servers[-1].pid]}
        for path in (machine.home / "run/pty-hosts").glob("*/host.json"):
            value = read_json(path)
            version = machine.artifacts["builds"]["a"]["binaries"]["treadle-pty-host"]["version"].removeprefix("treadle-pty-host ")
            generation = "a" if value["build_id"] == version else "b"
            pids.setdefault("host_"+generation, []).append(value["pid"])
        pids["producers"] = [i["pid"] for i in list(machine.identities)]
        children = []
        for identity in list(machine.identities):
            path = identity["journal"].with_suffix(".tools") / "child.json"
            if path.exists():
                children.append(read_json(path)["pid"])
        pids["children"] = children
        return dict(at=time.monotonic_ns(), phase=machine.phase,
                    processes={role: [v for pid in ids if (v := task(pid))] for role, ids in pids.items()})

    def run(self):
        while not self.stop.wait(.1):
            try:
                sample = self.snapshot()
                sample["totals"] = {role: dict(rss=sum(p["rss"] for p in processes),
                    cpu_ns=sum(p["cpu_ns"] for p in processes), count=len(processes))
                    for role, processes in sample.pop("processes").items()}
                self.samples.append(sample)
            except (OSError, ValueError):
                pass

    def close(self):
        self.stop.set()
        self.thread.join()


def run(artifacts, output, count, workload, maps, profile, unblock, grouped, ws_probe, key_count=40, sustained=False, current_host=False):
    result = dict(schema=1, artifacts=artifacts, terminals=count, workload=workload,
                  phases=[], vmmap=[], timing_note="monotonic clocks; RSS/CPU sampled every 100 ms; task-info CPU Mach ticks converted to nanoseconds",
                  cpu_timebase=dict(numerator=_timebase.numerator, denominator=_timebase.denominator),
                  diagnostic_sha256=hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
                  clock_anchor=dict(monotonic_ns=time.monotonic_ns(), unix_ns=time.time_ns()))
    names = (["one", "two"][:count] if grouped else ["one"] + [f"p{n}" for n in range(1, count)])
    result["layout"] = "two_shared_workspaces" if grouped else "one_tenant_per_terminal"
    result["current_host_only"] = current_host
    began = time.monotonic_ns()
    machine = TimedMachine(artifacts, build="b" if current_host else "a", repos=names)
    sampler = keyboard = keyboard_reader = None
    keyboard_stop = threading.Event()
    original_socket = measure.WebSocket
    try:
        result["producer_sha256"] = hashlib.sha256(machine.script.read_bytes()).hexdigest()
        if grouped:
            for name in names:
                repo = machine.root / name
                wrapper = machine.root / f"agent-{name}"
                wrapper.write_text(f'#!/bin/sh\nexec {shlex.quote(sys.executable)} {shlex.quote(str(machine.script))} --journal "$PWD/.treadle/${{TREADLE_TASK:-root}}-agent.jsonl" "$@"\n')
                config_path = repo / ".treadle/config.json"
                config = read_json(config_path)
                config["max_workers"] = 100
                config_path.write_text(json.dumps(config))
        if profile:
            (machine.home / "run/fixture-profile-enable").write_text("1")
        if unblock:
            (machine.home / "run/fixture-profile-unblock").write_text("1")
        result["unblock"] = unblock
        result["construct_ms"] = (time.monotonic_ns()-began)/1e6
        sampler = Sampler(machine)
        sampler.thread.start()
        original_socket = measure.WebSocket

        class TimedSocket(original_socket):
            def __init__(self, path, route, project=None):
                began = time.monotonic_ns()
                super().__init__(path, route, project)
                machine.timings.append(dict(phase=machine.phase, method="WS_CONNECT", path=route,
                    began=began, elapsed_ms=(time.monotonic_ns()-began)/1e6))

            def receive(self):
                began = time.monotonic_ns()
                value = super().receive()
                machine.timings.append(dict(phase=machine.phase, method="WS_RECEIVE", path="checkpoint",
                    began=began, elapsed_ms=(time.monotonic_ns()-began)/1e6, bytes=len(value[1])))
                return value

        measure.WebSocket = TimedSocket
        projects = {}
        agents = {}
        keyboard = None
        keyboard_stop = threading.Event()
        keyboard_reader = None

        def keys(phase, number):
            for _ in range(number):
                packet = keyboard.packet(json.dumps({"type":"input","data":"k"}))
                began = time.monotonic_ns()
                keyboard.socket.sendall(packet)
                sent = time.monotonic_ns()
                result["keyboard"]["sends"].append(dict(phase=phase, at=began, sent=sent))
                time.sleep(.05)

        def start(index):
            kind = "agent" if workload == "agents" or index % 2 == 0 else "shell"
            if not grouped:
                return measure.start(machine, names[index], kind)
            began = time.monotonic_ns()
            name = names[(index if workload == "agents" else index // 2) % len(names)]
            repo = machine.root / name
            if name not in projects:
                projects[name] = machine.api("POST", "/api/projects", {"repo": str(repo)})["id"]
                machine.projects.append(projects[name])
            project = projects[name]
            if kind == "agent":
                if agents.get(name, 0) == 0:
                    machine.api("POST", "/api/tasks/root/dispatch", {"agent":"claude"}, project)
                    target = "root"
                else:
                    target = machine.api("POST", "/api/tasks/root/agents", {
                        "agent":"claude", "title":f"Profile agent {index}", "cols":91, "rows":27,
                        "force":True}, project)["id"]
                agents[name] = agents.get(name, 0) + 1
                path = repo / f".treadle/{target}-agent.jsonl"
            else:
                path = repo / f".treadle/shell-{index}.jsonl"
                command = "exec " + " ".join(shlex.quote(str(v)) for v in [sys.executable, machine.script,
                    "--kind", "shell", "--journal", path])
                target = machine.api("POST", "/api/tasks/root/shells", {
                    "command":command,"cols":91,"rows":27}, project)["id"]
            until(lambda: any(e["event"]=="launch" for e in journal(path)), label="grouped producer starts")
            identity = next(e for e in journal(path) if e["event"]=="launch")
            identity.update(journal=path,project=project,target=target)
            machine.identities.append(identity)
            until(lambda: path.with_suffix(".tools").joinpath("child.json").exists(), label="grouped descendant")
            until(lambda: "READY LIVE" in str(machine.screen(identity)), label="grouped paint")
            if kind == "agent":
                viewer = measure.WebSocket(machine.socket, f"/api/tasks/{target}/term", project)
                try:
                    until(lambda: viewer.receive()[0]==2, label="grouped checkpoint")
                    viewer.send(json.dumps({"type":"resize","cols":91,"rows":27}))
                    until(lambda: machine.screen(identity)["size"]=={"rows":27,"cols":91}, label="grouped grid")
                finally:
                    viewer.close()
            identity["start_ms"] = (time.monotonic_ns()-began)/1e6
            return identity

        def save():
            result["requests"] = machine.timings
            result["samples"] = sampler.samples
            output.write_text(json.dumps(result, indent=2)+"\n")

        def phase(name):
            machine.phase = name
            value = sampler.snapshot()
            result["phases"].append(value)
            print(name, {k: sum(p["rss"] for p in v) for k, v in value["processes"].items()}, flush=True)
            save()

        def vmmap(name):
            if not maps:
                return
            for role, processes in sampler.snapshot()["processes"].items():
                if role not in ("server", "host_a", "host_b"):
                    continue
                for process in processes:
                    path = output.with_suffix(f".{name}.{role}.{process['pid']}.vmmap.txt")
                    try:
                        inspected = subprocess.run(["vmmap", "-summary", str(process["pid"])], capture_output=True, text=True, timeout=30)
                        path.write_text(inspected.stdout+inspected.stderr)
                        result["vmmap"].append(dict(phase=name, role=role, pid=process["pid"], status=inspected.returncode, path=str(path)))
                    except (OSError, subprocess.TimeoutExpired) as error:
                        result["vmmap"].append(dict(phase=name, role=role, error=str(error)))

        def allocation(name, relieve=False):
            for directory in (machine.home / "run").glob("**/fixture-profile-*"):
                if not directory.is_dir():
                    continue
                token = str(time.monotonic_ns())
                temporary = directory / "command.tmp"
                temporary.write_text(json.dumps(dict(id=token, relieve=relieve)))
                temporary.replace(directory / "command.json")
                response = directory / "reply.json"
                until(lambda: response.exists() and read_json(response)["id"] == token, label="allocator probe")
                data = read_json(response)
                assert data.get("dropped_records", 0) == 0, data
                result.setdefault("allocator", []).append(dict(phase=name, relieve=relieve, **data))

        split = 0 if current_host else max(1, count//2)
        for n in range(split):
            machine.phase = f"startup_a_{n}"
            start(n)
        phase("before_swap")
        handoff = machine.detach()
        machine.attach("b", handoff)
        for n in range(split, count):
            machine.phase = f"startup_b_{n}"
            start(n)
        phase("quiet")
        result["starts"] = [dict(target=i["target"], project=i["project"], pid=i["pid"],
                                  start_ms=i["start_ms"]) for i in machine.identities]
        result["quiet_input_ms"] = [measure.human(machine, i, 1) for i in machine.identities]
        for identity in machine.identities:
            until(lambda: accepted(identity)==["HUMAN:1"], label="quiet acceptance")
        phase("quiet_accepted")
        if ws_probe:
            identity = next(i for i in machine.identities[split:]+machine.identities[:split] if i["kind"]=="agent")
            result["keyboard"] = dict(project=identity["project"], target=identity["target"],
                pid=identity["pid"], sends=[], errors=[], path="native WebSocket input", key="k without submit", quiet_count=key_count, noisy_count=key_count if sustained else 40)
            keyboard = measure.WebSocket(machine.socket, f'/api/tasks/{identity["target"]}/term', identity["project"])
            until(lambda: keyboard.receive()[0]==2, label="keyboard observer checkpoint")
            keyboard.socket.settimeout(None)
            def drain_keyboard():
                while not keyboard_stop.is_set():
                    try:
                        keyboard.receive()
                    except (OSError, AssertionError, EOFError) as error:
                        if not keyboard_stop.is_set():
                            result["keyboard"]["errors"].append(str(error))
                        return
            keyboard_reader = threading.Thread(target=drain_keyboard)
            keyboard_reader.start()
            machine.phase = "quiet_keyboard"
            keys("quiet", key_count)
            time.sleep(.1)
        machine.phase = "history_output"
        for identity in machine.identities:
            machine.control(identity, "history", blocks=128)
        if ws_probe:
            if sustained:
                for identity in machine.identities:
                    until(lambda: any(r["event"]=="command" and r.get("op")=="history" for r in journal(identity["journal"])), seconds=180, label="preload history before sustained input")
                phase("history_ready_before_noise")
                for identity in machine.identities:
                    machine.control(identity, "noise", seconds=max(6, key_count*.05+2), bytes_per_second=1024*1024)
                for identity in machine.identities:
                    until(lambda: any(r["event"]=="noise_started" for r in journal(identity["journal"])), label="sustained producer started")
                machine.phase = "sustained_keyboard"
            keys("noisy", key_count if sustained else 40)
            if sustained:
                phase("sustained_keyboard")
            keyboard_identity = next(i for i in machine.identities if i["pid"]==result["keyboard"]["pid"])
            until(lambda: sum(base64.b64decode(r["bytes"]).count(b'k') for r in journal(keyboard_identity["journal"])
                if r["event"]=="stdin")==key_count+(key_count if sustained else 40), seconds=180, label="all keyboard bytes read exactly once")
            machine.control(keyboard_identity, "reset_input")
            until(lambda: any(r["event"]=="command" and r.get("op")=="reset_input"
                for r in journal(keyboard_identity["journal"])), label="reset fake composer after keyboard probe")
        result["after_keyboard_http_ms" if ws_probe else "noisy_input_ms"] = [measure.human(machine, i, 2) for i in machine.identities]
        for identity in machine.identities:
            until(lambda: any(x["event"]=="command" and x.get("op")=="history" for x in journal(identity["journal"])), seconds=180, label="history emitted")
            until(lambda: accepted(identity)==["HUMAN:1","HUMAN:2"], seconds=180, label="noisy acceptance")
        if sustained:
            for identity in machine.identities:
                until(lambda: any(r["event"]=="noise_finished" for r in journal(identity["journal"])), seconds=180, label="sustained producer finished")
        phase("producer_finished_no_observer_read")
        allocation("before_observer")
        vmmap("before_observer")
        for identity in machine.identities:
            measure.live(machine, identity)
        phase("after_live_reads")
        for n in range(3):
            machine.phase = f"prepare_cancel_{n}"
            info = measure.records(machine)
            phase(f"after_prepare_cancel_{n}")
        result["history"] = info
        result["hosts"] = []
        for path in (machine.home / "run/pty-hosts").glob("*/host.json"):
            result["hosts"].append(dict(manifest=read_json(path), terminals=[read_json(p) for p in path.parent.glob("*.json") if p.stem in {r["target"]["terminal"] for r in info}]))
        vmmap("after_prepare")
        allocation("after_prepare")
        phase("before_pressure_relief")
        allocation("pressure_relief", True)
        phase("after_pressure_relief")
        time.sleep(1)
        phase("settled")
        result["producer_journals"] = [dict(target=i["target"], project=i["project"], pid=i["pid"], rows=journal(i["journal"])) for i in machine.identities]
        result["clock_anchor_end"] = dict(monotonic_ns=time.monotonic_ns(), unix_ns=time.time_ns())
    finally:
        keyboard_stop.set()
        if keyboard:
            try:
                keyboard.socket.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            keyboard.close()
        if keyboard_reader:
            keyboard_reader.join(timeout=2)
        try:
            if sampler:
                sampler.close()
            result["traces"] = []
            for path in (machine.home / "run").glob("**/fixture-profile-*/trace.jsonl"):
                for line in path.read_text().splitlines():
                    try:
                        result["traces"].append(json.loads(line))
                    except ValueError:
                        pass
            result["postprocess_driver"] = task(os.getpid())
            result["requests"] = machine.timings
            result["samples"] = sampler.samples if sampler else []
            output.write_text(json.dumps(result, indent=2)+"\n")
        finally:
            measure.WebSocket = original_socket
            machine.close()
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--artifacts", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--count", type=int, default=6)
    parser.add_argument("--workload", choices=["agents", "mixed"], default="mixed")
    parser.add_argument("--vmmap", action="store_true")
    parser.add_argument("--profile", action="store_true")
    parser.add_argument("--unblock", action="store_true")
    parser.add_argument("--grouped", action="store_true")
    parser.add_argument("--ws-probe", action="store_true")
    parser.add_argument("--keys", type=int, default=40)
    parser.add_argument("--sustained", action="store_true")
    parser.add_argument("--current-host", action="store_true", help="isolate current-host typing; use the scale driver for the two-generation one-terminal row")
    args = parser.parse_args()
    run(read_json(args.artifacts), args.output, args.count, args.workload, args.vmmap, args.profile, args.unblock, args.grouped, args.ws_probe, args.keys, args.sustained, args.current_host)
