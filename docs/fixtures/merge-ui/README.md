# Merge UI fixture verification

Captured from this worktree's offline release app and CLI with an isolated HOME
and disposable repositories. No live project was merged or settled. Each fixture
process was closed after inspection; its supervisors stopped the fixture daemons.

| Capture | Visual finding |
| --- | --- |
| [Ready sidebar](ready-sidebar.png) | The branch icon and activity dot remain; the separate green merge badge marks completed work. The inspector lists pending merges. |
| [Summary and conflict](summary-conflict.png) | The sheet lists the actual fixture commit, file counts, summary, passed review and applicable command. The current base conflicts with `merge-preview.txt`; the preview contains the Git conflict message. Cancel and Merge remain visible. |
| [Held reason](held-reason.png) | The report and inspector explain the hold; the header offers Retry. |
| [Project Merge settings](settings-merge.png) | Auto-merge, its inheritance action, path patterns, a command and both timeouts fit without clipping. |
| [All projects](settings-all-projects.png) | Only auto-merge appears; project checks and timeouts are absent from the page and navigation. |
| [File in Changes](file-in-changes.png) | Activating the sheet's file button dismisses it and reveals the highlighted file in Changes. |

Workspace captures are 1441 × 920 pixels including the native window edge;
Settings captures are 901 × 750. Inspected every PNG at full size. The sheet
uses a bounded scroll area; its native UI test also checks footer visibility
in an 800 × 600 window, progress through Checking, Held and Merged, and the
file-navigation event. Escape dismissed the live sheet without enqueueing.

The fixtures expose `--select done` and `--select held` for these states.
Open the pending list's matching row to inspect its report, then Merge for the
sheet. `--screen settings --page merge` opens project settings; use
`--page all-projects/merge` for the global scope. The done branch and current
base contain different committed edits to the same file, so the conflict
preview is reproducible without starting an agent.

Quality gates:

- Hard gate PASS: real fixture content, working confirmation/menu/cancel/file
  controls, keyboard Escape, explicit loading/error states, and inspected layout.
- Purpose gate PASS: existing workbench typography, spacing and flat surfaces;
  green identifies merge readiness and amber explains a hold or conflict.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 match the native workbench;
  the summary and its confirmation are the sheet's focus.
- Craft PASS: native UI/API tests cover both settings scopes, invalid patterns,
  empty commands, inheritance, merge request bodies and progress. Measured
  status-text contrast against PANEL: green 9.55:1, amber 11.02:1, red 5.80:1.
