# Merge tab verification

Captured on 2026-10-30 from this worktree's debug app and CLI, using disposable
fixture repositories and an isolated HOME. Images are 1441 × 920 pixels. Each
image was opened and inspected at full size. Both fixture processes were closed
through the task-scoped CUA API. No fixture workspace was merged or settled.

| Capture | Finding |
| --- | --- |
| [Specs](specs.png) | Flat Specs, Files and Merge cells align with the center's 32px strip. Specs contains only the tree; sidebar ready badges remain. |
| [Files](files.png) | Selection joins the content surface without moving the cells. The file browser retains its existing controls. |
| [Inactive hover](inactive-hover.png) | Files is hovered while Merge remains selected. Its full rectangular cell uses HOVER; there is no capsule or geometry change. |
| [Ready and held](merge-ready-held.png) | Merge 2 lists one ready workspace and one held workspace. The selected workspace's commits, files and step summaries are inline, with Merge above the scroll area. |
| [Review, checks and conflict](merge-conflict-preview.png) | Scrolling reveals the passed review, applicable command and real Git conflict message. Queue rows and actions stay visible. |
| [Held selected](held-selected.png) | Selecting the held row updates the summary and exposes Retry with the short hold reason. |
| [Merge menu](merge-menu.png) | The inline menu offers Merge and settle and Merge only; Escape dismisses it. |

Launch with `--fixture <temporary-directory> --screen workspace --select done`,
then select Merge. The ready and held fixture rows are seeded automatically.
The preview compares actual committed fixture edits against the current base.
Its conflict is displayed without launching an agent or starting a merge.

Native UI tests cover fixed tab geometry at the 240px dock minimum across
hover, selection and count changes; queue rows, selection and the empty state;
report navigation revealing a hidden inspector; the absence of a modal; inline
Checking, Held and Merged progress; file navigation; and the exact HTTP requests
for Merge, Retry, Merge only and Cancel. The inline summary is also exercised
at a 380 × 600 viewport. Daemon tests cover reason precedence and guest naming,
full JSON blockers, four killed unplanned workspaces, empty landings, lazy logs
and cancellation while checks are running. The CLI integration test verifies
both short overlap reasons and detailed JSON blockers.

- Hard gate PASS: real fixture data, explicit loading/error/empty states,
  functioning controls verified by native UI/API tests, and inspected captures.
- Purpose gate PASS: existing terminal tab geometry and theme tokens; selection
  identifies the current workspace, green marks readiness and amber marks holds.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 retain the compact workbench;
  the selected workspace and its actions provide the panel's focus.
- Craft PASS: no modal, no capsule, stable cells, bounded summary scrolling,
  native focus/navigation, matching action requests and passing project suites.
