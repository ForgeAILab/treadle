# Merge queue health fixture verification

Captured on 2026-11-07 from this worktree's release app and debug CLI, built at
the same tree, with an isolated HOME and disposable repositories. No live project
was merged or settled. The fixture process was closed after inspection.

| Capture | Visual finding |
| --- | --- |
| [Stopped queue](queue-stopped.png) | `fixture-done` reads Merge queue stopped. Its Merge row uses the same red TriangleAlert Retry capsule as the held row above it, its sidebar row the amber half-circle mark, and the title bar the status name. No row or text was added. |

Launch with `--fixture <temporary-directory> --screen workspace --select done`.
Move `treadle/.treadle/worktrees/fixture-done` aside, then run
`treadle --socket <fixture home>/.treadle/run/treadle.sock merge done --when-ready`
from the fixture's `treadle/` project, and open Merge once
`merge --status` prints `done: Merge queue stopped: <error>`. Every queue pass
then fails the same way. The Changes panel's diff error comes from the moved
worktree. The capture is 1441 × 920 pixels including the native window edge and
was inspected at full size.
