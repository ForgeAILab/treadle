"""Integrated A/B history measurements; every PID and home is owned by this fixture."""
import argparse
import ctypes
import faulthandler
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import sys
import time

sys.dont_write_bytecode = True
from upgrade import Machine, Peer, WebSocket, accepted, journal, read_json, screen_payload, until

BUDGET = 64 * 1024 * 1024


def rss(pids):
    if sys.platform == "darwin":
        library = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True)
        total = 0
        for pid in pids:
            data = ctypes.create_string_buffer(96)
            assert library.proc_pidinfo(pid, 4, 0, data, len(data)) == len(data), pid
            total += int.from_bytes(data.raw[8:16], sys.byteorder)
        return total
    return sum(int(Path(f"/proc/{pid}/statm").read_text().split()[1]) * os.sysconf("SC_PAGE_SIZE") for pid in pids)


def components(machine):
    manifests = [read_json(path) for path in (machine.home / "run/pty-hosts").glob("*/host.json")]
    children = [read_json(i["journal"].with_suffix(".tools") / "child.json")["pid"] for i in machine.identities]
    result = dict(server=rss([machine.servers[-1].pid]), hosts=rss([m["pid"] for m in manifests]),
                  driver=rss([os.getpid()]), agents=rss([i["pid"] for i in machine.identities]),
                  heartbeat_children=rss(children), native_viewers=0)
    result["aggregate_control"] = result["server"] + result["hosts"] + result["driver"]
    return result


def records(machine):
    prepared = machine.api("POST", "/api/server/prepare-update")
    assert prepared["phase"] == "prepared", prepared
    captured = read_json(machine.home / "run/update.json")
    terminals = [info for cut in captured["hosts"] for info in cut["terminals"]]
    machine.api("DELETE", f'/api/server/update/{prepared["handoff_id"]}')
    return terminals


def start(machine, name, kind):
    began = time.monotonic_ns()
    repo = machine.root / name
    project = machine.api("POST", "/api/projects", {"repo": str(repo)})["id"]
    machine.projects.append(project)
    if kind == "agent":
        machine.api("POST", "/api/tasks/root/dispatch", {"agent": "claude"}, project)
        target = "root"
    else:
        target = machine.api("POST", "/api/tasks/root/shells", {
            "command": machine.command(repo, "shell"), "cols": 91, "rows": 27}, project)["id"]
    path = repo / f".treadle/{kind}.jsonl"
    until(lambda: any(e["event"] == "launch" for e in journal(path)), label="measured terminal starts")
    identity = next(e for e in journal(path) if e["event"] == "launch")
    identity.update(journal=path, project=project, target=target)
    machine.identities.append(identity)
    until(lambda: path.with_suffix(".tools").joinpath("child.json").exists(), label="measured descendant ready")
    until(lambda: "READY LIVE" in str(machine.screen(identity)), label="measured live paint")
    if kind == "agent":
        viewer = WebSocket(machine.socket, "/api/tasks/root/term", project)
        try:
            until(lambda: viewer.receive()[0] == 2, label="initial measurement checkpoint")
            viewer.send(json.dumps({"type": "resize", "cols": 91, "rows": 27}))
            until(lambda: machine.screen(identity)["size"] == {"rows": 27, "cols": 91}, label="canonical measurement grid")
        finally:
            viewer.close()
    identity["start_ms"] = (time.monotonic_ns() - began) / 1_000_000
    return identity


def human(machine, identity, number):
    began = time.monotonic_ns()
    machine.api("POST", f'/api/terminals/{identity["target"]}/input',
                {"text": f"HUMAN:{number}", "enter": False, "keys": ["enter"], "typed": True}, identity["project"])
    return (time.monotonic_ns() - began) / 1_000_000


def indices(page):
    return [int(match[1]) for line in page["lines"] if (match := re.match(r"^\s*(\d{8}):", line))]


