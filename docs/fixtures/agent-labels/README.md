# Workspace status and naming verification

These 1441 × 920 native captures use a disposable project with seeded,
hibernated worker and reviewer records. No model sessions were launched in the
fixture. The app and CLI were built from this worktree. Every PNG was opened
and visually inspected.

| Capture | Verified behavior |
|---|---|
| [Sidebar and profiles](sidebar-profiles.png) | `Login repair` and `CSV export` use explicit labels; `settings-cleanup` uses its branch slug. Worker and reviewer rows and terminal tabs read `codex` and `claude-review`. The ready workspace has one green leading merge icon. |
| [Glyph explanation](status-tooltip.png) | The trailing agent glyph shows a bold Changes requested heading and its complete explanation. Rows retain their compact geometry. |
| [Live status update](live-status-update.png) | With the pointer stationary, disabling review changes the glyph, title bar, Specs mark and open tooltip to Ready to merge. The explanation becomes All steps are finished. |
| [Merge consistency](merge-status.png) | The selected CSV export workspace has an amber leading merge icon and Checks failed status in its agent row, title bar and Merge row, despite its seeded passed review. The selected Merge cell ends at its single right divider. |

The live transition check exposed a stale tooltip snapshot. Status tooltips now
observe their owning project's task and read its current `workspace_status`.
The UI regression keeps a tooltip mounted while driving every status key
through the owner, without pointer motion or a mounted parent view.

`'/Applications/Treadle.app/Contents/MacOS/treadle' check --all` passes with zero
compiler warnings: 472 daemon unit tests, 73 daemon integration tests, 423 app
unit tests, the separately run file-opening performance test, and 8 app
integration tests. Existing ignored tests remain ignored. Tests cover canonical
names and colour roles, held merges after finished work, source-based attention
counts, profile fallback and numbering, label CLI/PATCH validation, first-sentence
five-word slugs, blocked wording, and selected-tab divider geometry.

The capture used task-owned window and daemon PIDs. Both were closed after
inspection. Treadle's daemon-leak checker and its fixtures also passed.

## Reproduce

Build through `treadle check --all`, then prepare the disposable project and app:

```sh
python3 docs/fixtures/agent-labels/seed.py --app app/target/debug/treadle-app
```

The printed directory contains `fixture.json` with its project and home paths,
and `Treadle Status Fixture.app`. Use `treadle cua launch` for both processes,
with HOME, CFFIXED_USER_HOME, XDG_CONFIG_HOME, XDG_DATA_HOME and TREADLE_HOME
pointing inside that fixture home. Start the worktree's CLI with
`serve --repo <fixture project> --no-root --no-restore`. Open the app with
`attach --socket <socket from .treadle/daemon.json>` and TREADLE_BIN pointing to
the matching worktree CLI. Select Login repair to expose the profile rows.
Target the 1441 × 920 window by its explicit ID; the app can also have a helper
window. Close both launched PIDs when finished. The app's
[native capture workflow](../../../app/DESIGN.md#fixture-launch-for-review)
describes the window-scoped capture commands.

## Design gate

- Hard PASS: status-ink contrast tests and the inspected native captures show readable, bounded rows and complete tooltip text; keyboard and empty/error-state tests pass.
- Purpose PASS: short names identify workspaces, profile names identify agents, and semantic green/amber merge ink identifies the shared daemon state.
- Liveliness PASS: compact typography, flat panels and immediate feedback follow the existing ENERGY 1 / RHYTHM 1 / MOTION 1 contract.
- Craft PASS: live tooltip transitions, CLI boundaries, attention counts and divider geometry have regression coverage; the captures verify the composed interface.
