#!/bin/bash
set -euo pipefail

ios_root=$(cd "$(dirname "$0")/.." && pwd)
repo_root=$(cd "$ios_root/.." && pwd)
build_root="$ios_root/.build"
mkdir -p "$build_root"
run_dir=$(mktemp -d "$build_root/check.XXXXXX")
evidence="$run_dir/evidence"
mkdir -p "$evidence"
simulator_id=""
capture_dir=""
cleanup() {
    result=$?
    trap - EXIT
    if [[ -n "$simulator_id" ]]; then
        # A failed boot/test may already have shut down this task-owned device.
        xcrun simctl shutdown "$simulator_id" >/dev/null 2>&1 || true
        if ! xcrun simctl delete "$simulator_id"; then
            [[ "$result" -ne 0 ]] || result=1
        fi
    fi
    if [[ -n "$capture_dir" ]]; then rm -rf "$capture_dir"; fi
    exit "$result"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# Only StatusMarkTests reads app/DESIGN.md, and only its status-marks block. A Treadle
# check whose change is a DESIGN.md edit outside that block skips the simulator.
# Anything uncertain (no scope, unreadable base, missing or repeated marker) runs the suite.
design_table_unchanged() {
    local start='<!-- status-marks:start -->' end='<!-- status-marks:end -->' copy file from to
    [[ -n "${TREADLE_CHANGED_FILES:-}" && -n "${TREADLE_CHECK_BASE:-}" ]] || return 1
    grep -qxF app/DESIGN.md "$TREADLE_CHANGED_FILES" 2>/dev/null || return 1
    if grep -qE '^(ios|docs/mobile)/' "$TREADLE_CHANGED_FILES"; then return 1; fi
    git -C "$repo_root" show "$TREADLE_CHECK_BASE:app/DESIGN.md" > "$run_dir/design.base" 2>/dev/null || return 1
    cp "$repo_root/app/DESIGN.md" "$run_dir/design.tree" 2>/dev/null || return 1
    for copy in base tree; do
        file="$run_dir/design.$copy"
        from=$(grep -nxF -- "$start" "$file" | cut -d: -f1)
        to=$(grep -nxF -- "$end" "$file" | cut -d: -f1)
        [[ "$from" =~ ^[0-9]+$ && "$to" =~ ^[0-9]+$ && "$from" -lt "$to" ]] || return 1
        sed -n "${from},${to}p" "$file" > "$file.table"
    done
    cmp -s "$run_dir/design.base.table" "$run_dir/design.tree.table"
}
if design_table_unchanged; then
    rm -rf "$run_dir"
    echo 'iOS suite skipped: app/DESIGN.md changed outside the status-marks table'
    exit 0
fi

command -v python3 >/dev/null
xcodebuild -version
diff -qr "$repo_root/docs/mobile" "$ios_root/Fixtures/mobile"
xcrun simctl list runtimes -j > "$run_dir/runtimes.json"
python3 - "$run_dir/runtimes.json" > "$run_dir/selection.txt" <<'PY'
import json, sys
with open(sys.argv[1]) as source:
    runtimes = json.load(source)["runtimes"]
def version(runtime):
    return tuple(int(part) for part in runtime["version"].split("."))
available = [r for r in runtimes if r.get("isAvailable") and r.get("platform") == "iOS" and version(r) >= (18,)]
if not available:
    raise SystemExit("No available iOS 18+ Simulator runtime; mobile check cannot be skipped")
runtime = max(available, key=version)
phones = [d for d in runtime["supportedDeviceTypes"] if d.get("productFamily") == "iPhone"]
if not phones:
    raise SystemExit("The selected runtime has no compatible iPhone device type")
print(runtime["identifier"])
print(phones[0]["identifier"])
print(runtime["name"] + " / " + phones[0]["name"])
PY
runtime_id=$(sed -n '1p' "$run_dir/selection.txt")
device_type=$(sed -n '2p' "$run_dir/selection.txt")
device_label=$(sed -n '3p' "$run_dir/selection.txt")

# A check killed by SIGKILL never runs its EXIT trap, so its simulator outlives it. Remove each
# Treadle-check-* device that no running check owns; a failure here never fails the check.
sweep_leftover_simulators() {
    local udid name
    # Devices before processes: an owner still in the later process list owned a listed device.
    if ! xcrun simctl list devices -j > "$run_dir/devices.json" 2>/dev/null ||
        ! ps -A -ww -o pid=,ppid=,command= > "$run_dir/processes.txt" 2>/dev/null ||
        ! python3 - "$run_dir/devices.json" "$run_dir/processes.txt" "$$" > "$run_dir/leftovers.txt" 2>/dev/null <<'PY'
import json, re, sys
devices_path, processes_path, own = sys.argv[1], sys.argv[2], int(sys.argv[3])
uuid = r"[0-9A-Fa-f]{8}(?:-[0-9A-Fa-f]{4}){3}-[0-9A-Fa-f]{12}"
processes = {}
with open(processes_path) as source:
    for line in source:
        fields = line.split(None, 2)
        if len(fields) >= 2 and fields[0].isdigit() and fields[1].isdigit():
            processes[int(fields[0])] = (int(fields[1]), fields[2].strip() if len(fields) > 2 else "")
def runs(command, script):
    return re.search(r"(^|[\s/])" + re.escape(script) + r"(\s|$)", command) is not None
# Not another check: this one, its subshells (same command line) and whatever launched it.
def lineage(pid):
    seen = []
    while pid in processes and pid not in seen:
        seen.append(pid)
        pid = processes[pid][0]
    return seen
ancestors = set(lineage(own))
family = {pid for pid in processes if pid in ancestors or own in lineage(pid)}
other_check = any(runs(command, "ios/scripts/check.sh") for pid, (_, command) in processes.items() if pid not in family)
with open(devices_path) as source:
    devices = [device for group in json.load(source)["devices"].values() for device in group]
for device in devices:
    name, udid = device.get("name", ""), device.get("udid", "")
    owned = re.fullmatch(rf"Treadle-check-(\d+)-{uuid}", name)
    if owned:
        pid = int(owned.group(1))
        # This check has no device yet, so one named with its PID is from an earlier check.
        leftover = pid == own or pid not in processes or not runs(processes[pid][1], "check.sh")
    elif re.fullmatch(rf"Treadle-check-{uuid}", name):
        leftover = not other_check
    else:
        leftover = False
    if leftover and re.fullmatch(uuid, udid):
        print(f"{udid}\t{name}")
PY
    then
        echo 'Warning: could not list leftover simulators' >&2
        return 0
    fi
    while IFS=$'\t' read -r udid name; do
        xcrun simctl shutdown "$udid" >/dev/null 2>&1 || true
        if xcrun simctl delete "$udid" >/dev/null 2>&1; then
            echo "Removed leftover simulator $name ($udid)"
        else
            echo "Warning: could not remove leftover simulator $name ($udid)" >&2
        fi
    done < "$run_dir/leftovers.txt"
}
sweep_leftover_simulators
simulator_id=$(xcrun simctl create "Treadle-check-$$-$(uuidgen)" "$device_type" "$runtime_id")
[[ "$simulator_id" =~ ^[A-Fa-f0-9-]{36}$ ]] || { echo "Invalid simulator UDID" >&2; exit 1; }
printf 'Mobile check: %s (%s)\nArtifacts: %s\n' "$device_label" "$simulator_id" "$run_dir"
xcrun simctl boot "$simulator_id"
xcrun simctl bootstatus "$simulator_id" -b

build_args=(-project "$ios_root/Treadle.xcodeproj" -scheme Treadle -configuration Debug
    -destination "platform=iOS Simulator,id=$simulator_id" -derivedDataPath "$build_root/DerivedData"
    CODE_SIGNING_ALLOWED=YES CODE_SIGN_IDENTITY=- DEVELOPMENT_TEAM=)
# One suite invocation, with local ad-hoc signing so the Keychain test is real.
if xcodebuild "${build_args[@]}" -resultBundlePath "$run_dir/Results.xcresult" \
    -parallel-testing-enabled NO test > "$evidence/tests.log" 2>&1; then
    tail -16 "$evidence/tests.log"
else
    result=$?
    tail -80 "$evidence/tests.log" >&2
    exit "$result"
fi
xcodebuild "${build_args[@]}" -showBuildSettings -json > "$run_dir/build-settings.json"
bundle_id=$(python3 "$ios_root/scripts/build-product.py" "$run_dir/build-settings.json" bundle)
app_path=$(python3 "$ios_root/scripts/build-product.py" "$run_dir/build-settings.json" app)
if [[ "$(plutil -extract NSAppTransportSecurity.NSAllowsArbitraryLoads raw -expect bool -o - "$app_path/Info.plist")" != true ]]; then
    echo 'Built app must allow pin-only TLS through ATS' >&2
    exit 1
fi
if plutil -extract NSAppTransportSecurity.NSAllowsLocalNetworking raw -o /dev/null "$app_path/Info.plist" 2>/dev/null; then
    echo 'NSAllowsLocalNetworking would override the pin-only ATS configuration' >&2
    exit 1
fi
capture_dir=$(mktemp -d /private/tmp/treadle-ios.XXXXXX)
capture() {
    # CoreSimulator cannot write onto /Volumes/Data; the shell can copy there.
    xcrun simctl io "$simulator_id" screenshot "$capture_dir/shot.png"
    cp "$capture_dir/shot.png" "$evidence/$1.png"
}
xcrun simctl ui "$simulator_id" appearance light
xcrun simctl launch --terminate-running-process "$simulator_id" "$bundle_id" --fixtures
sleep 2
capture fixture-light
xcrun simctl ui "$simulator_id" appearance dark
xcrun simctl ui "$simulator_id" content_size accessibility-extra-extra-extra-large
xcrun simctl launch --terminate-running-process "$simulator_id" "$bundle_id" --fixtures
sleep 2
capture fixture-dark-large
printf '%s\n' "$run_dir" > "$build_root/latest-check.txt"
printf 'Mobile suite and captures passed. Evidence: %s\n' "$evidence"
