# Image viewer and settled files

Native captures from the normal app build at `3942d95`, using a disposable
`--fixture` project and its matching CLI/daemon. Each PNG was opened for visual
inspection; its window dimensions are recorded in `verification.json`.
No model service or user project was used.

| Capture | Evidence |
|---|---|
| [Report](report.png) | Three real screenshot attachments in one step evidence group |
| [Fit](image-fit.png) | A thumbnail opens a center image tab with the filename, image icon, and `2 / 3 · Fit` |
| [Zoomed](image-zoomed.png) | Cmd-0 followed by Cmd-plus shows 125%, with the oversized image clipped to its pane |
| [Settled text](settled-file.png) | Historical text at `982168e`, with a single breadcrumb row and three icon actions; no settled banner |
| [Collapsed headers](header-collapsed.png) | Narrow text and image panes both collapse leading directories to “…” and retain their filenames and right-aligned icons |
| [Paged image](image-paged.png) | Right arrow changes the same tab to image 3, resetting to Fit |
| [Files after settlement](settled-files-tree.png) | Main's tree appears under the removed-worktree caption while the historical text remains open |
| [Settled image](settled-image.png) | A historical PNG uses the same single-row header as text, with no banner or paging counter |
| [Main copy](main-file.png) | Open on main opens the newer, different text in Default |
| [Image menu](image-menu.png) | Reveal in Finder, Copy image and Open in Preview are present in the tab menu |
| [Report overview](report-overview.png) | The report retains its merged state, cleanup outcome, final commit and two changed files |

The fixture committed `app/src/ui/workspace_panels/history.txt` and
`app/assets/screenshots/history.png` in the report workspace,
merged it, and settled through the real daemon API. Settlement removed the
worktree and branch. Main then received another commit changing the text.
The file endpoint and the native source editor both returned the task's old
text. Open on main returned the new text; returning to the settled workspace
preserved the old copy. The retained Changes list contained both files after
reselection. A CLI open of the PNG at the removed worktree's path focused its
existing historical tab. [verification.json](verification.json) records the
fixture commits, returned text and capture dimensions.

Native clicks and shortcuts used the task-owned CUA CLI, targeting only the
launched fixture window. Thumbnail opening, Cmd-0, Cmd-plus, right-arrow
paging, Cmd-W, Open on main, Reveal in Files, pane splits and the image menu produced
verified delivery receipts. The fixture app and daemon were closed after QA.

State and rendered UI tests cover Fit's 100% ceiling, pointer-anchored zoom,
pan bounds, keyboard zoom and paging, single-image counters, exact clipboard
image bytes, repeated-open focus, report and Merge image events, Files and
Changes routes, missing live files, snapshot images and main actions. Header
UI tests assert one 28px row for text and images, leading-directory collapse,
filename visibility, aligned actions, copy-path contents, and an absent banner.
Snapshot tests check the branch/SHA provenance in the Open on main tooltip.
The daemon test merges a real worktree, removes it and its branch,
advances main, and checks exact text/binary bytes, deletion, unavailable-SHA
fallback and rejected paths. The settled-tab regression asserts that the
viewer is mounted, preventing the report from covering an opened file tab.

Validation uses `treadle check --all` for the root and app suites, including
the separate 50,000-line viewer budget and daemon leak checks. Both normal
CLI and app builds also passed. A fresh native Ghostty dependency build in
the restricted worker required a writable Zig cache and `/tmp` in its
extracted, ignored build helper; no dependency source in the repository was
changed.

Design gate:

- Hard gate PASS: native captures show bounded panes and the same single-row
  header for text and images; the narrow capture retains both filenames after
  leading-directory collapse. UI tests cover loading, missing files and keyboard controls.
- Purpose gate PASS: the existing image/file icons distinguish tab contents;
  muted source and zoom labels explain provenance and scale using Treadle's
  existing geometry, type and colour tokens.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 match `app/DESIGN.md`; the
  image or source is the focal point, with existing selection accents and
  immediate interaction feedback.
- Craftsmanship PASS: actual native captures, real Git history and exact-byte
  tests support the behavior; the report, image, source and missing states
  share the existing tab and pane system.
