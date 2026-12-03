#!/bin/bash
set -uo pipefail
script_dir=$(cd "$(dirname "$0")" && pwd)
check_homes() {
    python3 - "$@" <<'PY'
import ctypes
import fcntl
import json
import os
from pathlib import Path
import re
import sys
import tempfile

build = os.environ.get("TREADLE_TEST_BUILD_ID")
if not build:
    print("Checking build identity is required (TREADLE_TEST_BUILD_ID).", file=sys.stderr)
    sys.exit(2)
registry = Path(f"/tmp/treadle-fixture-ownership-{os.geteuid()}")
provenance = Path(os.environ.get("TREADLE_FIXTURE_PROVENANCE_FILE",
    str(registry / "provenance" / (build.encode().hex() + ".jsonl"))))
own = []
try:
    with provenance.open() as file:
        fcntl.flock(file, fcntl.LOCK_SH)
        own = [json.loads(line) for line in file if line.strip()]
        if any(row.get("build_id") != build for row in own):
            raise ValueError("provenance build differs from checking build")
except FileNotFoundError:
    pass
except (OSError, ValueError) as error:
    print(f"Could not inspect checking-build provenance: {error}", file=sys.stderr)
    sys.exit(2)
own_roots = [(Path(row["root"]), row) for row in own]
own_processes = {(row["owner_pid"], row["owner_start"]) for row in own if row.get("owner_start")}

def process(pid):
    if not isinstance(pid, int) or not 1 < pid < 2**31:
        return None
    try:
        if sys.platform == "darwin":
            data = ctypes.create_string_buffer(136)
            if ctypes.CDLL("/usr/lib/libproc.dylib").proc_pidinfo(pid, 3, 0, data, len(data)) != len(data):
                return None
            if int.from_bytes(data.raw[4:8], sys.byteorder) == 5:
                return None
            return ("%d.%06d" % (int.from_bytes(data.raw[120:128], sys.byteorder),
                    int.from_bytes(data.raw[128:136], sys.byteorder)),
                    int.from_bytes(data.raw[16:20], sys.byteorder))
        fields = Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1].split()
        return None if fields[0] == "Z" else (fields[19], int(fields[1]))
    except (OSError, ValueError, IndexError):
        return None

def start(pid):
    info = process(pid)
    return info[0] if info else None

def own_tree(pid):
    visited = set()
    while pid and pid not in visited:
        visited.add(pid)
        info = process(pid)
        if not info:
            return False
        if (pid, info[0]) in own_processes:
            return True
        pid = info[1]
    return False

prefixes = ("treadle-projects-", "treadle-updates-cli-", "treadle-terminals-", "treadle-agent-env-",
            "treadle-merge-", "treadle-check-cli-", "treadle-settle-", "treadle-state-", "treadle-review-",
            "treadle-fixture-", "treadle-cua-lifetime-", "treadle-cleanup-", "treadle-config-", "treadle-memory-",
            "tr-sub-", "tr-machine-", "tr-api-", "tr-memory-", "b7-", "thf-", "thp-", "thm-")

def directories(path):
    try:
        return [entry for entry in path.iterdir() if not entry.is_symlink() and entry.is_dir()]
    except (OSError, PermissionError):
        return []

def metadata(path, depth=5, owner_only=False):
    locations = [path]
    names = (".treadle-test-owner.json",) if owner_only else (".treadle-test-owner.json", "fixture-owner.json", "host.json")
    for _ in range(depth):
        following = []
        for location in locations:
            for name in names:
                try:
                    row = json.loads((location / name).read_text())
                    if isinstance(row, dict):
                        yield row
                except (OSError, ValueError):
                    pass
            following.extend(p for p in directories(location) if p.name not in (".git", "bin", "target", "worktrees"))
        locations = following

def ours(path, pid=None):
    path = path.resolve()
    # Provenance is retained after teardown, so recreated roots and unlinked host
    # logs are still attributed. It is never used to authorize deletion.
    if any(path == root or root in path.parents for root, _ in own_roots):
        return True
    for row in metadata(path):
        if row.get("build_id") == build or own_tree(row.get("pid")):
            return True
    return own_tree(pid)

def active(path):
    if not path.exists():
        return False
    for owner in metadata(path, depth=3, owner_only=True):
        if "start" in owner and owner.get("start") and start(owner.get("pid")) == owner["start"]:
            return True
    owner = re.search(r"-(\d+)(?:-|$)", path.name)
    incarnation = start(int(owner[1])) if owner else None
    if incarnation is None:
        return False
    stamp = path.name[owner.end():].split("-", 1)[0]
    if stamp.isdigit() and int(stamp) >= 10**12:
        value = int(stamp)
        created = value / (10**9 if value >= 10**17 else 10**6 if value >= 10**14 else 10**3)
        if sys.platform == "darwin":
            born = float(incarnation)
        else:
            boot = next(int(line.split()[1]) for line in Path("/proc/stat").read_text().splitlines() if line.startswith("btime "))
            born = boot + int(incarnation) / os.sysconf("SC_CLK_TCK")
        return born <= created + 1
    return True

