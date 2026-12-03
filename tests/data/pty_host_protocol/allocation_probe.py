"""Grow one shell's history in fixed steps and measure checkpoint allocation cost."""
import argparse
import json
from pathlib import Path
import sys
import time

sys.dont_write_bytecode = True
from diagnose import Sampler, TimedMachine
import measure
from upgrade import WebSocket, journal, read_json, until


def run(artifacts, output):
    machine = TimedMachine(artifacts, build="b", repos=("one",))
    sampler = Sampler(machine)
    result = dict(artifacts=artifacts, rows=[])

    def allocation():
        values = []
        for directory in (machine.home / "run").glob("**/fixture-profile-*"):
            if not directory.is_dir():
                continue
            token = str(time.monotonic_ns())
            temporary = directory / "command.tmp"
            temporary.write_text(json.dumps(dict(id=token, relieve=False)))
            temporary.replace(directory / "command.json")
            reply = directory / "reply.json"
            until(lambda: reply.exists() and read_json(reply)["id"]==token, label="allocation counters")
            values.append(read_json(reply))
        return values

    try:
        (machine.home / "run/fixture-profile-enable").write_text("1")
        # Start a profiled replacement before creating the first host.
        handoff = machine.detach()
        machine.attach("b", handoff)
        machine.phase = "shell_start"
        identity = measure.start(machine, "one", "shell")
        for index in range(13):
            if index:
                machine.control(identity, "history", blocks=8)
                until(lambda: len([r for r in journal(identity["journal"])
                    if r["event"]=="command" and r.get("op")=="history"])==index,
                    seconds=60, label="incremental history")
            machine.phase = f"checkpoint_{index}"
            before = sampler.snapshot()
            began = time.monotonic_ns()
            viewer = WebSocket(machine.socket, f'/api/shells/{identity["target"]}/term', identity["project"])
            try:
                while True:
                    opcode, payload = viewer.receive()
                    if opcode==2:
                        size = len(payload)
                        del payload
                        break
            finally:
                viewer.close()
            elapsed = (time.monotonic_ns()-began)/1e6
            time.sleep(.1)
            result["rows"].append(dict(index=index, emitted_rows=index*4096,
                checkpoint_bytes=size, checkpoint_ms=elapsed, before=before,
                after=sampler.snapshot(), allocator=allocation()))
            output.write_text(json.dumps(result,indent=2)+'\n')
            print(index,size,{k:sum(p['rss'] for p in v) for k,v in result['rows'][-1]['after']['processes'].items()},flush=True)
    finally:
        try:
            result["requests"] = machine.timings
            output.write_text(json.dumps(result,indent=2)+'\n')
        finally:
            machine.close()


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--artifacts",type=Path,required=True)
    parser.add_argument("--output",type=Path,required=True)
    args=parser.parse_args()
    run(read_json(args.artifacts),args.output)
