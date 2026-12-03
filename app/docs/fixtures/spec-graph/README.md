# Spec input graph fixture

The fixture uses real daemon input resolution with disposable task specs:
Contracts is landed, Core inputs is a draft, Specs graph waits for Core inputs,
Publish graph is blocked by the settled, unmerged Old renderer, Keyboard polish
has two inputs, and Tree only is isolated. No agent is dispatched by the seed.

Build the worktree CLI and app, then launch through the task's CUA command:

```sh
fixture_dir=$(mktemp -d /tmp/treadle-spec-graph.XXXXXX)
'/Applications/Treadle.app/Contents/MacOS/treadle' cua launch \
  --build 'cargo build --offline --manifest-path app/Cargo.toml' \
  "$PWD/app/target/debug/treadle-app" \
  --env "TREADLE_BIN=$PWD/app/docs/fixtures/spec-graph/daemon.py" \
  --env TREADLE_SPEC_GRAPH_APPEARANCE=dark -- \
  --fixture "$fixture_dir" --projects 1 --screen specs --select request
```

Repeat with `TREADLE_SPEC_GRAPH_APPEARANCE=light` for Aqua. The appearance
override is ignored outside an isolated fixture. It changes only that app's
AppKit appearance. The app's established workbench palette remains dark in
both native appearances; this task adds no new theme or color tokens.

The Tree | Graph switch reuses the Settings capsule. Nodes use existing type,
panel surfaces, row corners and selection/focus outlines. Columns and arrows
express input direction; the breathing dot is reserved for running work.
Draft labels use muted ink so status marks and text retain contrast.
ENERGY 1 / RHYTHM 1 / MOTION 1 follows the existing workbench design.

## Native verification

Inspected Dark Aqua captures:

- [Tree and waiting Spec header](tree-waiting-dark.png): waiting Clock and
  blocked ⚠ immediately before their counts; capped after metadata, waiting
  text, manual Dispatch and the opened input list.
- [Graph, inputs](graph-left-dark.png): landed Contracts, unmerged Old renderer,
  draft Core inputs and blocked Publish graph, with input-to-dependent arrows.
- [Graph, dependents](graph-right-dark.png): waiting Specs graph and Keyboard
  polish, with a visible keyboard focus outline after horizontal reveal.

Inspected Aqua captures of the final viewport:

- [Tree and waiting Spec header](tree-waiting-light.png).
- [Graph, inputs](graph-left-light.png).
- [Graph, dependents and keyboard focus](graph-right-light.png).

[The interaction record](interaction.json) retains the native assertions:
six graph nodes, isolated Tree only excluded, Tab revealing the last column,
Return selecting the pinned draft Spec, Approve keeping that tab while waiting,
and explicit Dispatch accepting and selecting the disposable stub's agent tab.
Both horizontal positions were inspected in the graph captures. The native
driver did not establish both-direction wheel movement; its measured positions
are retained rather than reported as a pass. The rendered test injects wheel
events in both horizontal directions, then both vertical directions with a
40-dependent graph, and asserts that each reversal restores the original node
position. It also asserts the focused node remains inside the viewport.

Native review found and fixed offscreen keyboard focus. Graph uses a native
two-axis viewport and the shared horizontal/vertical scrollbars, revealing the
focused node on both axes once per focus change. The existing
Tree geometry test now measures from the new view switch instead of the panel
top. No other Tree geometry changed.

## Design review

| Gate | Result and evidence |
| --- | --- |
| Hard gates | PASS: native builds and six inspected captures; existing contrast tokens, explicit empty/error/loading states, visible keyboard focus, and working Tree/Graph, Return, Approve and Dispatch controls. No fabricated claims, assets or web navigation. |
| Purpose | PASS: shared icons and semantic inks identify state; dependency arrows encode direction; the capsule changes view; existing system type, spacing, row corners and focus outlines keep the graph part of the workbench. |
| Liveliness | PASS: ENERGY 1 / RHYTHM 1 / MOTION 1; selected work is the focal content, depth spacing expresses dependencies, and existing status marks supply the accent and motif. |
| Craft | PASS: row counts retain alignment, input detail is behind selection, both native appearances are inspected, and the native approval/dispatch flow is recorded. In-process scrolling assertions belong to the final Treadle check. |

The final committed-tree check result is recorded on the Treadle step board;
captures and focused runs do not substitute for that gate.
