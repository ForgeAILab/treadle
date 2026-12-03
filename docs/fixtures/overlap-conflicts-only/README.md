# Conflict actions fixture review

Captured and inspected on 2026-11-02 from the t331 worktree with the nominal
1440 × 920 workbench and default 250px sidebar; native PNGs are 1441 × 920.
Every window used `--fixture`; the coding
agent was the repository's controlled Python TUI, with no vendor agent running.
All fixture windows were closed after inspection.

| Capture | Verified result |
|---|---|
| [Two-peer menu](two-peer-menu.png) | One amber triangle per workspace, no overlap text, and exactly Open report / Resolve when the peer lands / Ignore per peer. Both blocks fit. |
| [Tooltip](conflict-tooltip.png) | Peer, short path and line, extra file count, verified delivery time and Fixed at merge; no clipping. |
| [Conflict report](conflict-report.png) | Clicking Open report scrolls to Overlaps. Full paths, notice delivery and the existing merge-time resolve/review path remain readable. |
| [Ignored report](ignored-report.png) | Ignoring both peers removes the selected workspace's triangle. Their evidence and ignored state remain in its report; other workspaces retain their own warnings. |
| [Clean-only report](clean-only-report.png) | All three rows have no overlap icon or text. Both clean overlaps remain in the selected report. Neither peer is ignored and neither context has a wait action. |
| [Workspace context menu](workspace-context-menu.png) | Ordinary workspace commands only; no overlap actions. |
| [Resolve requested](resolve-requested.png) | Clicking Resolve persists the selected peer's pending request and displays it in the report. |

[Context snapshots](context.json) retain the observed conflict, clean and
pending-resolve payloads. [Input receipts](input-receipts.json) record verified
native Open report, Resolve and Ignore input. [The manifest](manifest.json)
records PNG dimensions and SHA-256 hashes.

Focused validation:

- `cargo test --bin treadle collision_ --offline`: 30 passed, one manual measurement ignored.
- Changed app areas: six command tests, six sidebar tests, 17 report tests and
  the Status marks render guard passed. The guard includes conflicting, clean,
  pending, unavailable and ignored overlap states.
- The row integration test verifies the icon's bounds and tooltip, exactly
  three actions, pointer and keyboard activation, and context-menu isolation.
- Core tests cover pending and already-landed peers, busy-agent holding,
  idempotent delivery after restart, directional ignore persistence, new-region
  and higher-risk expiry, stale action rejection, and additive payload defaults.
- The task's final step records the applicable committed-tree project check.

UI delivery gate:

- Hard gate PASS: native Open report, Resolve and Ignore clicks were verified;
  all changed states fit the captured window, with no placeholder controls.
- Purpose PASS: the existing 14px TriangleAlert and AMBER token identify real
  conflicts; existing menu rows and report prose carry the explanation.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 follows the existing workbench;
  the warning is the single overlap accent and clean rows stay quiet.
- Craft PASS: the Status marks table and guard agree; report scrolling, hidden
  quiet states, ignore expiry and deferred delivery have focused test evidence.

## Reproduce

Build the CLI and app, then launch from the repository root:

```sh
cargo build --offline
cargo build --offline --manifest-path app/Cargo.toml
mkdir -p /private/tmp/t331-review
cli=/Applications/Treadle.app/Contents/MacOS/treadle
pid=$("$cli" cua launch "$PWD/app/target/debug/treadle-app" \
  --env "TREADLE_BIN=$PWD/docs/fixtures/overlap-conflicts-only/fixture-cli.py" \
  --env TREADLE_FIXTURE_COLLISIONS=1 \
  --env TREADLE_FIXTURE_OVERLAP_MENU=workspace -- \
  --fixture /private/tmp/t331-review --screen workspace --select workspace --projects 1)
"$cli" cua ax --pid "$pid"
"$cli" cua screenshot --pid "$pid"
"$cli" cua close "$pid"
```

The fixture CLI wrapper trims unrelated queued review records from disposable
seed data so they cannot block its controlled-agent dispatch. It enables Tell
mode and makes t248 a second conflicting peer. Replace the menu environment
with `TREADLE_FIXTURE_COLLISION_TOOLTIP=1` for the tooltip. For a clean-only
report, use `TREADLE_FIXTURE_CLEAN_ONLY=1` and
`TREADLE_FIXTURE_OVERLAP_REPORT=workspace` instead.

The recorded native pass also exercised the menu actions directly. Changing
the disposable worktrees back to disjoint/identical edits cleared both ignores
through new region identities and produced the clean-only capture. No main
project configuration, real agent, user window or merge queue was changed.
