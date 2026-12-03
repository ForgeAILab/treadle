#!/usr/bin/env python3
"""Exercise exit propagation and install ordering using local command doubles."""
import contextlib
import json
import os
from pathlib import Path
import plistlib
import re
import signal
import subprocess
import shutil
import tempfile
import uuid

ios = Path(__file__).resolve().parents[1]
(ios / ".build").mkdir(exist_ok=True)
with tempfile.TemporaryDirectory(prefix="script-tests.", dir=ios / ".build") as directory:
    root = Path(directory)
    isolated_ios = root / "project" / "ios"
    (isolated_ios / "scripts").mkdir(parents=True)
    (isolated_ios / ".build").mkdir()
    (isolated_ios.parent / "docs").symlink_to(ios.parent / "docs", target_is_directory=True)
    (isolated_ios / "Fixtures").symlink_to(ios / "Fixtures", target_is_directory=True)
    for name in ("check.sh", "install-iphone.sh", "build-product.py"):
        shutil.copy2(ios / "scripts" / name, isolated_ios / "scripts" / name)
    binary = root / "bin"
    binary.mkdir()
    app = root / "Built Products" / "Unique.app"
    app.mkdir(parents=True)
    with open(app / "Info.plist", "wb") as info:
        plistlib.dump({"NSAppTransportSecurity": {"NSAllowsArbitraryLoads": True}}, info)
    log = root / "commands.jsonl"
    fake = '''#!/usr/bin/env python3
import json, os, pathlib, sys
args = sys.argv[1:]
name = pathlib.Path(sys.argv[0]).name
with open(os.environ["MOCK_LOG"], "a") as log:
    log.write(json.dumps([name] + args) + "\\n")
if name == "xcodebuild":
    if "-version" in args: print("Xcode test double")
    elif "-showBuildSettings" in args:
        app = pathlib.Path(os.environ["MOCK_APP"])
        print(json.dumps([{"target":"Treadle", "buildSettings":{
            "BUILT_PRODUCTS_DIR":str(app.parent), "FULL_PRODUCT_NAME":app.name,
            "PRODUCT_BUNDLE_IDENTIFIER":"test.unique.bundle"}}]))
    elif "test" in args: sys.exit(int(os.environ.get("MOCK_TEST_STATUS", 0)))
    elif "build" in args: sys.exit(int(os.environ.get("MOCK_BUILD_STATUS", 0)))
elif args[:3] == ["simctl", "list", "runtimes"]:
    status = int(os.environ.get("MOCK_SIM_STATUS", 0))
    if status: sys.exit(status)
    runtime = {"version":"18.6", "platform":"iOS", "isAvailable":True,
        "identifier":"test.runtime", "name":"Test iOS", "supportedDeviceTypes":[{
        "productFamily":"iPhone", "name":"Test iPhone", "identifier":"test.phone"}]}
    print(json.dumps({"runtimes": [] if os.environ.get("MOCK_NO_RUNTIME") else [runtime]}))
elif args[:3] == ["simctl", "list", "devices"]:
    print(json.dumps({"devices": {"test.runtime": json.loads(os.environ.get("MOCK_DEVICES", "[]"))}}))
elif args[:2] == ["simctl", "create"]: print("AA000000-0000-4000-8000-000000000001")
elif args[:2] == ["simctl", "delete"] and args[2] == os.environ.get("MOCK_DELETE_FAIL"): sys.exit(1)
elif args[:2] == ["simctl", "io"]:
    status = int(os.environ.get("MOCK_SCREEN_STATUS", 0))
    if status: sys.exit(status)
    path = pathlib.Path(args[-1])
    assert str(path).startswith("/private/tmp/treadle-ios.")
    path.write_bytes(b"test image")
elif args[:4] == ["devicectl", "device", "info", "details"]:
    sys.exit(int(os.environ.get("MOCK_DEVICE_STATUS", 0)))
'''
    # Other worktrees run real checks on this machine; the sweep sees only this test's processes.
    ps = '''#!/usr/bin/env python3
import os, subprocess, sys
listing = subprocess.run(["/bin/ps", *sys.argv[1:]], capture_output=True, text=True)
sys.stdout.write("".join(line for line in listing.stdout.splitlines(True) if os.environ["MOCK_PS_SCOPE"] in line))
sys.exit(listing.returncode)
'''
    for name, text in (("xcodebuild", fake), ("xcrun", fake), ("ps", ps)):
        path = binary / name
        path.write_text(text)
        path.chmod(0o755)
    # A `treadle check` run passes its own change scope; these cases set their own.
    inherited = {k: v for k, v in os.environ.items() if not k.startswith(("GIT_", "TREADLE_"))}
    env = dict(inherited, PATH=str(binary) + os.pathsep + os.environ["PATH"], MOCK_APP=str(app), MOCK_LOG=str(log), MOCK_PS_SCOPE=str(root))

    def run(script, arguments=(), **overrides):
        log.write_text("")
        # An override of None unsets that variable.
        scope = {k: v for k, v in dict(env, **overrides).items() if v is not None}
        process = subprocess.Popen(["bash", str(isolated_ios / "scripts" / script), *arguments], env=scope,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        stdout, stderr = process.communicate()
        result = subprocess.CompletedProcess(process.args, process.returncode, stdout, stderr)
        result.pid = process.pid
        commands = [json.loads(line) for line in log.read_text().splitlines()]
        return result, commands

    result, commands = run("check.sh", MOCK_SIM_STATUS="72")
    assert result.returncode == 72, result.stderr
    assert not any("test" in c for c in commands)
    result, commands = run("check.sh", MOCK_NO_RUNTIME="1")
    assert result.returncode != 0 and not any("create" in c for c in commands)
    result, commands = run("check.sh", MOCK_TEST_STATUS="73")
    assert result.returncode == 73, result.stderr
    assert sum(c[0] == "xcodebuild" and "test" in c for c in commands) == 1
    assert any(c[1:3] == ["simctl", "delete"] for c in commands)
    result, commands = run("check.sh", MOCK_SCREEN_STATUS="74")
    assert result.returncode == 74, result.stderr
    result, commands = run("check.sh")
    assert result.returncode == 0, result.stderr
    assert sum(c[0] == "xcodebuild" and "test" in c for c in commands) == 1
    assert sum(c[1:3] == ["simctl", "io"] for c in commands) == 2
    assert all(c[3] == "AA000000-0000-4000-8000-000000000001" for c in commands if c[1:3] in (["simctl", "shutdown"], ["simctl", "delete"]))

    # Leftover sweep: a check killed by SIGKILL never runs its EXIT trap, so its simulator stays.
    removal = (["simctl", "shutdown"], ["simctl", "delete"])
    def device(name, number):
        return {"name": name, "udid": f"BB000000-0000-4000-8000-{number:012}", "state": "Booted", "isAvailable": True}
    def check_name(pid=None):
        return "Treadle-check-" + ("" if pid is None else f"{pid}-") + str(uuid.uuid4()).upper()
    def swept(devices, **overrides):
        result, commands = run("check.sh", **dict(dict(MOCK_DEVICES=json.dumps(devices)), **overrides))
        assert result.returncode == 0, result.stderr
        assert "Mobile suite and captures passed" in result.stdout, result.stdout
        return result, commands
    def removed(result, commands, entry):
        create = next(i for i, c in enumerate(commands) if c[1:3] == ["simctl", "create"])
        steps = [(i, c[2]) for i, c in enumerate(commands) if c[1:3] in removal and c[3] == entry["udid"]]
        assert [step for _, step in steps] == ["shutdown", "delete"] and all(i < create for i, _ in steps), commands
        assert result.stdout.count(f"Removed leftover simulator {entry['name']} ({entry['udid']})\n") == 1, result.stdout
    def kept(commands, entry):
        assert not any(c[1:3] in removal and c[3] == entry["udid"] for c in commands), commands
    live = root / "live"
    (live / "ios" / "scripts").mkdir(parents=True)
    for script in (live / "ios" / "scripts" / "check.sh", live / "idle.sh"):
        script.write_text("while :; do sleep 1; done\n")
    @contextlib.contextmanager
    def running(script):
        process = subprocess.Popen(["bash", str(script)], start_new_session=True)
        try:
            yield process.pid
        finally:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait()
    reaped = subprocess.Popen(["true"])
    reaped.wait()
    other = device("iPhone 16 Pro", 9)
    dead = device(check_name(reaped.pid), 1)
    legacy = device(check_name(), 2)

    result, commands = swept([dead, other])
    removed(result, commands, dead)
    kept(commands, other)
    create = next(c for c in commands if c[1:3] == ["simctl", "create"])
    assert re.fullmatch(rf"Treadle-check-{result.pid}-[0-9A-F]{{8}}(-[0-9A-F]{{4}}){{3}}-[0-9A-F]{{12}}", create[3]), create
    with running(live / "ios" / "scripts" / "check.sh") as check, running(live / "idle.sh") as idle:
        owned, reused = device(check_name(check), 3), device(check_name(idle), 4)
        result, commands = swept([owned, legacy, reused, other])
    kept(commands, owned)
    kept(commands, legacy)
    kept(commands, other)
    removed(result, commands, reused)
    result, commands = swept([legacy, other])
    removed(result, commands, legacy)
    kept(commands, other)
    result, commands = swept([dead], MOCK_DELETE_FAIL=dead["udid"])
    assert any(c[1:3] == ["simctl", "delete"] and c[3] == dead["udid"] for c in commands), commands
    assert "Removed leftover simulator" not in result.stdout, result.stdout
    warning = f"Warning: could not remove leftover simulator {dead['name']} ({dead['udid']})"
    assert [line for line in result.stderr.splitlines() if "leftover" in line] == [warning], result.stderr
    result, commands = swept([], MOCK_DEVICES="not json")
    assert "Warning: could not list leftover simulators" in result.stderr, result.stderr

    # Change scope: a DESIGN.md edit outside the status-marks table can't change an iOS result.
    project = isolated_ios.parent
    design = project / "app" / "DESIGN.md"
    design.parent.mkdir()
    table = "<!-- status-marks:start -->\n| Row | State |\n|---|---|\n| Project | working |\n<!-- status-marks:end -->\n"
    design.write_text("# Design\n\nProse.\n\n" + table + "\nMore prose.\n")
    git = ("git", "-C", str(project), "-c", "user.name=test", "-c", "user.email=test@example.invalid")
    subprocess.run([*git, "init", "-q"], env=inherited, check=True)
    subprocess.run([*git, "add", "app/DESIGN.md"], env=inherited, check=True)
    subprocess.run([*git, "commit", "-q", "-m", "base"], env=inherited, check=True)
    base = subprocess.run([*git, "rev-parse", "HEAD"], env=inherited, check=True, capture_output=True, text=True).stdout.strip()
    changed = root / "changed.files"
    skip_line = "iOS suite skipped: app/DESIGN.md changed outside the status-marks table"

    def scoped(text, paths, **overrides):
        design.write_text(text)
        changed.write_text("".join(path + "\n" for path in paths))
        return run("check.sh", **dict(dict(TREADLE_CHANGED_FILES=str(changed), TREADLE_CHECK_BASE=base, TREADLE_CHECK_KIND="worker"), **overrides))

    def full_suite(result, commands):
        assert result.returncode == 0, result.stderr
        assert skip_line not in result.stdout
        assert sum(c[0] == "xcodebuild" and "test" in c for c in commands) == 1

    prose = "# Design\n\nReworded prose.\n\n" + table + "\nMore prose, edited.\n"
    result, commands = scoped(prose, ["app/DESIGN.md", "src/daemon/merges/SPEC.md"])
    assert result.returncode == 0, result.stderr
    assert result.stdout.strip() == skip_line, result.stdout
    assert not commands, commands
    full_suite(*scoped("# Design\n\nProse.\n\n" + table.replace("working", "idle") + "\nMore prose.\n", ["app/DESIGN.md"]))
    full_suite(*scoped(prose.replace("<!-- status-marks:end -->", "<!-- status-marks:end  -->"), ["app/DESIGN.md"]))
    for path in ("ios/Sources/Shared/StatusMark.swift", "docs/mobile/status/merge-attention.json"):
        full_suite(*scoped(prose, ["app/DESIGN.md", path]))
    full_suite(*scoped(prose, ["app/DESIGN.md"], TREADLE_CHANGED_FILES=None))
    full_suite(*scoped(prose, ["app/DESIGN.md"], TREADLE_CHECK_BASE=None))
    full_suite(*scoped(prose, ["app/DESIGN.md"], TREADLE_CHECK_BASE="0" * 40))
    full_suite(*scoped(prose, [], TREADLE_CHECK_KIND="main"))
    full_suite(*run("check.sh"))

    args = ("--device", "MOCK-DEVICE", "--team", "ABCDE12345")
    result, commands = run("install-iphone.sh", args, MOCK_DEVICE_STATUS="69")
    assert result.returncode == 69 and not any("build" in c for c in commands)
    result, commands = run("install-iphone.sh", args, MOCK_BUILD_STATUS="75")
    assert result.returncode == 75 and not any("install" in c for c in commands)
    result, commands = run("install-iphone.sh", args)
    assert result.returncode == 0, result.stderr
    build = next(c for c in commands if c[0] == "xcodebuild" and "build" in c)
    assert "-allowProvisioningUpdates" in build and "-allowProvisioningDeviceRegistration" in build
    assert "CODE_SIGN_STYLE=Automatic" in build and "DEVELOPMENT_TEAM=ABCDE12345" in build
    install = next(c for c in commands if c[1:5] == ["devicectl", "device", "install", "app"])
    assert install[-1] == str(app) and install[-2] == "MOCK-DEVICE"
    assert commands.index(build) < commands.index(install)
    result, commands = run("install-iphone.sh", ("--device", "MOCK-DEVICE", "--team"))
    assert result.returncode == 2 and not commands
print("Script command-double checks passed: simulator access, runtime, single suite, exit status, capture path, cleanup, leftover simulator sweep, DESIGN.md change scope, signing and install ordering")
