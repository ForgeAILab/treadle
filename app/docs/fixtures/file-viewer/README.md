# File viewer verification

Native captures use a disposable `--fixture` project and a live Shell agent.
No model service was used. The sample Rust and Markdown files exist only in
that temporary project. Captures are 1441 × 920 PNGs and were opened for visual
inspection.

| Capture | Evidence |
|---|---|
| [Rust beside an agent terminal](rust-split.png) | Highlighted Rust source, line numbers, breadcrumb and header controls in one pane; a live agent terminal in the other |
| [Files filter](files-filter.png) | Fuzzy path filtering, a file icon and the new-file status colour in the upper right inspector |
| [Markdown preview](markdown-preview.png) | Source/Preview toggle, selectable Markdown and a highlighted code fence using the spec preview renderer |
| [Reloaded](reloaded.png) | A real on-disk change produces the brief Reloaded message without switching the neighbouring terminal |

The native checks also exercised Cmd-F and Enter, Ctrl-G to line 60, file
selection from filtered Files, the ignored-file toggle, Open in Editor with a
disposable `/usr/bin/true` editor, Copy Path, and a PNG preview. Ignored mode
revealed `.treadle` while `.git` remained absent. The existing tab shortcut
split the Rust viewer beside the Shell agent.

The GPUI gesture regression sends real mouse events: a plain Changes click
keeps the diff, Shift-click opens the file, and Cmd-click on terminal
`src/main.rs:2:3` opens the same file at line 2, column 3. The terminal fixture
is allowed to deliver and lay out its first frame before clicking. Separate
tests cover read-only typing, selection/copy, search, go-to-line, live disk
reload with preserved selection, workspace following and expansion restore.
Every requested language has a tree-sitter smoke sample; unknown extensions
map to plain text. File-data and tree-model tests cover the size limit,
binary detection, image classification, lazy reads, ignores, status colours,
fuzzy matching and saved expansion/scroll data.

The optimized 50,000-line Rust benchmark measured file read, editor creation
and the first rendered viewport in an existing window: **23.84 ms**, including
a **0.22 ms** read. Only **30 rows** were laid out. Across 20 jumps through the
file, rendered scroll frames had a **0.52 ms median** and **1.22 ms maximum**.
The debug suite also enforces the 300 ms opening bound. Wrap starts off;
enabling it requests the editor's soft-wrap layout.

Validation commands use the app's pinned Rust 1.99.1 toolchain:

```sh
cargo +1.99.1 test --offline -- --test-threads=1
cd app
cargo build --release --offline
cargo test --offline -- --test-threads=1
cargo test --release --offline file_viewer::tests::fifty_thousand -- --nocapture
```

The initial concurrent build run hit an existing setup-cancellation timeout;
the complete root rerun passed. The first debug performance run exposed an
incorrect default wrap setting, which was fixed before final measurements.
The root rerun passed 309 unit and 45 integration tests, with one existing
nested-sandbox test ignored and zero compiler warnings. The daemon leak
checker and its fixtures passed. Both format checks and `git diff --check`
passed.

The final app run passed all 363 unit tests and both terminal protocol tests
with zero compiler warnings. Images, previews and fallback tabs retain a
mounted focus target so pane shortcuts remain available when source is hidden.

## Production build correction (step 6)

The review found that `logical_scroll_top_index` is available only with GPUI's
test-support feature. The Files tree now reads its public base scroll offset
and divides by the fixed row height, while preserving pending scroll targets.
Restoration uses the public strict scroll API so a saved row becomes the top
row even when it is already visible. A rendered GPUI regression covers a
pending target, scrolling after layout, persistence, and exact restoration.
`cargo build --release --offline` in `app/` passes without test-support enabled.
The step 6 reruns passed 309 root unit tests and 45 root integration tests
(one existing sandbox test ignored), plus 363 app unit tests and 2 protocol
tests. The build and both suites produced zero compiler warnings.

The Rust split, Files filter and Markdown Preview captures were refreshed from
that production release binary using `--fixture /tmp/t113-step6-fixtures
--projects 1`. All capture operations targeted the launched fixture's PID;
the user's live Treadle window was not used. The captures were opened and
inspected before replacing the previous images.

Design gate:

- Hard gate PASS: native captures and GPUI input tests show bounded panes,
  readable text, keyboard controls and working read-only selection/copy.
- Purpose gate PASS: syntax and status colours use Treadle tokens; file icons
  identify files, monospace supports source reading, and existing pane geometry
  keeps source beside terminals.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 match the compact workbench;
  reload feedback communicates a disk change without animating source.
- Craftsmanship PASS: language, file-data, gesture, reload and tree tests cover
  the requested behaviours; the benchmark measures a rendered viewport and the
  captures use real disposable project content.
