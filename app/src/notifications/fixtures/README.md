# Notification settings fixture

[Notifications page](notifications-project.png), captured from the worktree's
debug app in an isolated fixture on 2026-11-01. The Settings window is
901 × 750 image pixels. The fixture was closed after capture.

Verified through `treadle cua` and the fixture's project config:

- With `notify.hold` absent, the accessible checkbox value is true.
- Clicking the switch persists false and the loaded checkbox stays false.
- Space on the focused switch persists true and the checkbox becomes true.
- Reset removes only `notify.hold`, preserves waiting/stuck/done, and restores
  the inherited true value shown in the capture.

The app reads this policy from the raw configuration layers because the
daemon's typed notification response omits the app-only key. Unit tests cover
global/project precedence, defaults and reset; injected-clock tests cover
holding, every release trigger, stale/visible drops and collapsed click targets.

Design checks for the changed row:

- Hard gate PASS: the inspected native capture has readable, unclipped copy;
  the labelled checkbox works by click and Space, and reset was verified.
- Purpose gate PASS: the existing Settings row, switch and separator keep this
  preference beside the task events it controls; no new visual tokens or decoration.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 follows `app/DESIGN.md`; the
  enabled switch uses the existing accent and compact row spacing.
- Craftsmanship PASS: default, off, on and reset states were checked against
  saved data. The screenshot shows the same type, palette and control alignment
  as the three existing switches. No layout or motion primitive was added.
