#!/bin/bash
set -euo pipefail
repo=$(cd "$(dirname "$0")/.." && pwd)
zig_bin=${ZIG:-zig}
if ! zig_version=$("$zig_bin" version 2>/dev/null); then
    echo "Install Zig 0.17.x or set ZIG to its executable." >&2
    exit 1
fi
case "$zig_version" in
    0.17.*) ;;
    *) echo "Treadle requires Zig 0.17.x; found $zig_version." >&2; exit 1 ;;
esac
export ZIG="$zig_bin"
exec cargo run --release --offline --manifest-path "$repo/benches/terminal-model/Cargo.toml"
