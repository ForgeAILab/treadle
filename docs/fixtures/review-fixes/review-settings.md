# Review fix settings

Captured with the worktree-built native app through `treadle cua`, using its
isolated fixture at `/private/tmp/treadle-t152-review-fixtures`. The fixture
process was closed through `cua close` after capture. All four PNGs were opened
and inspected for layout, alignment, clipping and text.

- [Project defaults](project-default.png): both new rows, switch on and rounds 2.
- [Project overrides](project-overrides.png): switch off, rounds 3, both override
  markers and both per-row reset controls visible.
- [All projects](global.png): the same controls in global scope at 901×750.
- [Narrow All projects](global-narrow.png): 730×570; the description wraps within
  its row, and the switch, stepper and navigation remain visible and aligned.

Live interactions in the disposable fixture:

- Clicking the findings switch wrote `review.auto_fix:false` to the project.
- Clicking the stepper's plus wrote `review.auto_fix_rounds:3`.
- Typing 9 and pressing Enter clamped the field to 5, confirmed through AX.
- Per-row resets restored the inherited on/2 values, confirmed through AX,
  and removed both keys from the project config.
- Switching to All projects retained the Review page. The global rounds reset
  restored its default and removed its explicit value.

The live pass exposed an unchanged-field blur creating an explicit default
while switching scope. The new rounds field now skips unchanged blur events;
its regression test also verifies that Enter with an edited value applies live.
The daemon and app suites run through the task's recorded `treadle check`.

Design checks apply to the two added rows and reuse `app/DESIGN.md`:

- Hard gate PASS: the four captures show no clipping or overflow; real switch,
  number input and button roles appear in AX; live interactions above exercise
  their actions. No new navigation, marketing claims or invented product assets.
  Existing loading, disabled and error states come from the shared row controls.
- Purpose gate PASS: existing theme ink, typography, spacing, switch and stepper
  keep review policy beside the review gate. No new decoration, icons or motion.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 follows the documented compact
  settings layout; the Review title is the focal point, row spacing separates
  policies, and the existing accent indicates checked switches and selection.
- Craftsmanship PASS: both scopes and project overrides are captured; narrow
  descriptions wrap; labels name the action directly. Theme text contrast is
  at least 14.46:1 for TEXT and 7.66:1 for MUTED against the documented settings
  surfaces, above AA. No new tokens or component variants were introduced.
