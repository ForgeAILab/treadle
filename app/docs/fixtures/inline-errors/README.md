# Inline error fixtures

Captured in disposable native fixtures on 2026-11-09 through Treadle's
computer-use CLI, with `--env TREADLE_FIXTURE_INLINE_ERRORS=1`. That seed
blocks Home's folder with a file, points the unsettled and settled workspaces
at a task spec that doesn't exist, makes the settled report the newest settled
row, and gives the request workspace a long name. All input was background
accessibility actions. The user's real settings and projects were not changed.

| Capture | Verified behavior |
| --- | --- |
| [Home and rows](home-and-rows.png) | Home's ⚠ (S1) sits at the row's right end, right before its +, with no "Waiting for daemon…" line under it. "fix-flaky-login-te… 0m ◐ 0/2": the name is cut, and the age, mark and count form one group at the right edge. Counts are only as wide as their text and end at the same edge in both trees |
| [Spec error](spec-error.png) | The workspace's missing task spec shows ⚠ and ↻ "Retry loading spec" right after the spec title. No error text below |
| [Report error](report-error.png) | With the project daemon paused, the report's load error (R8) shows as the ⚠ right after the page control. The title bar shows the connection's "Reconnecting…", and the project row has no ⚠ (S7 stays in the unmanaged panel) |
| [Report spec error](report-spec-error.png) | On the report's Spec page, the failed spec (R2) has its own ⚠ and ↻ after its title |
| [Settings field error](settings-field-error.png) | Merge › Check 1 with an unclosed `[` path pattern: the ⚠ follows the **Command** label (G6), both fields keep their red border, and its accessible name is "Error: error parsing glob '[': unclosed character class; missing ']'" |

The report error was caused by stopping the fixture's project daemon with
SIGSTOP for about 25 seconds, then resuming it with SIGCONT. The Settings
error came from typing `[` into the paths field and moving focus to the
command. Hover and focus tooltips are covered by the kit tests in
`src/ui/kit/error_mark.rs`, not by these captures.
