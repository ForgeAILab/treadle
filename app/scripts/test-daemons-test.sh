#!/bin/bash
set -uo pipefail
script_dir=$(cd "$(dirname "$0")" && pwd)
check() {
    local expected=$1 actual
    awk -f "$script_dir/test-daemons.awk" >/dev/null 2>/dev/null
    actual=$?
    if [ "$actual" -ne "$expected" ]; then
        echo "Daemon leak checker returned $actual, expected $expected." >&2
        exit 1
    fi
}
check 0 <<'EOF'
p10
ctreadle
f1
tPIPE
n->0x123
p11
ctreadle
f1
tREG
n/private/tmp/ordinary-project/.treadle/daemon.log
EOF
check 1 <<'EOF'
p12
ctreadle
f1
tREG
n/private/tmp/treadle-projects-123-1/repo/.treadle/daemon.log
f2
tREG
n/private/tmp/treadle-projects-123-1/repo/.treadle/daemon.log
EOF
check 1 <<'EOF'
p13
ctreadle
f1
tREG
n/private/tmp/treadle-projects-123-2/.treadle/daemon.log (deleted)
EOF
check 2 <<'EOF'
p14
ctreadle
f1
tREG
n(unknown)
EOF
check 2 <<'EOF'
p15
ctreadle
f1
tREG
EOF
check 2 <<'EOF'
p16
ctreadle
f1
tREG
n/private/tmp/daemon.log (deleted)
EOF
check 1 <<'EOF'
p17
ctreadle
f1
tREG
n/private/tmp/treadle-projects-123-3/machine-home/run/server.log
EOF
check 0 <<'EOF'
p18
ctreadle
f1
tREG
n/Users/person/.treadle/run/server.log
EOF
check 1 <<'EOF'
p19
ctreadle-pty-hos
f2
tREG
n/private/tmp/tr-machine-123-1/home/run/pty-hosts/host-a/host.log
EOF
check 1 <<'EOF'
p20
ctreadle-pty-hos
f2
tREG
n/private/tmp/treadle-updates-cli-123-1/home/run/pty-hosts/host-a/host.log (deleted)
EOF
check 0 <<'EOF'
p21
ctreadle-pty-hos
f2
tREG
n/Users/person/.treadle/run/pty-hosts/real-host/host.log
EOF
echo 'Daemon leak checker fixtures passed.'

root=$(mktemp -d /tmp/tr-cleanup-check.XXXXXX) || exit 2
tree_child=
trap 'if [ -n "$tree_child" ]; then kill "$tree_child" 2>/dev/null || true; wait "$tree_child" 2>/dev/null || true; fi; chmod -R u+w "$root"; rm -rf "$root"' EXIT
export TREADLE_TEST_BUILD_ID="${TREADLE_TEST_BUILD_ID:-cleanup-fixture-own}"
export TREADLE_FIXTURE_PROVENANCE_FILE="$root/provenance.jsonl"
: > "$TREADLE_FIXTURE_PROVENANCE_FILE"
mark() {
    python3 - "$1" "$2" "$3" <<'PYMARK'
import ctypes, json, os, sys
from pathlib import Path
root, build, pid = Path(sys.argv[1]), sys.argv[2], int(sys.argv[3])
if pid == os.getppid():
    if sys.platform == "darwin":
        data = ctypes.create_string_buffer(136)
        assert ctypes.CDLL("/usr/lib/libproc.dylib").proc_pidinfo(pid, 3, 0, data, len(data)) == len(data)
        start = "%d.%06d" % (int.from_bytes(data.raw[120:128], sys.byteorder), int.from_bytes(data.raw[128:136], sys.byteorder))
    else:
        start = Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1].split()[19]
else:
    start = "dead"
(root / ".treadle-test-owner.json").write_text(json.dumps(dict(pid=pid, start=start, build_id=build)))
PYMARK
}
expect_gate() {
    local expected=$1 actual
    shift
    bash "$script_dir/check-test-daemons.sh" "$@" > "$root/gate.out" 2>&1
    actual=$?
    if [ "$actual" -ne "$expected" ]; then
        cat "$root/gate.out" >&2
        echo "Scoped cleanup gate returned $actual, expected $expected." >&2
        exit 1
    fi
}
mkdir -p "$root/treadle-projects-2147483647-1/home/run/pty-hosts/bin/build"
touch "$root/treadle-projects-2147483647-1/home/run/pty-hosts/bin/build/treadle-pty-host"
mark "$root/treadle-projects-2147483647-1" "$TREADLE_TEST_BUILD_ID" 2147483647
chmod -R a-w "$root/treadle-projects-2147483647-1/home/run/pty-hosts/bin/build"
bash "$script_dir/check-test-daemons.sh" --homes-only "$root" >/dev/null
status=$?
if [ "$status" -ne 1 ]; then
    echo "Leftover read-only test home returned $status, expected 1." >&2
    exit 1
fi
chmod -R u+w "$root/treadle-projects-2147483647-1"
rm -rf "$root/treadle-projects-2147483647-1"
bash "$script_dir/check-test-daemons.sh" --homes-only "$root" || exit "$?"
mkdir -p "$root/treadle-projects-$$-active/home"
mark "$root/treadle-projects-$$-active" "$TREADLE_TEST_BUILD_ID" "$$"
bash "$script_dir/check-test-daemons.sh" --homes-only "$root" || exit "$?"
mkdir -p "$root/treadle-projects-$$-1700000000000000000-1/home"
mark "$root/treadle-projects-$$-1700000000000000000-1" "$TREADLE_TEST_BUILD_ID" 2147483647
bash "$script_dir/check-test-daemons.sh" --homes-only "$root" >/dev/null
status=$?
if [ "$status" -ne 1 ]; then
    echo "Reused fixture owner PID returned $status, expected 1." >&2
    exit 1
