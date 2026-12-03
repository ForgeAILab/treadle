# Waiting check clocks

The sidebar keeps check waiting visible with a muted Clock and the short
`Waiting for check` tooltip and accessible name. Clicking opens the workspace's
Check tab, or its Report if no Check tab exists. The project clock opens the
first waiting workspace. Queue positions and counts are not added to these marks.

The native fixture uses a private check pool. A controlled worker check holds a
slot, a synthetic ticket stands ahead of the waiting workspace, and a Shell
agent provides the idle control. Automatic review is disabled for the fixture's
blocked review so it cannot add another queued check. No vendor agent is launched.
The helper writes `scene.json` after verifying the daemon facts and holds the
synthetic ticket leases until `release-scene` is created.

To reproduce, build the CLI and app, then launch a fresh disposable fixture:

```sh
cargo build --release --offline
cargo build --release --offline --manifest-path app/Cargo.toml
mkdir -p /private/tmp/t377-check-wait-fixture
'/Applications/Treadle.app/Contents/MacOS/treadle' cua launch \
  "$PWD/app/target/release/treadle-app" \
  --env "TREADLE_BIN=$PWD/target/release/treadle" \
  --env TREADLE_FIXTURE_CHECK_WAIT_TOOLTIP=workspace -- \
  --fixture /private/tmp/t377-check-wait-fixture --screen workspace --projects 1
```

Run `python3 docs/fixtures/check-wait-mark/scene.py /private/tmp/t377-check-wait-fixture`
in a second terminal. It prints the verified scene path and remains running to
keep the private leases alive. The fixture-only environment option opens the
real clock tooltip once, through the same tooltip host used by ordinary hover.
Capture only that fixture pid with `treadle cua screenshot --pid <pid>`.
After inspection, create `release-scene` in the fixture root and close the fixture
with `treadle cua close <pid>`. Each launch seeds a fresh isolated child directory.

Focused verification renders all documented Status marks states and exercises
workspace/project clicks, Check versus Report selection, conflict precedence,
clock removal on running checks, Default waiting and duplicate guest facts.

Visual review passed for all three 1441 × 920 native captures:

- [Sidebar tooltip](sidebar-tooltip.png): muted project and workspace clocks;
  exact short tooltip; Checking and Idle controls have no clock; no clipping.
- [Workspace click](workspace-report.png): the foreground click opens Report
  because this waiting workspace has no Check tab.
- [Project click](project-report.png): after selecting Idle, the project clock
  returns to the waiting workspace and selects its Report. Hover actions remain
  to the left of the stationary clock.

The fixture source for these captures is committed in `9a26700`. The tooltip
capture uses the fixture trigger; the foreground workspace capture also shows
ordinary clock hover. `scene.json` records the daemon's #2 position and canonical
Checking/Idle states. `accessibility.json` pins the two button names and tooltip.
`input-receipts.json` retains the verified foreground inputs and fixture close;
background input was not used as evidence of Report selection. `manifest.json`
records PNG dimensions, hashes, source hashes and confirmed daemon shutdown.

UI gate: PASS. ICON/MUTED and the existing overlap icon helper are retained;
labels fit without added counts or positions; the native clicks and focused
Check-tab test cover the new actions. The existing compact sidebar, status ink,
spacing and ENERGY 1 / RHYTHM 1 / MOTION 1 remain unchanged.
