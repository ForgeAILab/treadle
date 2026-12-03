#!/bin/sh
set -eu
printf 'Research waits for the fixture release marker.\n'
while [ ! -f .treadle/release-research ]; do sleep 0.1; done
mkdir -p docs/research
printf '# Storage research\n\nUse SQLite for the local fixture store.\n' > docs/research/storage.md
treadle step done 1 --summary 'Compared local storage options; chose SQLite.' --verify 'test -s docs/research/storage.md → passed'
printf 'Research complete: docs/research/storage.md\n'
