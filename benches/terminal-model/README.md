# Terminal parsing CPU comparison

Run `bash scripts/bench-terminal.sh` from the repository root. Requires Zig
0.17.x and fetched Cargo dependencies. The separate crate keeps vt100 out of
the CLI/daemon dependency graph.

The benchmark feeds exactly 50,000,000 bytes in 16 KiB writes at 120×40 cells.
The corpus contains numbered build/test output, ANSI styles, Unicode, tabs,
OSC titles, carriage-return progress and erase-line sequences. Corpus creation,
terminal allocation, final screen reads and destruction are outside the timer.
`CLOCK_PROCESS_CPUTIME_ID` measures CPU time rather than wall time. Seven runs
alternate parser order and compare their medians; a regression fails the run.
The vt100 baseline has no live history, matching the previous daemon. Ghostty
retains up to 10,000 lines / 3 MiB and tracks unfinished VT input, matching the
new daemon.

Measured on arm64 macOS, 2026-10-29, release build:

| Parser | Median CPU for 50 MB |
| --- | ---: |
| vt100 0.16.2 | 0.315099 s |
| ghostty-vt 0.8.0 | 0.124130 s |

Ghostty used 39.4% of the baseline CPU time (2.54× faster). This isolates VT
parsing; it does not measure rendering, PTY I/O, channel scheduling, or snapshots.
