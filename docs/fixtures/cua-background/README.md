# Background input and agent cursor

Captured on 2026-10-30 using the rebuilt debug app, its matching daemon and
`src/cua/fixtures/native.swift`. Actions went through the real task-scoped HTTP
endpoint; the overlay consumed the app's normal state polling. The target was
covered by a separate fixture app.

- [Cursor during background input](background-cursor.png): the workspace cursor
  sits over the covering window at the canvas action point. The target remains
  behind it; its counter has changed through real event delivery.
- [After five idle seconds](cursor-expired.png): the same scene has no agent
  cursor. The final counter includes the remaining repeated background clicks.
- [Native test output](native-test.log) and [delivery receipts](receipts.json).

The native test passed. It asserted the cover app stayed frontmost and
CGEventGetLocation stayed at `(240, 375)` after each action, including explicit
foreground input with restoration. Both fixture processes were killed and
reaped by the test; the app fixture was closed through its owning task.

Receipt order:

| Action | Final rung | Readback |
| --- | --- | --- |
| Indexed checkbox press | ax | AX tree/value changed |
| Indexed text replacement | ax | exact AX value |
| Covered coordinate click | authenticated | canvas counter changed |
| Explicit foreground click | foreground | canvas counter incremented again |
| End key in the text field | process | target-region pixel change |
| Covered scroll | authenticated | scroll counter changed |

The public mouse post reached AppKit with an unset window location. The
runtime-loaded window-location setter corrected it to `(245, 80)` without
activating the target; the event log records `active=false`. The background
mouse/scroll rungs never touched the physical pointer. Foreground input used
the session tap and restored the saved pointer and frontmost app.

The model tests also cover the 150 ms glide, click pulse, duplicate polling,
five-second expiry and disconnected sessions. Native panel checks established
click-through and nonactivating style. Visual inspection confirmed the label,
action-point alignment, readable task colour and absence of the expired cursor.
The overlay reuses existing colour/type tokens and has no interactive controls.

These captures establish the debug fixture's daemon-to-app path. The reviewer
should repeat the mid-action capture with the rebuilt signed app, as described
in [computer-use checks](../../computer-use-checks.md). Chromium/Electron
acceptance and signed-app permission attribution need that separate host pass;
unknown private event-record ABIs fall back through the documented ladder.
