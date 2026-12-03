"""Measure disposable host history/RSS with 1, 6 and 24 fake terminals."""
import sys
sys.dont_write_bytecode = True
import argparse
import ctypes
import hashlib
import json
import os
import pathlib
import platform
import secrets
import subprocess
import tempfile
import time
from process_probe import Peer, until

BUDGET = 64 * 1024 * 1024

AGENT = r"""
import os, sys, tty
tty.setraw(0)
i = int(sys.argv[1])
os.write(1, ("READY:%s" % i).encode())
while True:
    line = sys.stdin.buffer.readline()
    if not line: break
    if line.strip() == b"noise":
        for block in range(128):
            rows = []
            for row in range(512):
                number = block*512+row
                rows.append(("\x1b[38;2;120;180;220m%08d:" % number).encode() + b"x"*80+b"\x1b[0m\r\n")
            os.write(1, b"".join(rows))
        os.write(1, ("\x1b[?1049h\x1b[2;3H\x1b[31mLIVE:%s\x1b[?2004h" % i).encode())
"""


def rss(pids):
    if not pids:
        return 0
    if sys.platform == "darwin":
        library = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True)
        library.proc_pidinfo.argtypes = [ctypes.c_int, ctypes.c_int, ctypes.c_uint64, ctypes.c_void_p, ctypes.c_int]
        library.proc_pidinfo.restype = ctypes.c_int
        total = 0
        for pid in pids:
            # PROC_PIDTASKINFO: the second u64 is pti_resident_size in bytes.
            data = ctypes.create_string_buffer(96)
            count = library.proc_pidinfo(pid, 4, 0, data, ctypes.sizeof(data))
            if count != ctypes.sizeof(data):
                raise OSError(ctypes.get_errno(), "read fixture process RSS", pid)
            total += int.from_bytes(data.raw[8:16], sys.byteorder)
        return total
    result = subprocess.run(["/bin/ps", "-o", "rss=", "-p", ",".join(map(str, pids))],
                            capture_output=True, text=True, check=True)
    return sum(int(line) for line in result.stdout.splitlines())*1024


