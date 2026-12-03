# Plain conflict mark fixture review

Captured and inspected on 2026-11-02 in isolated `--fixture` workbenches.
Each app used a CLI with the same build ID. All fixture apps were closed.
The controlled Python TUI runs no vendor agent.

| Capture | Verified result |
|---|---|
| [One-peer tooltip](one-peer-tooltip.png) | Exactly `Merge conflict`; no peer, file count or state suffix. |
| [Two-peer tooltip](two-peer-tooltip.png) | The same text and amber triangle after adding a second conflicting peer. |
| [One-peer menu](one-peer-menu.png) | Exactly Open report, Resolve and Ignore, without a header. |
| [Two-peer menu](two-peer-menu.png) | Disabled With Live status and With Report context headers match the sidebar names; three actions per peer and one separator. No ordering action. |
| [Report ordering](report-ordering.png) | Open report scrolls to Overlaps; the default ordering choice is available there. |
| [Ordering requested](report-ordering-pending.png) | Land Live status's part first appears beside Cancel shared part. The ordering control is disabled while pending. |
| [Pending menu](pending-menu.png) | The triangle stays amber; Open report remains available and Resolve stays disabled. |

The native ordering click persisted `resolve_base=workspace` and
`resolve_pending=true`. This fixture's workspace has dirty overlap edits but no
committed part to extract, so its shared part reports Needs a hand. This verifies
the ordering request and pending controls, without claiming a completed merge.

[Context snapshots](context.json) retain the actual peer counts, names, paths
and ordering state. [Input receipts](input-receipts.json) retain verified native
foreground menu, Open report and ordering clicks. [The manifest](manifest.json)
records build IDs, fixture runs, PNG dimensions and SHA-256 hashes.

Focused validation:

- Release overlap tests: 5 passed, including shared-part states, branch names,
  preferred labels, literal main, absent peers and both ordering requests.
- Sidebar pointer/keyboard integration: 1 passed, including Tab, Enter, Escape,
  row bounds and context-menu isolation.
- Status marks guard: 2,275 real row/tab states rendered, including the same
  icon and tooltip while resolving.
- Formatting and `git diff --check` passed.

UI delivery gate:

- Hard gate PASS: all changed controls have real handlers; native actions and
  keyboard tests passed, and every retained capture fits the fixture window.
- Purpose PASS: the existing TriangleAlert and AMBER identify conflicts;
  standard disabled menu rows and ghost buttons carry names and actions.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 follows `app/DESIGN.md`;
  the conflict mark remains the overlap accent, with details in the Report.
- Craft PASS: names use the sidebar's `workspace_name` rule, pending controls
  have test and native evidence, and the design table matches the render guard.

## Reproduce

Use the fixture build prerequisites in [app/DESIGN.md](../../../app/DESIGN.md).
Build both binaries from the worktree root, then launch the one-peer tooltip:

```sh
cargo build --offline
cargo build --offline --manifest-path app/Cargo.toml
mkdir -p /private/tmp/conflict-mark-review
cli=/Applications/Treadle.app/Contents/MacOS/treadle
pid=$("$cli" cua launch "$PWD/app/target/debug/treadle-app" \
  --env "TREADLE_BIN=$PWD/docs/fixtures/conflict-mark-plain/fixture-cli.py" \
  --env TREADLE_FIXTURE_COLLISIONS=1 \
  --env TREADLE_FIXTURE_COLLISION_TOOLTIP=1 \
  --env TREADLE_FIXTURE_OVERLAP_PEERS=1 -- \
  --fixture /private/tmp/conflict-mark-review \
  --screen workspace --select workspace --projects 1)
"$cli" cua ax --pid "$pid"
"$cli" cua screenshot --pid "$pid"
"$cli" cua close "$pid"
```

Omit `TREADLE_FIXTURE_OVERLAP_PEERS=1` for two conflicting peers. Replace the
tooltip environment option with `TREADLE_FIXTURE_OVERLAP_MENU=workspace` for
the menu. The wrapper changes only the disposable fixture's seed data and uses
Show mode. Its peer option also controls the existing fixture capture hook;
production windows ignore the hook.
