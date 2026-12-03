# Tabs, panes and side panels

Captured on 2026-10-29 in a disposable native fixture. The two workers are live
Shell agents in Default and Fixture workspace; no model service was used.
All screenshots are 1441 × 920 PNGs, including the native window edge.

| Capture | Evidence |
|---|---|
| [Tab drag](drag-preview.png) | A tab-title preview and the top split zone, using the existing accent and selection colors |
| [Two workspaces](two-workspaces.png) | Separate Shell agents, each with its own tab strip and workspace context |
| [Narrowed panels](narrowed-panels.png) | Projects at 160px and the right panel at 240px; terminal content gets the freed width |
| [Restored layout](three-panes-restored.png) | Three panes after restarting the app process; the same 160px and 240px widths were restored |
| [Middle-tab menu](middle-tab-menu.png) | Plain close rows, shortcut, pane moves and shell metadata actions on a middle tab |
| [Bulk-close confirmation](bulk-close-confirmation.png) | Confirmation anchored to the clicked tab, with the target count, agent/workspace name and all three choices |
| [Renamed shell](renamed-shell.png) | “Build logs” after typing the name, pressing Enter and refreshing the tab in the native app |

The fixture supervisor kept its daemon alive while ordinary app processes were
closed and relaunched with the fixture's isolated HOME. This exercises window
persistence with live terminals. Missing-terminal pruning on daemon restart is
covered separately by the persistence and pane-model tests.

Native checks used `treadle cua` clicks, drags, shortcuts, AX inspection and
screenshots. Capturing during a drag used the disposable fixture daemon's CUA
endpoint because actions on the same task are serialized. Screenshots were
opened and inspected, rather than inferred from successful commands.

- Cmd-D and Cmd-Shift-D created right and lower panes. Centre drops moved tabs
  and removed empty source panes. The tab menu's “Move to new pane down” also
  created a pane; the menu listed the other pane destinations.
- Cmd-Opt-arrows moved focus. Cmd-Shift-] selected the next tab in the pane.
  Cmd-W closed a shell, and Escape cancelled an in-progress tab drag.
- Pane-divider dragging changed two neighbouring widths from 405/405px to
  305/504px. Double-click restored equal 405px panes.
- Side-divider drags stopped at 160/240px. Double-click restored 250/380px.
  Both handles exposed 6px AX splitter bounds around their 1px visible lines.
- The daemon's terminal registry showed visible PTYs growing from 48 to 60
  columns after narrowing the side panels. Hidden tabs retained 48 columns.
  A shell opened in a 405px-wide, half-height pane started at 48 × 22.
- AX groups reported “Pane 1, Default”, “Pane 2, Default” and
  “Pane 3, Fixture workspace”. The title, Changes branch and sidebar selection
  followed focus. The GPUI regression also checks the Changes subscription.
- Before and after the final restart, AX reported two 520 × 428px panes and one
  520 × 858px pane, with Projects at 160px and the right panel at 240px.

Validation:

- Root: `cargo test --offline -- --test-threads=1`: 257 unit tests and 32
  integration tests passed; one nested-sandbox test was ignored.
- App, from `app/` with its pinned toolchain:
  `cargo test --release --offline -- --test-threads=1`: 300 unit tests and 2
  protocol tests passed. `cargo build --release --offline` passed.
- Both format checks and `git diff --check` passed. Successful build and app
  test logs contained no compiler warnings.

Design gate:

- Hard gate PASS: native captures and interaction checks show bounded panes,
  working controls, accessible labels and keyboard alternatives.
- Purpose gate PASS: existing theme tokens, typography and tab geometry are
  retained; accent outlines and selection fill identify the drop operation.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 match the documented compact
  workbench; feedback follows the pointer without decorative animation.
- Craftsmanship PASS: model, PTY, GPUI and native checks cover moves, empty
  contexts, resizing, focus and restoration. Captures use disposable project data.

The revised tab-menu captures use a live Shell agent and two shell tabs in the
first pane, plus a shell in the second pane. Close All in This Pane on the
middle tab opens a confirmation for the first pane's three tabs. It names the
Shell agent and Fixture workspace, and offers Cancel, Keep agents and Stop and
close. The popover uses the single-agent confirmation's material and geometry,
with enough width for three buttons. The menu has no secondary descriptions.
The old skipped-agent notice and capture were removed.

Added tests cover all three bulk scopes, missing and closing tabs, finished
and hibernated agents, working/waiting/compacting agents, pane boundaries,
actual menu order and disabled rows, and Hibernate/Wake availability. Six GPUI
tests render the confirmation and click each button, exercise Escape and an
outside click, check immediate closing without a popover when no agents are
active, and check the three-name limit plus the remaining count. Request
assertions verify that Keep agents sends only shell/inactive-agent closes and
Stop and close uses the normal kill route for active agents. Cancel sends no
requests and restores terminal focus. The GPUI
rename regression submits Enter through the input's event subscription,
validates a blank name, preserves modal focus, checks the PATCH body, and waits
for the daemon response before asserting the updated tab title. The daemon
also tests shared shell titles and invalid-name rejection.

For the confirmation revision, the app suite passed 311 unit and
2 protocol tests. The root rerun passed 259 unit and 32 integration tests, with
one existing nested-sandbox test ignored. Its first run hit the setup-cancellation
timing test's timeout; that test passed separately, then the complete root suite
passed without root source changes. Both builds passed without compiler warnings.

The rename repair adds rendered keyboard tests, rather than only emitting an
input event. The test types a name and presses Enter, checks the PATCH request,
holds the response while pressing Enter again, then checks the new tab title
through stale and fresh shell syncs. A second test types a name and presses
Escape, asserting that no request was sent. The original failure reproduced in
this harness: the single-line input propagated Enter into the shared dialog's
generic Confirm-and-dismiss action before its deferred PressEnter listener.
The form now handles that action before dismissal. Successful titles ignore
older poll results until the daemon acknowledges the name; subsequent external
renames are accepted normally.

For the native capture, the fixture started a live shell. Rename was opened
from its tab menu, “Build logs” was typed and submitted with Enter, and the tab
was refreshed with Cmd-Shift-]. Both the refreshed AX label and the daemon's
shell registry retained the name. The integrated tab menu also exposed Reset
terminal modes alongside the common tab actions. Fixture apps and their daemon
were closed after capture.

Final integration verification includes main's Ghostty model, profiles, agent
updates/tell, adapters, Settings scopes, terminal-mode recovery and review phases. Conflict
resolutions retain pane-specific launch sizes, adapter/session environment
expansion, fixture persistence, and reset/review controls on terminal tab menus.
The additional pane-selection regression checks that owner and guest task clicks
focus their existing agent pane before a state sync can restore an older tab.

- `cargo test --offline`: 306 unit and 45 integration tests passed; one existing
  nested-sandbox test remained ignored.
- `bash app/scripts/test.sh`: 349 unit and 2 protocol tests passed, including the
  final daemon leak check. Both suites and the release build had zero compiler warnings.
- The worker used serial tests and the temporary Zig cache/mktemp build aids
  described in the Ghostty sandbox notes, with canonical `/private/tmp` paths.
  Since sysmond was unavailable, the runner's fail-closed lsof fallback checked
  daemon log descriptors. It rejected a deliberately held test daemon and passed
  after shutdown; parser fixtures also cover deleted and unreadable records.
