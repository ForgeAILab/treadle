"""Condense a diagnostic capture without loading traces during RSS sampling."""
import argparse
import base64
import hashlib
import json
import math
from pathlib import Path
import statistics


def distribution(values):
    ordered = sorted(values)
    return {"count": len(values), "median": statistics.median(ordered),
            "p95": ordered[math.ceil(len(ordered) * .95) - 1], "max": max(ordered)} if ordered else None


def summarize(path):
    raw = path.read_bytes()
    data = json.loads(raw)
    result = {"raw_filename": path.name, "raw_sha256": hashlib.sha256(raw).hexdigest(),
              "artifacts": data["artifacts"], "diagnostic_sha256": data["diagnostic_sha256"],
              "producer_sha256": data.get("producer_sha256"), "terminals": data["terminals"],
              "workload": data["workload"], "layout": data["layout"], "unblock": data["unblock"],
              "current_host_only": data.get("current_host_only", False)}
    roles = {process["pid"]: role for phase in data["phases"]
             for role, processes in phase["processes"].items() for process in processes}
    result["phases"] = [{"phase": phase["phase"], "at": phase["at"],
        "rss_bytes": {role: sum(process["rss"] for process in processes)
                      for role, processes in phase["processes"].items()}} for phase in data["phases"]]
    samples = data["samples"]
    if samples:
        control = ("server", "host_a", "host_b", "driver")
        peak = max(samples, key=lambda row: sum(row["totals"].get(role, {}).get("rss", 0) for role in control))
        result["sampled_control_peak"] = {"at": peak["at"], "phase": peak["phase"],
            "rss_bytes": {role: value["rss"] for role, value in peak["totals"].items()}}
        result["sampled_peak_by_role_bytes"] = {role: max(row["totals"].get(role, {}).get("rss", 0) for row in samples)
            for role in {role for row in samples for role in row["totals"]}}
    result["startup_ms"] = [row["start_ms"] for row in data["starts"]]
    result["startup_summary_ms"] = distribution(result["startup_ms"])
    result["history_bytes"] = sum(row["history_bytes"] for row in data["history"])
    result["disk_history_bytes"] = sum(row["disk_history_bytes"] for row in data["history"])
    result["history"] = data["history"]
    result["hosts"] = [host["manifest"] for host in data["hosts"]]
    result["allocator"] = []
    for row in data.get("allocator", []):
        values = row["allocator"]
        native = values.get("native_regions_before", {})
        result["allocator"].append({"phase": row["phase"], "pid": row["pid"], "role": roles.get(row["pid"]),
            "before": values["before"], "released": values["released"],
            "physical_footprint": native.get("physical_footprint"),
            "selected_vm_tags": [tag for tag in native.get("tags", []) if tag["tag"] in (2, 3, 240)]})
    traces = data["traces"]
    result["spans_ms"] = {stage: distribution([row["elapsed_ns"] / 1e6 for row in traces if row["stage"] == stage])
        for stage in sorted({row["stage"] for row in traces if "elapsed_ns" in row})}
    result["lag_events"] = sum(row["stage"] == "facade_lag" for row in traces)
    result["slow_future_polls"] = sorted([row for row in traces if row["stage"] in ("route_poll", "machine_load_poll")],
        key=lambda row: row["elapsed_ns"], reverse=True)[:8]
    result["slow_requests"] = sorted(data["requests"], key=lambda row: row["elapsed_ms"], reverse=True)[:8]
    if "keyboard" in data:
        key = data["keyboard"]
        target = next(row["target"]["terminal"] for row in data["history"] if row["pid"] == key["pid"])
        inputs = sorted([row for row in traces if row["stage"] == "facade_input" and row.get("target") == target], key=lambda row: row["at_ns"])
        sends = key["sends"]
        assert len(inputs) == len(sends) + 2, (len(inputs), len(sends))
        assert not key["errors"], key["errors"]
        journal = next(row for row in data["producer_journals"] if row["pid"] == key["pid"])
        reads = [row["at"] for row in journal["rows"] if row["event"] == "stdin"
                 for _ in range(base64.b64decode(row["bytes"]).count(b"k"))]
        assert len(reads) == len(sends), (len(reads), len(sends))
        anchor, end = data["clock_anchor"], data["clock_anchor_end"]
        keyboard = {"pid": key["pid"], "terminal": target, "path": key["path"], "key": key["key"],
                    "bytes_read_once": len(reads), "errors": key["errors"],
                    "clock_drift_ms": ((end["unix_ns"] - anchor["unix_ns"]) - (end["monotonic_ns"] - anchor["monotonic_ns"])) / 1e6}
        for phase in ("quiet", "noisy"):
            pairs = [(span, send, read) for span, send, read in zip(inputs[1:-1], sends, reads) if send["phase"] == phase]
            receipt = [(span["at_ns"] - anchor["unix_ns"] + anchor["monotonic_ns"] + span["elapsed_ns"] - send["at"]) / 1e6 for span, send, _ in pairs]
            child = [(read - send["at"]) / 1e6 for _, send, read in pairs]
            keyboard[phase] = {"receipt_ms": receipt, "summary_ms": distribution(receipt),
                "producer_read_ms": child, "producer_read_summary_ms": distribution(child),
                "facade_ms": [span["elapsed_ns"] / 1e6 for span, _, _ in pairs]}
        keyboard["host_generation"] = next(("a" if host["manifest"]["build_id"] == data["artifacts"]["builds"]["a"]["binaries"]["treadle-pty-host"]["version"].removeprefix("treadle-pty-host ") else "b")
            for host in data["hosts"] if any(row.get("pid") == key["pid"] for row in host["terminals"]))
        result["keyboard"] = keyboard
        result["sustained_noise"] = []
        noisy_sends = [row["at"] for row in sends if row["phase"] == "noisy"]
        for journal in data["producer_journals"]:
            starts = [row for row in journal["rows"] if row["event"] == "noise_started"]
            finishes = [row for row in journal["rows"] if row["event"] == "noise_finished"]
            if starts:
                start, finish = starts[-1], finishes[-1]
                assert min(noisy_sends) >= start["at"] and max(noisy_sends) <= finish["at"], journal["pid"]
                result["sustained_noise"].append({"pid": journal["pid"], "started_at": start["at"], "finished_at": finish["at"],
                    "bytes": finish["bytes"], "bytes_per_second": finish["bytes"] * 1e9 / (finish["at"] - start["at"]),
                    "all_noisy_sends_inside_window": True})
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("capture", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    result = summarize(args.capture)
    args.output.write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps({"startup_ms": result["startup_summary_ms"],
        "keyboard": {phase: result.get("keyboard", {}).get(phase, {}).get("summary_ms") for phase in ("quiet", "noisy")}}, indent=2))
