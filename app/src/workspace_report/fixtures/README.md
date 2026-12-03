# Since you last looked

Both captures are from isolated `cua launch` fixtures at 1441 × 920. Agent
processes are local terminal stubs; no vendor agent is launched.

- [Populated report](full.png): the open question with its existing options
  leads; one summary line folds the changes into `2 steps done · 2 commits ·
  +9 −4 · Review passed · Check passed`, each part opening where that change
  lives; the quoted instruction follows. Ages sit at the row's right edge.
  Inspected: readable text, aligned rows, no clipping, visible options.
- [Empty report](empty.png): the fixture acknowledged finished attention, marked
  it unseen again, and asserted that the endpoint returned no newer events
  before opening the window. Inspected: the report begins with its normal
  heading and has no recap or empty recap heading.

[Full endpoint response](full-events.json) contains nine events, all strictly
after the cutoff and in chronological order. [Empty response](empty-events.json)
contains zero events. The populated fixture's question was acknowledged at
`1793607156966`; its persisted attention identity equals its seen identity,
while the captured recap remains visible two minutes later. Native tests also
verify that leaving and returning to a seen workspace removes the recap.

Both fixture processes were closed after capture; `cua close --all` confirmed
no remaining apps owned by this task.

## Reproduce

Build the daemon and release app from the same checkout. Create a temporary
directory, then launch from the worktree:

```sh
mkdir -p /tmp/t320-away-full
'/Applications/Treadle.app/Contents/MacOS/treadle' cua launch app/target/release/treadle-app --env TREADLE_BIN="$PWD/target/debug/treadle" --env TREADLE_FIXTURE_AWAY=full -- --fixture /tmp/t320-away-full --screen workspace --select workspace --projects 1
```

Use `TREADLE_FIXTURE_AWAY=empty` and a separate existing temporary directory for
the empty case. The fixture opens its report after initial selection. Capture
with `cua screenshot --pid <pid>`, inspect the PNG, then `cua close <pid>`.
The build can be performed with `cua launch --build` when local Ghostty cache
or temporary-directory permissions prevent a shell build. A debug capture
attempt hit GPUI's duplicate accessibility-node assertion; these inspected
captures use the production release build.

## Verification and visual gate

- Endpoint tests: seven passed, including retained failed/passed checks, exact
  option-key submission, stale question refusal and same-second Git ordering.
- Report tests: 33 passed. The three recap tests were rerun after refinements;
  they cover expansion, all row destinations, step/review scroll anchors,
  hidden loading states, inline errors, cutoff retention and empty/seen visits.
- Hard gate PASS: both native screens ran and were inspected; row/expansion
  controls and guarded option submission have recorded native/core tests.
  Body and age ink use existing tokens; muted ink is 5.77:1 on row hover.
  Status glyphs use the existing semantic marks. Mobile pages, marketing
  claims, image assets, navigation links and theme toggles are outside this edit.
- Purpose gate PASS: flat report rows, standard buttons and whole-row hover
  serve scanning and activation; no new decorative effects or assets.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 follows `app/DESIGN.md`.
  The changed records lead the screen; spacing separates them from the report.
- Craftsmanship PASS: existing type/spacing/status tokens, real row actions,
  bounded rows with Show all, hidden loading states, inline errors and fixture-labelled
  records with retained API evidence.
