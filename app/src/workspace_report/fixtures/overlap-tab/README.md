# Overlap tab

Captured on 2026-11-03 in a disposable `--fixture` window at 1441 × 920.
The collision preset uses a local terminal stub and two real Git conflicts;
no vendor agent runs. `seed.py` disables unrelated seeded reviews before the
fixture daemon starts, so the collision stub can start on the current base.

- [Conflict menu](menu.png): Open overlap, Resolve and Ignore remain separate
  actions. Open overlap creates `Overlap: Live status` beside Codex, without
  opening Report.
- [Overlap tab](overlap.png): the final release build shows two full-width
  Report file rows with readable paths and aligned counts, the existing actions
  and one muted agent-told line. Reopening selected this same tab and kept
  Report closed, verified through the fixture's accessibility tree.
- [Conflict diff](conflict-diff.png): clicking `src/app/views.rs` opens the same
  Report Files conflict reader as Changes, selects that path, and shows the
  current hunk with Live status's read-only opposing change below it.
- [Cleared conflict](cleared.png): Ignore updates the existing tab to
  `No conflict with Live status now`, removes its files and actions, and changes
  its icon to the existing document icon. Report remains a separate tab.

The fixture was closed after inspection. Reopening/selection, per-peer names,
local closure, pending and failed mutations, both land-first orderings, file
counts, peer-filtered paths and the no-conflict state have native tests.
All 52 Report tests passed in separate processes. Running them together hits
an existing GPUI scheduler race in background screen reads.
The final 11 overlap tests also cover two successive diff responses: a live
report poll replaces `first.rs` with `second.rs` and updates its counts while
the separate view stays on its default page.

Reproduce with the release app built from this worktree:

```sh
mkdir -p /private/tmp/t439-overlap
'/Applications/Treadle.app/Contents/MacOS/treadle' cua launch /Volumes/Data/tmp/t439-app-target/release/treadle-app \
  --env TREADLE_BIN="$PWD/app/src/workspace_report/fixtures/overlap-tab/seed.py" \
  --env T439_REAL_BIN=/Applications/Treadle.app/Contents/MacOS/treadle \
  --env TREADLE_FIXTURE_COLLISIONS=1 \
  -- --fixture /private/tmp/t439-overlap --screen workspace --select workspace --projects 1
```

Use the returned PID with `cua ax`, `cua click`, `cua screenshot` and `cua close`.
The Status reasons conflict mark opens the menu for Live status. Only that
fixture window was controlled during verification.

- Hard gate PASS: native controls and real fixture navigation/Ignore work;
  explicit loading, error and empty states use existing library controls.
  Report's count ink retains its contrast helper and keyboard/focus behavior.
- Purpose gate PASS: the existing section heading, plain file rows and ghost
  actions keep the conflicting paths and decisions together, without decoration.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 follows `app/DESIGN.md`;
  the conflict heading is the focal point and the existing amber mark identifies it.
- Craft PASS: shared model and actions, Report typography and spacing, canonical
  workspace names, inspected fixture screens and native regression tests.
