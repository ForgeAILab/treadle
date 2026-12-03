# One context menu per right-click

Captured on 2026-11-01 in disposable `cua launch --fixture` projects. The
before bundle uses installed build `9a1393c`; the after bundle uses this
worktree. Each has its own bundle identifier, isolated HOME and supervised
project daemons. No actions targeted the user's window.

The visible duplication is in [before-agent.png](before-agent.png) and
[before-specs.png](before-specs.png). The same workspace menu state is drawn
by its workspace row, agent row and Specs task row. Their panels open at the
same point; different widths make the overlapping dropdowns visible.
[before-workspace.png](before-workspace.png) shows the earlier shell-only
workspace, where two equal-width panels coincide.

The [baseline native run](baseline-native.log) counts rendered `Role::Menu`
elements after real mouse-event dispatch through the production components.
Counting open `MenuState` entities alone would miss the bug.

| Target | First item | Before panels | Fixed panels |
| --- | --- | --- | --- |
| Sidebar project | New workspace… | 1 | 1 |
| Workspace with its agent and Specs visible | Approve plan | 3 | 1 |
| Workspace's agent row | Approve plan | 3 | 1 |
| Nested staged agent | Start anyway | 2 | 1 |
| Sidebar shell | Close | 1 | 1 |
| Agent and shell tabs | Close | 1 | 1 |
| Specs workspace task | Approve plan | 3 | 1 |
| Specs staged task | Start anyway | 2 | 1 |
| Specs pending step | Rename | 1 | 1 |
| Agent and shell terminals, reporting off | Copy | 1 | 1 |
| Agent and shell terminals, reporting on, Shift-right-click | Copy | 1 | 1 |
| Agent and shell terminals, reporting on, ordinary right-click | Program receives press | 0 | 0 |
| Held Merge row | Cancel | 1 | 1 |
| Sessions agent and shell rows | Open | 1 | 1 |

The nested rows are also inside an outer workspace context menu with a
different first item. The test checks that outer menu stays closed. Every
opened menu must dismiss with Escape. Terminal tests inspect the program's
mouse input, including that opening a menu adds no program right-button press.

The terminal did not reproduce the duplicate panel in
[before-terminal.png](before-terminal.png). Its explicit capture handler and
wrapper were nevertheless two potential opening paths. It now uses only the
wrapper, with a capture predicate preserving mouse reporting and modifiers.

The matching after captures show a single menu:

- [Agent row](after-agent.png), [workspace row](after-workspace.png) and
  [Specs task](after-specs.png).
- [Project](after-project.png), [agent tab](after-agent-tab.png),
  [shell tab](after-shell-tab.png) and [sidebar shell](after-shell-row.png).
- [Agent terminal](after-terminal-agent.png) and
  [shell terminal](after-terminal-shell.png), both starting with Copy.
- [Held Merge row](after-merge.png), starting with Cancel, and
  [Sessions](after-sessions.png), starting with Open.

[Fixture receipts](fixture-receipts.json) record input delivery. Panel counts
come from the native tests and visual inspection. Both fixture apps were closed
through their owning task's CLI after capture.

Shared menu state now records the opening trigger. Only that trigger renders
the panels; submenu levels and asynchronous entry updates retain that owner.
Dropdowns use the same owner tracking when opening their shared panels.

## Verification

From `app/`, using its pinned Rust toolchain:

```sh
cargo test --release --offline --bin treadle-app context_menu -- --test-threads=1
cargo test --release --offline --bin treadle-app terminal_pane::interaction_tests -- --test-threads=1
```

- [Focused menu run](fixed-native.log): 7 passed, including the previously
  failing shared-state and nested-row guard.
- [Terminal interaction run](terminal-native.log): 8 passed, including both
  terminal identities with reporting off/on, reset and wheel behavior.
- `git diff --check`: passed.

Final project validation runs once through
`/Applications/Treadle.app/Contents/MacOS/treadle check` on the committed
branch. Task `t274` records the check result and log, so the check remains
reusable for that committed tree. See `treadle show t274` for the final step's
verification.

The local builds used writable temporary/cache paths. The generated Ghostty
build script under ignored `target/` was adjusted to use `/tmp` for `mktemp`;
dependency source was not changed.

## Fixture input

The before app was copied into a disposable bundle with a distinct identifier
and signed locally. This avoided the installed app and fixture sharing a
native accessibility identity. The task-scoped CLI delivered the verified
input; the separate native-control tool declined access to this temporary app.
Coordinate actions needed `--mode foreground`; process-only receipts were
unverified and their screenshots showed no menu. Foreground receipts verified
the resulting accessibility-tree or screenshot change.

Open a shell through the fixture's Shell action. For a deterministic agent
row, set the private fixture's Codex command to a local script that prints
`Context menu fixture terminal` and sleeps, using the same assigned-session
recipe as `app/src/fixture.rs`'s quit fixture. Dispatch only that private
workspace. This starts no model process.