fi
rm -rf "$root/treadle-projects-$$-1700000000000000000-1"

for state in live dead; do
    foreign="$root/treadle-projects-foreign-$state"
    mkdir -p "$foreign/home"
    if [ "$state" = live ]; then owner=$$; else owner=2147483647; fi
    mark "$foreign" foreign-build "$owner"
    touch "$foreign/sentinel"
    expect_gate 0 --homes-only "$root"
    grep -q 'Warning: foreign fixture root:' "$root/gate.out" || exit 1
    test -f "$foreign/sentinel" || { echo 'Gate deleted a foreign root.' >&2; exit 1; }
    printf '%s %s\n' 2147483646 "$foreign/home/run/pty-hosts/host/host.log" > "$root/logs"
    expect_gate 0 --logs "$root/logs"
    grep -q 'Warning: foreign fixture process:' "$root/gate.out" || exit 1
    test -f "$foreign/sentinel" || exit 1
    rm -rf "$foreign"
done

python3 - "$root/treadle-projects-$$-active/.treadle-test-owner.json" "$TREADLE_FIXTURE_PROVENANCE_FILE" "$root" <<'PYTREE'
import json, sys
from pathlib import Path
owner = json.loads(Path(sys.argv[1]).read_text())
Path(sys.argv[2]).write_text(json.dumps(dict(root=str(Path(sys.argv[3]).resolve() / "missing-tree-root"),
    device=0, inode=0, build_id=owner["build_id"], owner_pid=owner["pid"], owner_start=owner["start"])) + "\n")
PYTREE
unmarked="$root/treadle-projects-unmarked-own"
mkdir -p "$unmarked/home"
python3 - "$TREADLE_FIXTURE_PROVENANCE_FILE" "$unmarked" <<'PYUNMARKED'
import json, sys
from pathlib import Path
provenance = Path(sys.argv[1])
row = json.loads(provenance.read_text())
root = Path(sys.argv[2]).resolve()
identity = root.stat()
row.update(root=str(root), device=identity.st_dev, inode=identity.st_ino)
provenance.write_text(json.dumps(row) + "\n")
PYUNMARKED
expect_gate 1 --homes-only "$root"
rm -rf "$unmarked"
sleep 30 &
tree_child=$!
printf '%s ?\n' "$tree_child" > "$root/logs"
expect_gate 1 --logs "$root/logs"
printf '%s treadle serve --repo /tmp/unmarked-fixture\n' "$tree_child" > "$root/processes"
expect_gate 1 --processes "$root/processes"
kill "$tree_child" 2>/dev/null || true
wait "$tree_child" 2>/dev/null || true
tree_child=
: > "$TREADLE_FIXTURE_PROVENANCE_FILE"

own="$root/tr-cost-2147483647-own"
mkdir -p "$own/home/run/pty-hosts/host"
mark "$own" "$TREADLE_TEST_BUILD_ID" 2147483647
python3 - "$own" "$TREADLE_TEST_BUILD_ID" "$TREADLE_FIXTURE_PROVENANCE_FILE" <<'PYPROVENANCE'
import json, sys
from pathlib import Path
root = Path(sys.argv[1]).resolve()
identity = root.stat()
Path(sys.argv[3]).write_text(json.dumps(dict(root=str(root), device=identity.st_dev, inode=identity.st_ino,
    build_id=sys.argv[2], owner_pid=2147483647, owner_start="dead")) + "\n")
PYPROVENANCE
printf '%s %s\n' 2147483646 "$own/home/run/pty-hosts/host/host.log" > "$root/logs"
expect_gate 1 --logs "$root/logs"
expect_gate 1 --homes-only "$root"
test -d "$own" || { echo 'Gate deleted an own-build leftover.' >&2; exit 1; }
rm -rf "$own"
expect_gate 1 --logs "$root/logs"
mkdir -p "$own/home"
expect_gate 1 --homes-only "$root"
rm -rf "$own"
# A nested host manifest must identify own leaks without a top-level owner marker.
for state in own foreign; do
    deep="$root/treadle-projects-2147483647-deep-$state"
    mkdir -p "$deep/home/run/pty-hosts/host"
    if [ "$state" = own ]; then id="$TREADLE_TEST_BUILD_ID"; else id=foreign-build; fi
    python3 - "$deep/home/run/pty-hosts/host/host.json" "$id" <<'PYHOST'
import json, sys
from pathlib import Path
Path(sys.argv[1]).write_text(json.dumps(dict(build_id=sys.argv[2])))
PYHOST
    if [ "$state" = own ]; then
        expect_gate 1 --homes-only "$root"
    else
        expect_gate 0 --homes-only "$root"
        grep -q 'Warning: foreign fixture root:' "$root/gate.out" || exit 1
    fi
    test -f "$deep/home/run/pty-hosts/host/host.json" || exit 1
    rm -rf "$deep"
done
echo 'Test-home cleanup checker fixtures passed (foreign live/dead warn; own roots and unlinked hosts fail).'
