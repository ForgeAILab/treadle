# Specs activity dots

Captured from this worktree's native app through `treadle cua launch`.
The disposable fixture runs the real daemon with stub Codex terminals: two
print the Working marker, and one waits at a command approval prompt. No real
agent CLI runs. The daemon supplies every task's `workspace_status`.

- [Expanded tree](expanded.png): task dots use blue; Needs you retains its
  amber glyph. Core and Board aggregate to amber, CLI to blue, and Terminals
  has no active work or dot. Core's draft tag and two memory notes fit beside
  its dot.
- [Collapsed submodules](collapsed.png): Board and CLI retain the same dots
  after their children disappear. The hover fill covers CLI's whole row.
- [Collapsed module](module-collapsed.png): Core retains its amber dot, draft
  tag and memory count with all descendants hidden.

The native accessibility snapshot reports `1 needs you · 2 working` for Core,
`1 needs you · 1 working` for Board, and `1 working` for CLI. The dot's tooltip
uses the same summary string. Task mark labels retain the daemon descriptions:
`Working: The agent is working.` and
`Needs you: A command needs your approval.` Sidebar agent logos retain badges.

The Board, CLI and Core disclosure clicks were verified through the fixture's
AX tree. The fixture was closed after capturing and inspecting these images.
Its daemon log contained no errors.

## Reproduce

Build the CLI at the worktree root and the app in `app/`, then run:

```sh
fixture_dir=$(mktemp -d /tmp/treadle-specs-activity.XXXXXX)
'/Applications/Treadle.app/Contents/MacOS/treadle' cua launch \
  "$PWD/app/target/debug/treadle-app" \
  --env "TREADLE_BIN=$PWD/app/tests/data/spec_activity_fixture.py" -- \
  --fixture "$fixture_dir" --screen specs --projects 1
```

Wait for the tasks to load. Capture the fixture pid, collapse Board and CLI,
capture again, then collapse Core for the third view. Close that pid with
`treadle cua close` when finished. The wrapper edits only the temporary fixture
data before starting the daemon; it leaves the standard fixture seed intact.

## Verification

- Native Specs tests: 35 passed, including deep ancestry, cycle safety, daemon
  status precedence, disclosure persistence, settled work and idle work.
- Workspace tests: 14 passed, including attention precedence and sidebar data.
- `surfaces_cannot_restore_removed_status_derivations`: passed.
- Changed Rust files pass rustfmt; `git diff --check` passes.

Design gate:

- Hard gate PASS: the native build and fixture run succeeded; changed marks
  have accessible descriptions, and existing contrast tests pass.
- Purpose gate PASS: blue means busy, amber means attention, and counts explain
  each roll-up. Existing glyphs, theme ink and trailing slots are reused.
- Liveliness PASS: the existing compact workbench direction remains
  ENERGY 1 / RHYTHM 1 / MOTION 1. These dots are static and schedule no frames.
- Craftsmanship PASS: the three captures show aligned, unclipped 28px rows;
  disclosure clicks hide descendants while keeping the aggregate visible.
