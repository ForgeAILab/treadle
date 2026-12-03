# Collision radar evidence

Captured on macOS on 2026-11-01 with this worktree's debug app and daemon.
Every screenshot comes from a disposable `treadle cua launch` fixture. The
fixture creates its own HOME, config, projects, Git worktrees and daemon.
No user's project window or vendor agent is used.

## Reproduce

Build the CLI from the repository root and the app from `app/`, using its
toolchain. Follow [the native fixture workflow](../../../app/DESIGN.md#fixture-launch-for-review).

```sh
cargo build --offline
cd app
cargo build --offline
```

From the worktree root, create a temporary directory and launch:

```sh
mkdir -p /tmp/treadle-collision-review
treadle cua launch "$PWD/app/target/debug/treadle-app" \
  --env "TREADLE_BIN=$PWD/target/debug/treadle" \
  --env TREADLE_FIXTURE_COLLISIONS=1 -- \
  --fixture /tmp/treadle-collision-review --projects 1 --screen workspace
```

The Status reasons workspace has dirty edits in `src/app/views.rs` and
`src/daemon/views.rs`. t247 has conflicting committed edits; t248 has dirty
edits in a different function in the same files which merge cleanly. The
controlled local TUI starts busy. Escape in its terminal makes it idle so
the real wait API can validate and pause it. Project Show overrides global
Off, so the scope views have distinct values and ordinary source/reset tags.

Fixture checks and reviews use `Pool::fixture` in each project's
`.treadle/check-slots/`. They do not enter `/tmp/treadle-check-slots-<uid>`.
The production CLI regression tests check private slot acquisition, absence
of their project keys in the machine pool, app termination and daemon exit.

`--env TREADLE_FIXTURE_COLLISION_TOOLTIP=1` opens the normal live row tooltip
after a real peer observation is available, for deterministic captures. Its
content and styling are the production tooltip. Use the fixture's CLI/socket
for the idle transition: `treadle send workspace --key esc --no-enter`.

## Captures and interactions

| Capture | What was inspected |
| --- | --- |
| [Default sidebar](workspace-narrow-sidebar.png) | Existing 28px rows keep a usable name, elide the reason, retain progress, and preserve Working and its glyph. Clean same-file overlap uses neutral ink. |
| [Busy wait menu](busy-wait-disabled.png) | The existing text action opens Open peer and disabled Wait commands. The reason explains that the workspace is working. No new icon is added. |
| [Workspace context menu](workspace-context-menu.png) | The same commands in the existing context menu, with one rendered menu panel. |
| [Full-path tooltip](badge-tooltip-full-paths.png) | Working, conflicting and clean peers, titles and full `src/app/views.rs` paths. |
| [Open tooltip after Off](tooltip-updates-off.png) | The open tooltip and row lose collision context after a scoped config change; Working remains. |
| [Working report](report-working.png) | Working stays primary; context uses `app/views.rs`, the shortest suffix distinguishing both `views.rs` paths. |
| [Narrow report](report-narrow.png) | A 1045×723 window wraps context within its narrow report column. |
| [Project settings](settings-project.png) | Project Show override, source/reset control and inherited default globs. |
| [All projects settings](settings-all-projects.png) | Global Off and both collision rows, including navigation/search visibility. |
| [Invalid glob](settings-invalid-glob.png) | The invalid edit remains visible with one field error; the saved config keeps its last good ignore list. |
| [Tell during Working](tell-busy.png) | Two peer notices are accepted while the controlled TUI remains Working. |
| [Active wait](wait-active.png) | Explicit wait changes primary status to Staged, pauses the agent and offers one Cancel wait command. |
| [Cancelled wait](wait-cancelled.png) | The paused agent resumes in the same workspace and session. |

The first capture exposed a workspace name squeezed to one pixel. The row
now divides available width between name and reason; a regression checks a
minimum usable name width at a 250px sidebar. Mouse opening, Escape, and
Tab/Enter activation are exercised in a native headless window. Workspace
and owner-agent context menus have independent states, preventing duplicate
menu panels and the debug accessibility focus abort found during inspection.
The Specs tree has its own menu state too. The queued-agent inline label uses
the shared primary description; collision context stays on its dedicated
reason and tooltip rather than overflowing the fixed-height agent row.

[Wait evidence](wait-evidence.json) records actual daemon responses before
waiting, while paused and after cancellation. Session, branch and worktree
identity were compared and preserved. A cancelled resume stage can remain as
history with `queued:false` and no paused agents; it is no longer an active wait.
[Tell evidence](tell-evidence.json) records two pastes for two new peers and
verified `steered` receipts, each attempted once. Both full paths and literal
changed lines are present. Recomputing and restoring Show did not repaste them.
[Unavailable evidence](unavailable-evidence.json) was obtained by temporarily
removing only the disposable t247 ref, then restoring it. The failed peer is
labelled unavailable; the independently verified clean peer keeps its result.
Cold and invalidated generations exercise pending context before a pair result.

All fixture windows were closed after capture. A daemon log-owner audit found
no remaining processes from this task's visual, socket or production CLI runs.

## Implementation measurements

The ignored `collision_implementation_measurements` test uses two real Git
worktrees and one shared dirty text file. [Raw results](measurements.json)
record a development build while other work ran on this Mac. The test advances
the debounce clock explicitly; the wall times below measure actual Git and
cache work, without the configured debounce delay.

| Operation | Wall time | Work |
| --- | ---: | --- |
| Cold observation | 995.462 ms | 4 probes across two rounds, 2 snapshots, 1 pair comparison |
| Unchanged poll | 165.039 ms | 2 probes; 0 snapshots and 0 pair comparisons |
| One dirty workspace refresh | 780.843 ms | 4 probes across two rounds, 1 snapshot, 1 pair comparison |
| 1,000 cached observation reads | 2.067 ms total | 0 Git jobs |

Retained payload accounting for this sample was 1,788 snapshot bytes and
268 pair bytes. The shared retained-payload budget is 64,000,000 bytes,
with at most 128 snapshots and 512 pairs. This accounting does not measure
allocator overhead or child Git process memory. The sample is not a general
performance guarantee.

The worker runs away from status reads, debounces edits, limits pair jobs per
slice, and yields between bounded Git operations. A single Git operation may
exceed the 500ms soft slice; its process timeout is 2s. Caps and failures report
pending/unavailable context rather than a clean merge. Off and fewer than two
active workspaces perform no Git work. The cache, fairness, timeout, own-delta
and historical attribution tests cover these cases separately.

## Native design checks

Design read: extend the existing compact Treadle tree and settings components.
ENERGY 1 / RHYTHM 1 / MOTION 1. No new palette, icon, illustration or animation.

| Check | Evidence |
| --- | --- |
| R-03, R-05, C-1 | PASS: native 28px row geometry, bounded text and existing tree/settings layout; 250px sidebar regression. |
| R-04, R-23, R-29 | PASS: existing glyphs, colours and components; no new visual assets or decorative elements. |
| R-17, R-18, R-36, R-38, C-5 | PASS: explicitly labelled fixture data and reproducible measured results, without customer or security claims. |
| R-25 | PASS: [contrast calculations](contrast.json) give amber 11.02:1 on Panel, 8.30:1 on Hover and 6.45:1 on Selected. Neutral selected context uses primary ink at 8.46:1; muted ink is 7.66:1 on Panel and 5.77:1 on Hover. |
| R-32 | PASS: real native menu mouse and Tab/Enter/Escape regression; existing focus presentation. |
| R-02 | PASS: added interface copy uses ordinary punctuation and concrete action names. |
| R-26, R-27, C-2, C-4 | PASS: Open peer, busy refusal, idle wait, cancel, both scopes, mode changes, ignore edits, validation and resets exercised through the live fixture and focused native tests. Pending/unavailable states retain uncertainty. |
| R-35 | PASS: built and ran the app through `cua launch`; inspected committed PNGs and verified actual daemon responses. |
| R-01, R-06–R-16, R-19–R-22, R-24, R-28, R-30, R-31, R-33, R-34, R-37 | PASS: existing native app design, system typography and flat surfaces; no marketing sections, decorative effects, new navigation, theme toggle or generated assets. |
