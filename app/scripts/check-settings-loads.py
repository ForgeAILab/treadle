#!/usr/bin/env python3
"""Launch isolated Review settings fixtures and check their load logs.

From app/: python3 scripts/check-settings-loads.py
Build the app and daemon first. Override them with --app and --daemon.
Logs and summary.json are retained under /tmp; fixture projects are removed.
"""

import argparse
from collections import Counter
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time


def events_from(log):
    return [
        json.loads(line.split("settings-load ", 1)[1])
        for line in log.splitlines()
        if "settings-load " in line
    ]


def assess(events, limit_ms):
    starts = {e["generation"]: e for e in events if e["event"] == "start"}
    if not starts:
        return {"status": "no-start"}
    latest = max(
        [e["generation"] for e in events]
        + [e["details"]["next"] for e in events if e["event"] == "generation-change"]
    )
    result = {"generation": latest}
    finishes = {}
    for e in events:
        if e["event"] == "finish":
            finishes.setdefault(e["generation"], []).append(e)
    if latest not in starts or any(g not in finishes for g in starts):
        return dict(result, status="unfinished")
    if any(len(finishes[g]) != 1 for g in starts):
        return dict(result, status="duplicate-finish")
    current = [e for e in events if e["generation"] == latest]
    finish = finishes[latest][0]["details"]
    if finish["outcome"] != "loaded" or finish.get("error"):
        return dict(result, status="failed", error=finish.get("error"))
    expected = set(starts[latest]["details"]["parts"])
    applied = {e["details"]["part"] for e in current if e["event"] == "part-applied"}
    if finish["pending"] or finish.get("unfinished") or applied != expected:
        return dict(result, status="stuck-parts", pending=sorted(expected - applied))
    skills = [e for e in current if e["event"] == "skills-finish"]
    if not skills:
        return dict(result, status="unfinished-skills")
    if skills[-1]["details"].get("error"):
        return dict(result, status="failed-skills")
    elapsed = finish["elapsed_ms"]
    skills_ms = skills[-1]["ms"] - starts[latest]["ms"]
    if elapsed > limit_ms or skills_ms > limit_ms:
        return dict(result, status="too-slow", elapsed_ms=max(elapsed, skills_ms))
    return dict(result, status="loaded", elapsed_ms=max(elapsed, skills_ms))


def stop_fixture(process):
    # Each fixture owns a fresh process group, including its daemon supervisor.
    try:
        os.killpg(process.pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
    try:
        process.wait(timeout=5)
    except subprocess.TimeoutExpired:
        os.killpg(process.pid, signal.SIGKILL)
        process.wait(timeout=5)


def launch(app, daemon, seconds, output):
    output.mkdir()
    app_log = output / "app.log"
    with tempfile.TemporaryDirectory(prefix="treadle-settings-fixture.", dir="/tmp") as fixture:
        env = dict(os.environ, TREADLE_DEBUG_SETTINGS="1", TREADLE_BIN=str(daemon))
        env.pop("TREADLE_FIXTURE_RUN", None)
        with app_log.open("w") as log:
            process = subprocess.Popen(
                [str(app), "--fixture", fixture, "--screen", "settings", "--page", "review"],
                env=env, stdout=log, stderr=log, start_new_session=True,
            )
            try:
                deadline = time.monotonic() + seconds
                while process.poll() is None and time.monotonic() < deadline:
                    time.sleep(min(0.05, max(0, deadline - time.monotonic())))
                exited = process.poll()
                # Take the evidence before stopping the app, within the launch budget.
                contents = app_log.read_text(errors="replace")
            finally:
                stop_fixture(process)
        for daemon_log in Path(fixture).glob("*/daemon.log"):
            (output / "daemon.log").write_bytes(daemon_log.read_bytes())
    try:
        result = assess(events_from(contents), seconds * 1000)
    except (ValueError, KeyError, TypeError) as error:
        result = {"status": "invalid-log", "error": str(error)}
    if exited is not None:
        result = dict(result, status="app-exited", exit_code=exited)
    elif result["status"] == "no-start" and "Connection Invalid" in contents:
        result["status"] = "gui-unavailable"
    return dict(result, log=str(app_log))


def self_test():
    def event(name, generation=1, **details):
        return dict(event=name, generation=generation, ms=1, details=details)

    complete = [
        event("start", parts=["Config"], pending=1),
        event("part-applied", part="Config", pending=0),
        event("finish", outcome="loaded", pending=0, unfinished=[], elapsed_ms=1),
        event("skills-finish", error=None),
    ]
    assert assess(complete, 3000)["status"] == "loaded"
    assert assess([], 3000)["status"] == "no-start"
    assert assess(complete[:2], 3000)["status"] == "unfinished"
    assert assess(complete[:-1], 3000)["status"] == "unfinished-skills"
    assert assess(complete + [event("generation-change", next=2)], 3000)["status"] == "unfinished"
    assert assess(complete + [event("start", generation=2, parts=["Config"])], 3000)["status"] == "unfinished"
    assert assess([complete[0]] + complete[2:], 3000)["status"] == "stuck-parts"
    print("Log checker: 7 checks passed")


def main():
    app_dir = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, default=app_dir / "target/release/treadle-app")
    parser.add_argument("--daemon", type=Path, default=Path(os.environ.get(
        "TREADLE_BIN", app_dir.parent / "target/debug/treadle")))
    parser.add_argument("--runs", type=int, default=20)
    parser.add_argument("--seconds", type=float, default=3)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        self_test()
        return 0
    if args.runs < 1 or args.seconds <= 0:
        parser.error("--runs and --seconds must be positive")
    app, daemon = args.app.resolve(), args.daemon.resolve()
    if not app.is_file() or not daemon.is_file():
        parser.error("Build the app and daemon, or supply --app and --daemon")
    output = args.output or Path(tempfile.mkdtemp(prefix="treadle-settings-check.", dir="/tmp"))
    output.mkdir(parents=True, exist_ok=True)
    results = []
    for run in range(1, args.runs + 1):
        result = launch(app, daemon, args.seconds, output / f"run-{run:02}")
        results.append(dict(result, run=run))
        print(json.dumps(results[-1]), flush=True)
    summary = dict(runs=args.runs, seconds=args.seconds, counts=dict(Counter(
        r["status"] for r in results)), app=str(app), daemon=str(daemon), results=results)
    (output / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    print(f"Counts: {summary['counts']}; report: {output / 'summary.json'}", flush=True)
    return 0 if summary["counts"].get("loaded", 0) == args.runs else 1


if __name__ == "__main__":
    raise SystemExit(main())
