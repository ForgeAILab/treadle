#!/usr/bin/env python3
"""Capture the composed areas with simctl on a caller-owned booted simulator."""
import argparse
from pathlib import Path
import subprocess
import tempfile
import uuid

parser = argparse.ArgumentParser()
parser.add_argument("--device", required=True, type=lambda value: str(uuid.UUID(value)).upper())
args = parser.parse_args()
ios = Path(__file__).resolve().parents[1]
captures = Path(tempfile.mkdtemp(prefix="treadle-i4-evidence-", dir="/private/tmp"))
build = ios / ".build"
build.mkdir(exist_ok=True)
allowed = {area + "-" + theme + "-large" for area in ("workspaces", "inbox", "merge", "terminal")
           for theme in ("dark", "light")}
command = ["xcodebuild", "-project", str(ios / "Treadle.xcodeproj"), "-scheme", "Treadle",
           "-destination", "platform=iOS Simulator,id=" + args.device,
           "-derivedDataPath", str(build / "DerivedData"),
           "-collect-test-diagnostics", "never",
           "CODE_SIGNING_ALLOWED=YES", "CODE_SIGN_IDENTITY=-", "DEVELOPMENT_TEAM=",
           "-parallel-testing-enabled", "NO", "test"]
print("Captures:", captures, flush=True)
original = subprocess.check_output(["xcrun", "simctl", "ui", args.device, "appearance"], text=True).strip().lower()
with (build / "integration-capture.log").open("w") as log:
    try:
        for theme in ("dark", "light"):
            subprocess.run(["xcrun", "simctl", "ui", args.device, "appearance", theme], check=True)
            tests = ["-only-testing:TreadleUITests/IntegrationUITests/testIntegratedAreas" + theme.title()]
            if theme == "light":
                tests.append("-only-testing:TreadleUITests/IntegrationUITests/testProjectFilterAndNeedEntry")
            process = subprocess.Popen(command + tests, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            try:
                for line in process.stdout:
                    log.write(line)
                    log.flush()
                    if line.startswith("I4_CAPTURE "):
                        name = line.strip().split(" ", 1)[1]
                        if name in allowed:
                            subprocess.run(["xcrun", "simctl", "io", args.device, "screenshot", str(captures / (name + ".png"))],
                                           check=True, stdout=log, stderr=log)
                result = process.wait()
                if result:
                    raise SystemExit(result)
            finally:
                if process.poll() is None:
                    process.terminate()
                    try:
                        process.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()
        if {p.stem for p in captures.glob("*.png")} != allowed:
            raise SystemExit("Missing composed captures; inspect integration-capture.log")
    finally:
        if original in ("light", "dark"):
            subprocess.run(["xcrun", "simctl", "ui", args.device, "appearance", original], check=True)
print("All eight captures produced. Inspect them before copying into the delivery record.")