def run(binary, count, generations, single_kind="agent"):
    with tempfile.TemporaryDirectory(prefix="thm-", dir="/tmp") as temporary:
        root = pathlib.Path(temporary).resolve()
        processes, peers, logs = [], [], []
        try:
            for generation in range(generations):
                directory = root / ("host-%s" % generation)
                directory.mkdir(mode=0o700)
                fd = os.open(directory / "credential", os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
                with os.fdopen(fd, "w") as credential:
                    credential.write(secrets.token_hex(32))
                log = open(root / ("host-%s.log" % generation), "wb")
                logs.append(log)
                process = subprocess.Popen([
                    str(binary), "--directory", str(directory), "--machine", "measurement",
                    "--host", "host-%s" % generation,
                ], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=log,
                    env={"PATH":"/usr/bin:/bin"}, start_new_session=True)
                processes.append(process)
                until(lambda:(directory/"host.json").exists() or process.poll() is not None)
                assert process.poll() is None
                peer = Peer(directory, "measurement-driver")
                peers.append(peer)
                peer.rpc({"op":"configure","settings":{"scrollback_lines":100000}})
            terminals = []
            for index in range(count):
                peer = peers[index % generations]
                info = peer.rpc({
                    "op":"create", "nonce":"agent-%s"%index, "kind":single_kind if count == 1 else ("agent" if index % 2 == 0 else "shell"),
                    "owner":{"tenant":"measurement","workspace":"root"},
                    "launch":{
                        "program":sys.executable, "args":["-u","-c",AGENT,str(index)],"cwd":str(root),
                        "env":[["PATH","/usr/bin:/bin"]],"grid":{"rows":27,"cols":91},
                    },
                })
                terminals.append((peer,info))
            def lists():
                values = [peer.rpc({"op":"list"}) for peer in peers]
                records = [info for value in values for info in value["terminals"]]
                assert len(records) == count
                assert not any(value["errors"] for value in values), values
                assert all(info["history_bytes"] <= info["history_limit"] for info in records)
                assert sum(a["bytes"] for a in values[0]["history_allocations"]) <= BUDGET
                return records, values[0]["history_allocations"]
            expected = BUDGET if count > 1 or single_kind == "shell" else 1024*1024
            until(lambda:len(lists()[1])==count and sum(a["bytes"] for a in lists()[1])==expected)
            for peer,info in terminals:
                until(lambda: "READY:" in str(peer.rpc({"op":"read_screen","target":info["target"],"lines":100,"history":0})))
            time.sleep(.25)
            idle_records, allocations = lists()
            idle_host_rss = rss([p.pid for p in processes])
            idle_agents_rss = rss([info["pid"] for _,info in terminals])
            for peer,info in terminals:
                peer.input(info["target"],b"noise\n",0)
            for index,(peer,info) in enumerate(terminals):
                until(lambda:"LIVE:%s"%index in str(peer.rpc({"op":"read_screen","target":info["target"],"lines":100,"history":0})), seconds=180)
            time.sleep(.5)
            records, allocations = lists()
            for index,(peer,info) in enumerate(terminals):
                value = peer.rpc({"op":"read_screen","target":info["target"],"lines":100,"history":0})
                assert "LIVE:%s"%index in str(value["view"]["screen"]["lines"])
                assert value["view"]["screen"]["bracketed_paste"]
                assert value["info"]["pid"] == info["pid"]
            for info in records:
                if info["kind"] == "agent":
                    assert info["history_bytes"] <= 1024*1024
                    assert info["disk_history_bytes"] == 0
                assert info["disk_history_bytes"] <= 100*1024*1024
                assert info.get("history_error") is None, info
            disk_bytes = sum(info["disk_history_bytes"] for info in records)
            actual_disk_bytes = 0
            for peer, initial in terminals:
                info = next(i for i in records if i["target"] == initial["target"])
                files = list(root.glob("*/"+info["target"]["terminal"]+".history.zst"))
                assert len(files) <= 1
                if info["kind"] == "agent": assert not files
                actual_disk_bytes += sum(path.stat().st_size for path in files)
                if info["kind"] == "shell" and info["disk_history_bytes"]:
                    page = peer.rpc({"op":"read_history","target":info["target"],"before":0,"lines":50})
                    assert page["lines"] and page["has_more"], page
                    older = peer.rpc({"op":"read_history","target":info["target"],"before":page["before"],"lines":50})
                    assert older["before"] < page["before"], older
            assert actual_disk_bytes == disk_bytes
            retained = sum(info["history_bytes"] for info in records)
            assert retained <= BUDGET
            result={
                "terminals":count,"host_generations":generations,
                "agent_terminals":sum(i["kind"]=="agent" for i in records),
                "shell_terminals":sum(i["kind"]=="shell" for i in records),
                "on_disk_history_bytes":disk_bytes,
                "on_disk_file_bytes_verified":actual_disk_bytes,
                "per_terminal": [{k:i[k] for k in ("kind","history_bytes","history_limit","disk_history_bytes","disk_history_lines")} for i in records],
                "all_started":len(terminals)==count,"live_screens_and_modes_preserved":True,
                "history_budget_bytes":BUDGET,"retained_history_bytes":retained,
                "per_terminal_history_bytes_min":min(i["history_bytes"] for i in records),
                "per_terminal_history_bytes_max":max(i["history_bytes"] for i in records),
                "per_terminal_grant_bytes_min":min(a["bytes"] for a in allocations),
                "per_terminal_grant_bytes_max":max(a["bytes"] for a in allocations),
                "idle_host_rss_bytes":idle_host_rss,"noisy_host_rss_bytes":rss([p.pid for p in processes]),
                "idle_fake_agent_rss_bytes":idle_agents_rss,
                "noisy_fake_agent_rss_bytes":rss([info["pid"] for _,info in terminals]),
                "driver_rss_bytes":rss([os.getpid()]),
            }
            print(json.dumps(result),flush=True)
            return result
        finally:
            for peer in peers: peer.close()
            for process in processes:
                if process.poll() is None: process.terminate()
            for process in processes:
                try: process.wait(timeout=20)
                except subprocess.TimeoutExpired:
                    process.kill(); process.wait()
            for log in logs: log.close()


if __name__ == "__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("binary",type=pathlib.Path)
    parser.add_argument("--output",type=pathlib.Path,required=True)
    args=parser.parse_args()
    binary=args.binary.resolve()
    digest=hashlib.file_digest(open(binary,"rb"),"sha256").hexdigest()
    version=subprocess.run([str(binary),"--version"],capture_output=True,text=True,check=True).stdout.strip()
    results=[run(args.binary.resolve(),count,generations,kind)
             for count,generations,kind in [(1,1,"agent"),(1,1,"shell"),(6,1,"mixed"),(24,1,"mixed"),(24,2,"mixed")]]
    assert hashlib.file_digest(open(binary,"rb"),"sha256").hexdigest()==digest, "host executable changed during measurement"
    args.output.write_text(json.dumps({
        "history_budget_bytes":BUDGET,"agent_history_cap_bytes":1024*1024,"shell_disk_cap_bytes":100*1024*1024,"binary_sha256":digest,"host_version":version,
        "platform":platform.platform(),"measured_at_utc":time.strftime("%Y-%m-%dT%H:%M:%SZ",time.gmtime()),
        "measurement_scope":"Dedicated debug PTY host(s), Python RPC driver and fake Python agents; no native app panes or production machine server",
        "workload":"65536 styled 89-column rows per terminal, followed by a live alternate-screen marker with bracketed paste enabled; configured line ceiling 100000",
        "results":results,
    },indent=2)+"\n")
