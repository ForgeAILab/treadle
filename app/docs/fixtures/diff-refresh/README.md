# Diff refresh fixtures

Captured on 2026-10-29 in the worktree's release app through `treadle cua`,
using an isolated fixture project and home. Each capture is 1441 × 920 logical
pixels. Both fixture app processes were closed after inspection.

| Capture | Checked behavior |
| --- | --- |
| [Changes list](workspace-changes.png) | Text additions, binary and large-file notes, readable spacing without overlap |
| [Changes tree](workspace-tree.png) | Directory grouping, aligned counts and omission notes beneath their rows |
| [Brief failure](workspace-transient.png) | Last successful diff remains visible with no error or reconnect notice |
| [Repeated failures](workspace-reconnecting.png) | Small muted Reconnecting… above the retained diff; no raw I/O error |
| [Recovered](workspace-recovered.png) | Notice clears automatically; all three files and the collapsed directory remain |

The fixture branch contains a one-line text addition, a binary file and a
1,000,000-byte file. List and Tree were clicked, then `src` was collapsed.
Renaming only the disposable worktree forced refresh failures: the first
capture at 2.5 seconds stayed quiet, later failures showed the reconnect note,
and restoring the directory cleared it. Accessibility queries confirmed the
three-file summary, both omission reasons, and the retained collapsed state.
The first visual pass found overlapping omission text; file containers now grow
to fit notes, and these captures verify the corrected layout.

Validation:

- Root: `cargo test --offline`, 257 unit tests and 32 integration tests passed;
  one existing test ignored.
- App: `cargo test --release --offline -- --test-threads=4`, 296 unit tests and
  two protocol tests passed.
- Release app build, both Rust formatting checks and `git diff --check` passed.
  Compiler output contained zero warnings.
- Regression tests cover a three-second response, a stalled 15-second read,
  preserved data, quiet transient failures, third-failure and six-second notices,
  recovery, immediate readable action errors, cache hits without Git commands,
  coalescing, ETag/304, metadata changes, untracked limits and slow-handler logs.

Design gate:

- Hard gate PASS: native captures and accessibility labels show readable notes,
  retained data and working list/tree/collapse controls. Muted text on the panel
  has 7.66:1 contrast. No assets, claims or navigation were added.
- Purpose gate PASS: muted detail text keeps transient connection status and
  omission reasons secondary to the retained diff.
- Liveliness PASS: existing workbench direction, ENERGY 1 / RHYTHM 2 / MOTION 1;
  the established palette, compact rows and structural spacing are preserved.
- Craftsmanship PASS: release build and complete suites pass; the overlap found
  in native QA was fixed and the failure/recovery sequence was exercised live.

The sandboxed build used writable Zig caches and a temporary `mktemp` wrapper
under ignored `target/` directories. These build helpers are outside product source.
