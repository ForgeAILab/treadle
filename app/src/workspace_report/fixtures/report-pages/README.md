# Report page verification

The eight required captures use isolated release fixtures at 1441 × 920.
The inspector and Changes dock are hidden to keep the Report pages in view.
All fixture windows were closed after inspection. No vendor agent was started.

| Page | Live workspace | Settled workspace | Inspection |
| --- | --- | --- | --- |
| Summary | [live](live-summary.png) | [settled](settled-summary.png) | Short step summaries, recorded check, state/settled line and bounded Worth a look; no full file list. |
| Agents | [live](live-agents.png) | [settled](settled-agents.png) | Profile, time, unavailable usage and outcome; saved text in the read-only editor. |
| Commits | [live](live-commits.png) | [settled](settled-commits.png) | SHA, subject, time and counts; full message and Git author above the shared file/diff split. |
| Files | [live](live-files.png) | [settled](settled-files.png) | Left-aligned filename/folder, counts at the row's right edge, first file selected and its diff on the right. |

The first visual pass exposed counts shrinking beside filenames inside the
button's content wrapper. The corrected rows stretch that wrapper; the rendered
bounds test now checks the trailing count against the row's right padding.
A pixel check found the original red ink at about 4.4:1 on the selected fill.
The report now derives a lighter red from RED and TEXT; the contrast test passes
4.5:1 for counts across selected, hovered and pressed row surfaces.

## Interaction evidence

- [Scrolled saved screen](settled-agents-scrolled.png): the final saved line is
  reachable. [State/hash evidence](agent-read-only.json) records the same saved
  session, canonical hibernated status and no process before/after interaction.
  The displayed text hash stayed unchanged through a key attempt. `has_terminal`
  includes saved previews, so it is not used as proof of a live PTY.
- [Commit file switch](settled-commit-file-switch.png): selecting `src/report.rs`
  replaces the right-hand patch with that file's commit diff.
- [Settled tab menu](settled-tab-menu.png) and [tab policy evidence](tab-policy.json):
  no direct Close item or close button. The live close button removed Report.
  Cmd-W left the settled report present, but CUA could not independently verify
  delivery of that no-change keystroke; the focused close-protection test passed.
- [Workspace page memory](workspace-page-memory.png): live Files, settled Agents,
  then return to live Report restores Files.
- [Missing screen](agents-not-retained.png) and [missing commit object](commits-not-retained.png):
  both visibly say “Not retained for this workspace”.
- The live row menu's Open report item opened the Report tab. Foreground
  coordinate selection was used after a background AX target became stale.

Copy screen passed a rendered-control test that first draws the loading state,
then supplies the saved text and clicks Copy. The separate native clipboard
helper hit a sandbox file error and its check was inconclusive; no native
clipboard restoration is claimed.

## Checks run before the final project check

- Report group: 37 passed, including file selection, page memory, GET-only screen
  reading, missing usage, stale refresh retention, review/evidence and formatting.
- Copy after loading: 1 passed.
- Small row count contrast across pointer/selection states: 1 passed.
- First-file/right-diff/count alignment rendered test: passed after the row fix.
- Simultaneous Report panes: 1 passed with distinct workspace data.
- Report pane/tab close protection and terminal exclusion: 1 passed.
- Daemon report query: 1 passed with worktree/branch removal, missing objects,
  foreign-commit rejection and retained check results.

The final `treadle check` is recorded by step 5 after both workspace agents'
evidence commits. It has not been substituted with these focused commands.
The first combined check passed Core and reported 601 app tests passing with two
compatibility failures. The settled-pane expectation now includes its pinned
Report, and Open report follows lifecycle actions so recovery actions keep their
existing precedence. Both failing cases passed focused reruns before the required
project-check rerun.

## Visual gate

- Hard gate PASS: release builds and all eight views were inspected; page, file,
  commit and close interactions have native or rendered-control evidence;
  retained-data errors are explicit and small count ink passes the contrast guard.
- Purpose gate PASS: existing capsule, document icon, flat rows, system UI type,
  monospace saved text/patches and shared spacing serve navigation and review.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 follows the existing workbench;
  selection and semantic ink identify the page/file without new decoration.
- Craftsmanship PASS: real callbacks, explicit loading/missing/error states,
  workspace-scoped views, retained last-good diffs and fixture-labeled facts.

A debug capture attempt hit GPUI's duplicate accessibility-node assertion.
The fixture exited and its private daemon stopped. Final captures use the
release build, matching t320's recorded framework workaround.

## Reproduce

`seed.py` delegates to the worktree CLI after creating real local commits and
valid TREADLE2 snapshots. Its check verifies the generated files before recording
success. Usage that was not measured stays unavailable. The gap fixture contains
intentionally missing Git/screen data. No new daemon storage is introduced.

The wrapper accepts `T342_REAL_BIN` and `T342_SNAPSHOT_WRITER` overrides. Compile
`snapshot.rs` against the app's built Ghostty dependency, then use the wrapper as
`TREADLE_BIN` in an existing temporary fixture directory:

```sh
'/Applications/Treadle.app/Contents/MacOS/treadle' cua launch \
  "$PWD/app/target/release/treadle-app" \
  --env TREADLE_BIN=/tmp/t342-fixture-cli -- \
  --fixture /tmp/t342-report-live --screen workspace --select workspace --projects 1
```

Use `--screen report` for the settled start. Fixture data stays under `/tmp`.
The snapshot writer used the app's `libghostty_vt` rlib and native library;
dependency hashes vary between builds. Native builds required generated Ghostty
build scripts to use `/tmp` for scratch data because the default per-user temp
directory was outside the worker sandbox. Product/dependency behavior was not
changed.

Historical runs and per-commit agent attribution are not retained by the current
schema. Git author is shown separately. See the parent SPEC's storage-lead gaps.
Resolve uses the overlap tasks' existing POST route and `resolve_base` query;
t341's `shared_part.state` supplies resolution status.
