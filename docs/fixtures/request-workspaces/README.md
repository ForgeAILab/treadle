# Request workspace review fixture

The app fixture seeds `request`, a pending plan with two steps under App.
Launch the worktree build with `--fixture <temporary-directory> --screen specs
--select request --projects 1`. Use the normal `treadle cua launch`, capture
and close commands described in [app/DESIGN.md](../../../app/DESIGN.md).

For the full creation and approval flow, this directory's `agent.sh` is a
local scripted agent. It makes no model or network calls. Copy it to the
fixture's temporary directory, make it executable, and set only that disposable
project's `agents.codex.command` to its absolute path. Set
`requests.approve_plan` to true. Keep the normal `codex` profile. The script
adds two steps, submits a plan, waits for approval, then starts step 1. It also
accepts and resubmits send-back feedback.

Open New workspace with Cmd-N, enter `Fix the flaky login test. Keep the
assertions.`, and inspect the derived name/branch, selected profile, read-only
Review line and checked Ask me before starting. Start creates an automatic
task under Unassigned. Its proposed steps and actions appear in Specs.
Approve starts the scripted worker's first step. Close the fixture after review.

The capture set covers the Request form, the pending plan with its actions,
and the request running after approval. The text in the terminal is fixture
output, not evidence of a real login test run.

- [Request form](request-form.png): derived name and branch, remembered profile,
  read-only Review line and visible approval checkbox at 1441 × 920.
- [Pending plan](plan-pending.png): two proposed steps, row actions and the
  trailing sidebar phase glyph at 1645 × 985.
- [Approved request](request-approved.png): the approval receipt, Working phase
  and first step in progress at 1645 × 985.

The live pass also opened the pending step's Rename/Remove context menu and
the Send back note box. API inspection confirmed that feedback persists in
the brief, the scripted agent resubmits its plan, and approval consumes one
queued message before starting step 1. Root tests cover busy/dialog delivery
guards, duplicate approval, step edits and workspace/profile/project precedence.

For unbundled fixtures, select the main 1441 × 920 window from `cua apps` and
use its explicit window id. A pid can select a temporary auxiliary window.
All fixture processes were closed after inspection.

UI delivery gate:

- Hard gate PASS: the captured form has labeled native controls, a visible
  checkbox and inline errors; all three screens were inspected for clipping.
- Purpose PASS: existing workbench tokens and components keep the request in
  its project popover and the approval beside its proposed steps.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1; request text is the form's
  focal point and the accent identifies pending plans.
- Craftsmanship PASS: captures are native window output; API and transport
  coverage verifies the actions and lifecycle guards. Fixture text is labeled.
