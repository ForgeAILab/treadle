# Terminal mouse-mode recovery

Native window captures from the rebuilt worktree app, 2026-10-30. The app was
launched through the installed Treadle CLI in an isolated fixture home with
the matching worktree daemon. The window was 1441 × 920 logical pixels.

| Evidence | Result |
| --- | --- |
| [mouse-reporting.png](mouse-reporting.png) | Hover shows “Mouse → app” and the Shift instruction while all five reported modes are on. |
| [tab-tooltip.png](tab-tooltip.png) | The shell tab tooltip includes the same instruction. |
| [reset-menu.png](reset-menu.png) | Right-click opens Reset terminal modes while the program is tracking the mouse. |
| [tab-context-menu.png](tab-context-menu.png) | The shell tab also offers Reset terminal modes; Escape dismisses it. |
| [after-reset.png](after-reset.png) | Clicking reset leaves the program running, restores the primary screen and removes the hint. |
| [after-exit.png](after-exit.png) | A second run exits normally with `q`, clearing the program's modes automatically. |
| [after-exit-scrolled.png](after-exit-scrolled.png) | An ordinary wheel scroll then reveals older numbered lines, beginning at 045 in this capture. |

[modes-on.json](modes-on.json), [modes-after-reset.json](modes-after-reset.json)
and [modes-after-exit.json](modes-after-exit.json) are actual `peek --json`
responses from those states. Reset and exit both leave all five mode booleans
false; the shell remains running. Reset sends no keyboard input to the program.

The fixture app and both supervised project daemons were closed afterward.
The fixture window disappeared and both daemon ports refused connections.

## Reproduce

Build the matching CLI and app, then launch the app's isolated `--fixture`
workspace through `treadle cua launch` as described in
[DESIGN.md](../../../DESIGN.md#fixture-launch-for-review). Use its private project daemon
URL for the following CLI calls. Open Shell 1 and wait for the viewer to attach
and commit its size before generating the history.

```sh
treadle send root.1 'for i in $(seq 1 120); do printf "scroll line %03d\n" "$i"; done'
treadle send root.1 'sh /absolute/path/to/tests/data/mouse_modes.sh 1003 hold'
treadle peek root.1 --json
```

The script's `hold` mode consumes mouse reports until `q`, allowing the hint
and menus to be captured without mouse movement ending the fixture. The
default mode exits immediately. Mode arguments 1000, 1002 and 1003 exercise
the different tracking modes; the script also enables encoding 1006,
alternate scroll, focus reporting, bracketed paste and Kitty keyboard flags.

Hover the terminal and its tab, right-click the terminal, choose Reset terminal
modes, and inspect `peek --json` again. The program still waits for `q`.
Dismiss the tab menu with Escape. Exit, run the script again, then exit with
`treadle send root.1 q --no-enter` without manually resetting. Capture the
returned prompt and scroll upward normally. Keep the initial viewer attached
while creating the numbered history so both models receive it live.

## Verification

- Root: `cargo test --offline -- --test-threads=1` passed 292 unit and
  38 integration tests; one existing nested-sandbox test remains ignored.
- App, using its pinned toolchain: `cargo test --offline -- --test-threads=1`
  passed 313 unit and two protocol tests. This includes actual UI dispatch for
  the tracking hint, right-click reset, ordinary mouse wheel reports, and
  Shift-wheel local scrolling with alternate screen/scroll enabled.
- Both suites compiled with zero warnings. Both formatting checks and
  `git diff --check` passed.
- The worker used writable temporary/cache directories. A generated Ghostty
  `target/.../libsystem_override.sh` was adjusted to put temporary files under
  `/tmp`; no dependency source modification is committed.

The fast-shell regression exposed macOS's bundled Bash skipping the ENV
startup path. This is also excluded in
[Ghostty's shell detection](https://github.com/ghostty-org/ghostty/blob/main/src/termio/shell_integration.zig).
Treadle uses a prompt mark through `PROMPT_COMMAND` for that shell, retaining
normal startup files and inherited hooks. Other supported shells use the
embedded Ghostty integration; the process-group watcher remains the fallback.

## Design checks

- Hard gate PASS: native reset and Escape worked; the ordinary/Shift wheel
  tests pass; captures show bounded content and accessible labels.
- Purpose PASS: existing SMALL_TEXT, MUTED, PANEL and spacing tokens keep the
  instruction secondary and readable over custom terminal backgrounds. MUTED
  on PANEL has a calculated contrast ratio of 7.66:1.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 follows the existing workbench;
  terminal content remains primary and the instruction appears on hover.
- Craftsmanship PASS: shared menu behavior and command-error handling are
  retained; the hint disappears after reset; screenshots and JSON record real
  fixture states, with no generated visual assets.
