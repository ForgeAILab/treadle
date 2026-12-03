# Report status icons

Five captures from the isolated release fixture were inspected at 1441 × 920.
The fixture was closed afterward; its private daemon socket stopped accepting
connections, ending the sleeping check.

The fixture seeds four canonical workspace presentations. Conflict and merged
records are labelled fixture snapshots; plan approval uses a real pending plan.
The queued workspace enters the daemon's merge queue after a separate fixture
head starts `sleep 600`, so its queued status and position come from the daemon.
No vendor agent is started.

| Case | Workspace ID | Report mark inspected | Capture |
| --- | --- | --- | --- |
| Conflicts with main | report | GitBranch and matching activity badge; amber label | [capture](conflicts.png) |
| Needs you: plan approval | workspace | ListChecks and matching activity badge; amber label | [capture](needs-you.png) |
| Queued | held | GitBranch and matching activity badge; Queued label | [capture](queued.png) |
| Merged | done | GitMerge and matching activity badge; Merged label | [capture](merged.png) |

The Report chip intentionally omits the sidebar's trailing text marks and small
merged check. Its coloured label names the state. Active work retains the
existing agent activity icon beside the workspace chip.

The icons, strokes and badge placement match the sidebar in every capture.
Acknowledged attention mutes the conflict icon and badge with the sidebar;
the amber label stays readable. Labels and wrapped header controls fit without
clipping. No chip contains a text-glyph prefix or trailing status mark.

The [Agents capture](agents.png) shows a Codex logo, muted activity badge and
readable Exited label, with the expected unavailable saved-screen message.
Summary, Agents and each workspace's Open report action were exercised through
the native controls. [Canonical daemon facts](states.json) record all four
states, including Queued #2, before the captures.

## Checks

- Report group: 44 tests passed, including actual header chips, Agents page
  marks, active work marks and settled dot removal.
- Status marks guard: 3,027 real row/tab/chip states passed. The same rules
  check SVG source, icon ink, 14px geometry, badge size/colour and absent trailing
  glyphs on Report chips.
- Changed Rust files pass rustfmt; `git diff --check` passes.
- The CLI and release app build passed with matching build IDs.
- All four header captures and the Agents capture passed inspection.
- Step 3 runs the project check after this evidence commit.

## Visual gate

- Hard gate PASS: the release app ran; all five native captures have readable,
  unclipped chips. Existing status-label contrast handling is retained.
- Purpose gate PASS: existing SVGs, activity badges and chip tokens identify
  the workspace or agent and its state, without a new icon set or palette.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 follows `app/DESIGN.md`;
  status colour and existing spacing carry the hierarchy with no new motion.
- Craftsmanship PASS: canonical daemon states, native Open report/page actions,
  44 Report tests and the 3,027-state rendered guard provide concrete evidence.

## Reproduce

Build both binaries from the same checkout, then use the executable wrapper:

```sh
mkdir -p /tmp/t367-status-icons
'/Applications/Treadle.app/Contents/MacOS/treadle' cua launch \
  "$PWD/app/target/release/treadle-app" \
  --env "TREADLE_BIN=$PWD/app/src/workspace_report/fixtures/status-icons/seed.py" \
  --env "T367_REAL_BIN=$PWD/target/debug/treadle" \
  --env TREADLE_FIXTURE_AWAY=empty -- \
  --fixture /tmp/t367-status-icons --screen report --projects 1
```

The existing empty-recap fixture option opens Report automatically. The wrapper
sets the four status cases before the private daemon starts, then enqueues the
queue head and waiting workspace through the normal merge endpoint. It saves
the confirmed state to the disposable project's
`.treadle/status-icons-state.json`.

Capture only the returned fixture PID. Open each workspace's Report from its
row menu, then close the fixture after inspection so its daemon and sleeping
check are stopped.
