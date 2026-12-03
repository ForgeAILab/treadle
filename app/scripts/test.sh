#!/bin/bash
# Run from either crate; the app tests need a CLI with the same build ID.
set -uo pipefail
repo=$(cd "$(dirname "$0")/../.." && pwd)
cargo build --offline --manifest-path "$repo/Cargo.toml" || exit "$?"
target_dir=$(cargo metadata --offline --no-deps --format-version 1 --manifest-path "$repo/Cargo.toml" | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])') || exit "$?"
cli_version=$("$target_dir/debug/treadle" --version) || exit "$?"
checking_build="${cli_version#treadle }"
cd "$repo/app" || exit 1
if [ "$#" -eq 0 ]; then
    # Recorded wall-clock times need their own process, without competing UI
    # tests; --nocapture puts the time in the check log.
    timed=file_viewer::tests::fifty_thousand_lines_lay_out_only_visible_rows_and_record_open_time
    cargo test --offline -- --skip "$timed"
    test_status=$?
    if [ "$test_status" -eq 0 ]; then
        cargo test --offline --bin treadle-app "$timed" -- --exact --nocapture
        test_status=$?
    fi
else
    cargo test --offline "$@"
    test_status=$?
fi

TREADLE_TEST_BUILD_ID="$checking_build" bash "$repo/app/scripts/test-daemons-test.sh" || exit "$?"
TREADLE_TEST_BUILD_ID="$checking_build" bash "$repo/app/scripts/check-test-daemons.sh" || exit "$?"
exit "$test_status"
