#!/bin/sh
set -eu
cat docs/research/storage.md
brief=".treadle/TASK-$TREADLE_TASK.md"
grep -q 'docs/research/storage.md' "$brief"
grep -q 'Compared local storage options' "$brief"
printf 'Storage: SQLite\n' > implementation.txt
treadle step done 1 --summary 'Built from the research document in this worktree.' --verify 'Research file and predecessor summary are present in the brief → passed'
printf 'Build started automatically and read the research handoff.\n'
