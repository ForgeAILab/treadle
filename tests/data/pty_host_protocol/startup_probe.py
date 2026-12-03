"""Capture fixture-only blocked-thread samples during the 24-tenant startup path."""
import argparse
import json
from pathlib import Path
import sys

sys.dont_write_bytecode = True
from diagnose import TimedMachine
import measure
from upgrade import read_json


class Machine(TimedMachine):
    def environment(self):
        return dict(super().environment(), TREADLE_FIXTURE_SYNC_STACKS="1")


def run(artifacts, output):
    names = ["one"] + [f"p{n}" for n in range(1, 24)]
    machine = Machine(artifacts, repos=names)
    result = {"artifacts": artifacts, "starts": []}
    (machine.home / "run/fixture-profile-enable").write_text("1")
    try:
        for n in range(12):
            machine.phase = f"startup_a_{n}"
            identity = measure.start(machine, names[n], "agent")
            result["starts"].append({"index": n, "ms": identity["start_ms"]})
            print(n, round(identity["start_ms"], 2), flush=True)
        handoff = machine.detach()
        machine.attach("b", handoff)
        for n in range(12, 24):
            machine.phase = f"startup_b_{n}"
            identity = measure.start(machine, names[n], "agent")
            result["starts"].append({"index": n, "ms": identity["start_ms"]})
            print(n, round(identity["start_ms"], 2), flush=True)
    finally:
        try:
            result["requests"] = machine.timings
            result["traces"] = [json.loads(line) for path in (machine.home / "run").glob("**/fixture-profile-*/trace.jsonl")
                                for line in path.read_text().splitlines() if line.endswith("}")]
            output.write_text(json.dumps(result, indent=2) + "\n")
        finally:
            machine.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--artifacts", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    run(read_json(args.artifacts), args.output)
