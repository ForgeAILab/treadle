# Compact Merge list verification

Task t162 replaces the expanded Merge inspector with a compact list and direct
actions shared with the report header. The list includes unfinished work so it
can be queued with Auto-merge. Queue numbers come from the same `/api/merges`
response used by `treadle merge --status`.

Native UI tests cover:

- Queue ordering before ready and unfinished work; title, branch and status
  labels; green Ready and amber held states; omitted drafts, guests, settled and
  empty workspaces; selection through the sidebar's selection method; no summary.
- Recorded daemon requests for Merge with settle, Auto-merge with when-ready and
  settle, Merge, keep workspace, Retry and Cancel. Both the row and report header
  use these controls. Clicking controls does not select a row or request a tab
  change. A rejected action clears pending state and can be retried.
- Queue positions #1 and #2 in the list, and #3 and #4 after enqueuing against a
  fake daemon with two existing entries. Hovering a cancel pill keeps its bounds.
- Fixed tab geometry at the 240px dock minimum through hover, tab selection and
  notification counts 0, 1, 12 and 125. The bubble stays inside the Merge cell and
  is absent at zero.
- Every display phase has a phrase assertion. Changes requested remains distinct
  from In review and uses AMBER; blocked work shows its known reason or Needs you
  in AMBER. Separate reviewer tasks do not override workspace phrases. Selected
  row bounds include the right-hand control and its trailing padding.

The app suite runs through `treadle check`. Its existing 50,000-line file-open
timing test is isolated by `app/scripts/test.sh`; do not build another app while
running that timing check.

## Live fixture captures

Captured on 2026-10-30 from this worktree's debug app and matching CLI through
`treadle cua launch`, with an isolated HOME, disposable fixture directory, one
project, `--screen workspace --select done`. Each PNG is 1441 × 920 and was
opened and inspected. The fixture was closed through `treadle cua close`.

| Capture | Finding |
| --- | --- |
| [Compact list](merge-list.png) | Reviewing and Changes requested occupy #1 and #2. Their subtitles read In review and Changes requested respectively, with Changes requested in AMBER. Review blocked shows its known reason in AMBER, Held is AMBER and Ready is GREEN. Done's selection fills the full row behind Merge and its chevron. The badge reads 4 and the list contains no summary. |
| [Row selection](selected-row.png) | Clicking Review blocked moves the sidebar outline, title bar and center to that workspace. Its SELECTED background extends behind Auto-merge to the right edge. The known blocked reason remains visible in AMBER; the branch elides to fit. Merge remains open without expanding details. |

Reproduce by opening Merge and queuing Reviewing fixture task and Changes
requested fixture task with their Auto-merge buttons. Their unpassed reviews
keep them waiting without launching an agent or landing work. The draft Fixture
workspace is absent, as are settled history and separate reviewer rows.

Select the 1441 × 920 main window by its explicit window ID for capture and AX
input. A PID target can choose the app's 500 × 500 helper window instead;
that produced a misleading capture-permission error on the first attempt.

## Design gates

- Hard gate PASS: native UI tests exercise the real controls and error retry;
  loading and empty states remain explicit; the requested badge uses white on
  ACCENT. No decorative assets, invented product data or inert controls were added.
- Purpose gate PASS: two lines follow the Profiles hierarchy; GREEN and AMBER
  identify state; queue pills show actual order; the badge signals pending work.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 preserve the workbench's compact
  typography, flat surfaces and immediate hover feedback, documented in DESIGN.md.
- Craft PASS: recorded HTTP requests and native selection tests verify actions;
  minimum-width geometry tests verify stable tabs and pill hover bounds. The
  inspected live captures confirm row hierarchy, semantic colours, queue order,
  direct controls, full-width row selection and the notification bubble without
  an expanded summary.