def warn(kind, identity):
    print(f"Warning: foreign {kind}: {identity}", file=sys.stderr)

if len(sys.argv) > 1 and sys.argv[1] in ("--logs", "--processes"):
    mode = sys.argv[1]
    failed = False
    for line in Path(sys.argv[2]).read_text().splitlines():
        pid, value = line.split(" ", 1)
        pid = int(pid)
        if mode == "--logs":
            path = Path(re.sub(r" \((?:deleted|unlinked|revoked|unknown)\)$", "", value)).resolve()
            owners = [parent for parent in path.parents if parent.name.startswith(prefixes)
                      or (parent / ".treadle-test-owner.json").is_file()]
        else:
            owners = [root for root, _ in own_roots if str(root) in value or str(root).replace("/private/tmp/", "/tmp/") in value]
            owners.extend(Path(match[0]) for match in re.finditer(r"/[^\s]*?/(?:treadle-projects-)[^/\s]+", value))
        log_own = mode == "--logs" and value.startswith("/") and (ours(path, pid) or ours(path.parent, pid))
        if not log_own and not any(ours(owner, pid) for owner in owners) and not own_tree(pid):
            warn("fixture process", f"{pid} {value if mode == '--logs' else ', '.join(map(str, owners))}")
            continue
        if not any(active(owner) for owner in owners):
            print(line)
            failed = True
    sys.exit(bool(failed))

roots = [Path(arg).resolve() for arg in sys.argv[1:]] if len(sys.argv) > 1 else list({Path("/tmp").resolve(), Path(tempfile.gettempdir()).resolve()})
candidates = set()
for root in roots:
    for path in directories(root):
        if path.name.startswith("treadle-fixture-ownership-"):
            continue
        candidates.update([path] if path.name.startswith(prefixes) else [child for child in directories(path) if child.name.startswith(prefixes)])
for path, _ in own_roots:
    if path.is_dir() and any(path == root or root in path.parents for root in roots):
        candidates.add(path)
left = []
for path in sorted(candidates):
    if not ours(path):
        warn("fixture root", path)
    elif not active(path):
        left.append(path)
for path in left:
    print("Leftover test home:", path)
sys.exit(bool(left))
PY
}
if [ "${1:-}" = --homes-only ]; then
    shift
    check_homes "$@"
    exit "$?"
elif [ "${1:-}" = --logs ] || [ "${1:-}" = --processes ]; then
    check_homes "$@"
    exit "$?"
fi
report=$(mktemp /tmp/treadle-daemon-check.XXXXXX) || exit 2
errors=$(mktemp /tmp/treadle-daemon-check.XXXXXX) || { rm -f "$report"; exit 2; }
trap 'rm -f "$report" "$errors"' EXIT

pgrep -fl '[t]readle (serve|server).*--repo .*/treadle-projects-' >"$report" 2>"$errors"
status=$?
process_status=0
if [ "$status" -eq 0 ]; then
    check_homes --processes "$report" || process_status=$?
fi

# Inspect log owners too: a machine server with no projects has no --repo argument.
# This also works when macOS process-list access is unavailable.
if ! command -v lsof >/dev/null ||
   ! lsof -a -p $$ -d cwd -Fp >"$report" 2>/dev/null ||
   ! grep -q '^p' "$report"; then
    cat "$errors" >&2
    echo "Could not inspect app-test daemons (pgrep exited $status)." >&2
    exit 2
fi
lsof -a -c '/^treadle/' -d 1,2 -F pcftn >"$report" 2>"$errors"
status=$?
if [ "$status" -gt 1 ] || [ -s "$errors" ]; then
    cat "$errors" >&2
    echo 'Could not inspect daemon log files.' >&2
    exit 2
fi
awk -f "$script_dir/test-daemons.awk" "$report" >"$report.leaks" 2>"$errors"
status=$?
if [ "$status" -eq 1 ] || [ "$status" -eq 2 ]; then
    check_homes --logs "$report.leaks"
    status=$?
fi
rm -f "$report.leaks"
if [ "$process_status" -gt "$status" ]; then status=$process_status; fi
case "$status" in
    0) echo 'No checking-build test daemons or PTY hosts remain (verified log owners).' ;;
    1) echo 'Leaked test daemons or PTY hosts remain (listed above).' >&2 ;;
    *) echo 'Could not verify daemon cleanup.' >&2 ;;
esac
check_homes || status=$?
if [ "$process_status" -gt "$status" ]; then status=$process_status; fi
exit "$status"