def live(machine, identity):
    return screen_payload(machine.api("GET", f'/api/terminals/{identity["target"]}/screen?lines=1000&scrollback=0',
                                      project=identity["project"]))


def run(artifacts, count, workload):
    def progress(phase):
        print(f"measure {count} {workload}: {phase}", file=sys.stderr, flush=True)
    progress("starting")
    names = ["one"] + [f"p{n}" for n in range(1, count)]
    machine = Machine(artifacts, repos=names)
    peers = []
    try:
        split = max(1, count // 2)
        for n, name in enumerate(names[:split]):
            start(machine, name, "agent" if workload == "agents" or n % 2 == 0 else "shell")
        swap_started = time.monotonic_ns()
        handoff = machine.detach()
        machine.attach("b", handoff)
        swap_ms = (time.monotonic_ns() - swap_started) / 1_000_000
        for n in range(split, count):
            start(machine, names[n], "agent" if workload == "agents" or n % 2 == 0 else "shell")
        if count == 1:
            binary = artifacts["builds"]["b"]["binaries"]["treadle-pty-host"]["path"]
            launched = subprocess.run([binary, "--publish-and-launch", "--directory", str(machine.home / "run/pty-hosts"),
                "--machine", "machine", "--host", "measurement-empty-b"], env=machine.environment(), capture_output=True, text=True, check=True)
            until(lambda: (machine.home / "run/pty-hosts/measurement-empty-b/host.json").exists(), label="empty second generation")
        machine.assert_identity()
        progress("all terminals started; idle sample")
        before = {i["pid"]: live(machine, i) for i in machine.identities}
        idle_input = [human(machine, i, 1) for i in machine.identities]
        for i in machine.identities:
            until(lambda: accepted(i) == ["HUMAN:1"], label="idle human input accepted once")
        idle_info = records(machine)
        idle_rss = components(machine)
        progress("emitting noisy history")
        for i in machine.identities:
            machine.control(i, "history", blocks=128)
        noisy_input = [human(machine, i, 2) for i in machine.identities]
        for i in machine.identities:
            until(lambda: any(e["event"] == "command" and e["op"] == "history" for e in journal(i["journal"])),
                  seconds=180, label="noisy measurement completes")
            until(lambda: (view := live(machine, i))["modes"]["alternate_screen"] and "READY LIVE" in str(view),
                  seconds=180, label="last noisy paint reaches the owning model")
            until(lambda: accepted(i) == ["HUMAN:1", "HUMAN:2"], label="busy human input accepted once in order")
            assert live(machine, i) == before[i["pid"]], ("history trimming changed a live screen/cursor/mode", before[i["pid"]], live(machine, i))
        machine.assert_identity()
        progress("noisy history complete; budget sample")
        noisy_info = records(machine)
        expected = BUDGET if workload == "mixed" and count > 1 else count * 1024 * 1024
        until(lambda: sum(info["history_limit"] for info in records(machine)) == expected, label="shared history grants settle")
        noisy_info = records(machine)
        noisy_rss = components(machine)
        progress("checking history pages")
        assert len(noisy_info) == count
        assert sum(info["history_bytes"] for info in noisy_info) <= BUDGET
        assert sum(info["history_limit"] for info in noisy_info) <= BUDGET
        agents = [info for info in noisy_info if info["kind"] == "agent"]
        shells = [info for info in noisy_info if info["kind"] == "shell"]
        assert all(info["history_bytes"] <= 1024 * 1024 and info["disk_history_bytes"] == 0 for info in agents)
        if shells:
            assert max(info["history_limit"] for info in shells) - min(info["history_limit"] for info in shells) <= 1
            assert all(info["disk_history_bytes"] > 0 for info in shells), "mixed workload did not exercise shell overflow"
        disk_files = list((machine.home / "run/pty-hosts").glob("*/*.history.zst"))
        assert all(file.stat().st_size <= 100 * 1024 * 1024 for file in disk_files)
        handoff = machine.detach()
        by_target = {}
        for path in (machine.home / "run/pty-hosts").glob("*/host.json"):
            peer = Peer(path.parent, "measurement-pages", minor=1)
            peers.append(peer)
            for info in peer.rpc({"op": "list"})["terminals"]:
                by_target[info["target"]["terminal"]] = peer
        samples = []
        for info in noisy_info:
            peer = by_target[info["target"]["terminal"]]
            latest = peer.rpc(dict(op="read_history", target=info["target"], before=0, lines=100))
            memory_start = info["history_total_lines"] - info["history_lines"]
            head = peer.rpc(dict(op="read_history", target=info["target"], before=memory_start + 100, lines=100))
            first, last = indices(head), indices(latest)
            assert first and last and max(first) < min(last)
            if info["kind"] == "agent":
                assert min(first) > 0, "agent did not trim its oldest history"
            archive_first = None
            if info["kind"] == "shell":
                archive = peer.rpc(dict(op="read_history", target=info["target"], before=200, lines=200))
                archive_indices = indices(archive)
                assert archive_indices and min(archive_indices) == 0, "shell archive discarded its oldest rows below its disk cap"
                assert max(archive_indices) < min(first)
                archive_first = min(archive_indices)
            cut, frame = peer.snapshot(info["target"])
            assert b"READY LIVE" in frame and b"00065535:" in frame
            assert cut["info"]["pid"] == info["pid"]
            assert cut["checkpoint"]["cut"] >= info["sequence"]
            samples.append(dict(kind=info["kind"], pid=info["pid"], history_bytes=info["history_bytes"],
                history_limit=info["history_limit"], disk_history_bytes=info["disk_history_bytes"],
                history_total_lines=info["history_total_lines"], memory_first=min(first), memory_last=max(last),
                archive_first=archive_first, presentation_sha256=hashlib.sha256(frame).hexdigest()))
        for peer in peers:
            peer.close()
        machine.attach("b", handoff)
        machine.assert_identity()
        for i in machine.identities:
            assert live(machine, i) == before[i["pid"]]
        progress("verified; cleanup")
        return dict(terminals=count, workload=workload, generations=2, all_started=True, stable_identity=True,
            live_screens_unchanged=True, idle_history_bytes=sum(i["history_bytes"] for i in idle_info),
            noisy_history_bytes=sum(i["history_bytes"] for i in noisy_info),
            history_limit_bytes=sum(i["history_limit"] for i in noisy_info),
            disk_history_bytes=sum(i["disk_history_bytes"] for i in noisy_info),
            physical_disk_bytes=sum(file.stat().st_size for file in disk_files), idle_rss=idle_rss, noisy_rss=noisy_rss,
            startup_ms=[i["start_ms"] for i in machine.identities], handoff_ms=swap_ms,
            idle_input_ack_ms=idle_input, noisy_input_ack_ms=noisy_input, history_samples=samples)
    finally:
        for peer in peers:
            peer.close()
        machine.close()


def main():
    faulthandler.dump_traceback_later(90, repeat=True)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--artifacts", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--counts", default="1,6,24")
    args = parser.parse_args()
    artifacts = read_json(args.artifacts)
    result = dict(schema=1, platform=platform.platform(), cpu_count=os.cpu_count(), native_panes=0,
        rss_note="Sum of per-process RSS; shared resident pages are counted per process. Control aggregate is server + hosts + Python driver, excluding agents and heartbeat children.",
        builds=artifacts["builds"], input_fingerprint=artifacts.get("input_fingerprint"), rows=[])
    for count in map(int, args.counts.split(",")):
        for workload in (["agents"] if count == 1 else ["agents", "mixed"]):
            row = run(artifacts, count, workload)
            result["rows"].append(row)
            args.output.write_text(json.dumps(result, indent=2) + "\n")
            print(json.dumps({k: row[k] for k in ("terminals", "workload", "noisy_history_bytes", "physical_disk_bytes", "noisy_rss")}), flush=True)


if __name__ == "__main__":
    main()
