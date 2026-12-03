# Treadle workbench — Zed reference

Home is a project row with its own Default and throwaway workspaces, using the
shared House mark, activity dot, row actions and terminal tabs. Its page keeps
the projects overview and shows these workspace rows in place of a separate card.

“Since you last looked” uses the report's existing section heading, system
type, semantic status ink, ROW_RADIUS and 4/8/12px spacing. It precedes the
report heading, with eight chronological rows and Show all. Whole-row hover
includes the prompt and its option controls. Needs wrap; compact ages use
DETAIL_TEXT and MUTED. Standard buttons retain keyboard focus and disabled
states. ENERGY 1 / RHYTHM 1 / MOTION 1: changed records are the focal content,
with no additional badges, colours or motion.

Attention ages use DETAIL_TEXT and MUTED beside agent and workspace names and
in the Monitor status cell. They show the daemon's shared timestamp as compact
minutes, hours or days, with “Waiting for you” in the tooltip. The workspace age
is its oldest open member need, so forgotten questions remain visible. Needs
you sorts by that timestamp across the window's projects. Existing row heights,
spacing and truncation apply. ENERGY 1 / RHYTHM 1 / MOTION 1: semantic status
ink remains the focal accent, with no added badges or animation.

Unseen attention keeps the existing mark at its semantic colour. A seen mark
uses MUTED, with the same glyph, size and position on agent rows, workspace rows
and Monitor. The existing icon activity mark follows that same ink rule;
no extra badge or dot is introduced. This keeps acknowledgement visible without
hiding an unresolved question. A continuous second of foreground selection
acknowledges the displayed identities. Mark as unseen holds until the user
leaves and returns, so the manual action remains useful.

View > Next Needing You and Cmd-Shift-U share one action, available from terminal
and text-input focus. Only the active workbench window handles it. Its projects
provide the targets, with blocked work before merge holds, review results and
other unseen completions, oldest first in each group. Selection opens the
source agent tab. Polls never move selection. With no target, the existing status
bar replaces its summary with “Nothing needs you” for three seconds; no popup
or new motion is introduced. These rules keep navigation explicit and preserve
the workbench's keyboard focus and quiet status hierarchy.

Remote access is an app-only General page beside Projects. It uses the existing
settings rows, switches, body typography and 4/8/12px spacing: connection facts
need the same hierarchy as machine facts. Green means a daemon-confirmed HTTPS
self-check with a fresh timestamp; unverified and off use muted text. Pending
writes keep the confirmed switch value and disable duplicate submissions.
Address, verification and inline errors share the existing row controls.
ENERGY 1 / RHYTHM 1 / MOTION 1: the access switch is the focal control; section
spacing separates access, connection, pairing, devices and recent actions.
No new color, typography or motion tokens are needed.
The pairing pane uses a white QR quiet zone with four modules of padding and
integer 3px black modules so scanners can read it; these encoding colors do not
follow the theme. Phone name and the matching six-digit code replace the QR
after submission. Device rows use whole-row hover and the existing inline
destructive arming, with scope beside the name and added/seen times below.
Recent actions use the same compact rows for action/result and source/time.

Plan review uses a dedicated rectangular tab, titled `Plan`, with ListChecks.
Its document is the focal point, rendered with the spec preview's Markdown
style. Several documents use the Settings capsule geometry and short filenames;
file-name tooltips stay short. The plan tab menu offers Copy path and Reveal in Finder for the selected document. Proposed steps are a compact numbered list below
the document. The bottom action bar stays outside the scroll area, with existing
Approve and Send back buttons. Send back expands an inline Input;
Runs with and each shared-file Lead use the existing compact picker. The header
has the project plan-approval switch; its confirmed value stays visible while
saving. Shared files appear only for overlap, listing paths and peer branches.
Owns and shares remain beside the proposed steps. Approval closes the tab.
Daemon results replace unavailable actions,
and changed snapshots offer Reload plan. Existing tokens, system type and
4/8/12px spacing apply. ENERGY 1 / RHYTHM 1 / MOTION 1: the workbench's quiet
surfaces keep long plans readable, with ACCENT reserved for the primary decision.

Overlap uses a dedicated closable rectangular tab, `Overlap: <peer name>`, one
per workspace and peer. `Open overlap` on the conflict mark selects it without
opening Report. Names follow the sidebar rule; `main` stays literal. The existing
AMBER TriangleAlert identifies a live conflict; the existing document icon is
used after it clears. A Report section heading, plain file rows with available
+/− counts, and the existing land-first, Resolve and Ignore controls keep the
early decision together. Cancel shared part appears while pending.
The top row puts `Tell agent` at the right, using the existing outline button.
It disables while sending and while the paths/functions/risk fingerprint matches
the last request. Verified delivery shows muted `Told <relative time>`; pending
delivery says `Waiting for delivery`. This keeps an explicit action beside its
receipt without introducing another status mark. A normal click on the trailing
row icon opens this tab; its context menu keeps Resolve and Ignore on right-click.
Report and notification overlap links select the same per-pair tab.
File clicks reuse Changes' diff-at-conflict
reader. Agent-told detail stays on one muted line; pending controls disable and
errors stay inline. Live updates end with `No conflict with <peer name> now`.
Report keeps its Overlaps section. Existing type, row hover/focus, count ink and
4/8/12px spacing apply. ENERGY 1 / RHYTHM 1 / MOTION 1: the conflict heading and
files lead, with no new colours, glyphs or decoration.

Folder workspace copy-back uses a report footer outside the page scroll area,
so the same action survives report page changes. Existing Button variants,
PANEL/BORDER/MUTED/RED tokens, UI_TEXT/DETAIL_TEXT and SPACE_1/2/3 apply.
The primary decision is `Copy files to main folder`; its caption explains that
success settles the workspace. Conflicts use plain file rows and the existing
button selection state for Keep main or Use workspace. The list scrolls after
six ROW heights, keeping the action reachable in a short window. Pending writes
disable every choice and submit control; failures stay inline. ENERGY 1 /
RHYTHM 1 / MOTION 1: no new colour, icon, typography or animation is needed.

Workspace names use an explicit short label, then the branch without `treadle/`,
then the task title. The sidebar, title bar, report heading and first Merge row
line share this rule. Titles in tooltips are capped at 60 characters; full titles remain below report headings.
All workspace references use this name; task ids appear in workspace row tooltips
as `<name> (<id>)` (Specs task rows add `: <title>`), in selectable Report header
metadata in MUTED at SMALL_TEXT, and in agent session details on the Agents page.
The CLI keeps task ids.
New-request branches use the first sentence's first five words. The branch
preview remains one line and elides within its container.

Agent rows and terminal tabs name their own task: the short label, then the spec
file stem, then the title clipped at `Limit::Row`. Owners and agents whose task
name equals the workspace name show their profile instead. Manual agents in
Default also keep their profile, falling back to the CLI name. Reviewers read
`Review` for the owner or `Review · <task name>` for a member. Repeated names in a workspace receive ` 2`, ` 3` in creation order.
Logos continue to identify the CLI. Agent rows have no status text after the
name; the dot and trailing mark show status. Hover and accessibility text read
`<name> · <profile> · <status name>`, clipped at `Limit::Tooltip`. Monitor and
Report's Agents page share these names.

The daemon's `workspace_status` is the presentation source on every workspace surface.
Agent rows and tabs use `workspace_status.agents[].status`, which contains only
the agent's own state. Merge warnings stay on the branch and count once in
attention totals. A live agent resolving conflicts is ordinary work; its current
step explains the repair. Worker checks show Checking and real questions show Needs you.
The shared pure `display()` in `src/workspace_status.rs` maps daemon facts to labels.
The gate is derived on each read. Precedence is settled, merged, merge failures/holds, merging/queue, explicit workspace wait,
review findings/fixes, human attention, review, unfinished work, done. Owners
aggregate workers in the daemon; a passed review cannot hide a merge hold.

The Check tab uses the existing terminal geometry and appears without selection.
Its marks follow the Status marks table below. The result remains available
after exit. The tab is read-only; its tooltip names the result
only, such as “Check running” or “Check passed”. Closing hides an active check. A later run
replaces its content and restores a closed tab without stealing selection.
Check status and report log controls focus the Check tab, or open the log file
after the tab is closed. They retain standard keyboard focus and button states.

Held merges form the first group in Merge, above the numbered queue. Their
short reason uses AMBER; activating the reason opens the Check tab or log.
Merge lists only workspace rows, with no file lists or error banner; paths stay
in the report's Files page and the merge record. Held, conflicting, check-failed
and request-failed rows replace the capsule's merge icon with TriangleAlert and
use the label “Retry”. Held and conflict icons use AMBER; check and request
failures use RED. The tooltip and accessible name say “Retry merge”; the Report shows the reason. The same 24px
capsule appears in the report header and retries the existing action.
Queue pills use only the daemon's position and count
ready work. A worker check uses accent Checking; train and landing
checks use green Merging.
Auto-merge authorization preserves Working, In review and Fixing,
with no number. Status tooltips show only the short status name.
The compact 24px capsule uses the merge action icon plus “Auto”: outlined when off, with
“Merge when ready” as its tooltip and accessible name. Armed uses SELECTED fill
with ACCENT border, icon and text; hovering anywhere swaps only the action icon for X,
retaining “Auto” and the capsule's width. Its tooltip and accessible name are
“Cancel merge”. Queue numbers, Merge and menus
retain their existing appearance and actions.
The report header shows one status. Its settlement line shows the exact local settle time.
An agent's Reply need appears below its report table row as wrapped report prose,
one line per question or option. It uses TEXT and the existing body size and
4/8px spacing. The existing amber Needs you mark identifies the attention state.
The Plan runner and lead pickers use the shared compact control, with disabled
submission and inline errors while saving. No new tokens or motion. Existing
flat rows, system typography and 4/8/12px spacing keep the command readable
within narrow panels. ENERGY 1 / RHYTHM 1 / MOTION 1: semantic ink explains
ongoing work and its result; no new visual tokens are needed.

## Status marks

This is the visual contract for sidebar rows, Specs rows, center terminal tabs,
Report status chips and the Merge inspector tab.
During active work, the Report header retains its agent activity icon beside
the workspace chip.
The table is checked against `MARKS` in `src/ui/status_marks.rs` by the rendered
`status_marks_match_design_and_every_rendered_row_state` guard. Update both
together when the intended style changes. Status names, needs and meanings come
from the daemon; state keys below identify those canonical presentations.

A live conflict repair keeps its ordinary Working, Starting or Checking status,
without a separate “Resolving conflicts” label/key: **by design per the user
(lead-approved)**, superseding the original task text. Agent rows show only
their own state. The Merge inspector dot follows the selected pending branch's
daemon need (accent for active repair, amber for an unattended conflict). With
no pending branch selected it summarizes the queue. Its tooltip says “Merge needs you”, “Merges waiting” or “Merge”, without counts.

Automatic agent-error waits reuse the waiting mark and its short tooltip:
`Model busy`, `Usage limit` or `Retrying after error`. The workspace icon and
activity dot stay muted while it waits on its own retry; the agent keeps the
existing amber waiting mark. Pending retries do not count as human attention.
Exhaustion and non-retryable errors use `Agent error` and the existing Needs you
ink. Error lines, times and counts stay in the Report. Existing tokens and
ENERGY 1 / RHYTHM 1 / MOTION 1 apply.

<!-- status-marks:start -->
| Row | State | Icon | Icon ink | Dot colour | Trailing mark | Name |
|---|---|---|---|---|---|---|
| Workspace overlap | conflicting_overlap, resolving_overlap | TriangleAlert | AMBER | none | none | normal |
| Workspace overlap | clean_overlap, pending_overlap, unavailable_overlap, ignored_overlap | none | MUTED | none | none | normal |
| Project | working | Folder | row ink | GREEN | none | normal |
| Project | idle, reconnecting | Folder | row ink | MUTED | none | normal |
| Project | waiting | Folder | row ink | AMBER | none | normal |
| Project | disconnected | Folder | row ink | RED | none | normal |
| Project | check_waiting | Folder | row ink | MUTED | Clock (MUTED) | normal |
| Default workspace | starting, setting_up, working, reviewing, fixing, checking | House | MUTED | GREEN | none | normal |
| Default workspace | draft, idle, hibernated, exited, done, workspace_wait, review_queued | House | MUTED | MUTED | none | normal |
| Default workspace | plan_pending | ListChecks | AMBER | AMBER | ◐ | normal |
| Default workspace | waiting, no_plan, changes, review_blocked, awaiting_you, agent_error | House | AMBER | AMBER | ◐ | normal |
| Default workspace | retrying | House | MUTED | MUTED | ◐ | normal |
| Default workspace | stuck, setup_failed, blocked | House | AMBER | AMBER | ! | normal |
| Workspace / branch | starting, setting_up, working, reviewing, fixing, checking, merging | GitBranch | MUTED | GREEN | none | normal |
| Workspace / branch | draft, idle, hibernated, exited, done, workspace_wait, review_queued, ready, merge_queued | GitBranch | MUTED | MUTED | none | normal |
| Workspace / branch | plan_pending | ListChecks | AMBER | AMBER | ◐ | normal |
| Workspace / branch | waiting, no_plan, changes, review_blocked, awaiting_you, held, main_failing, queue_stopped, agent_error | GitBranch | AMBER | AMBER | ◐ | normal |
| Workspace / branch | retrying | GitBranch | MUTED | MUTED | ◐ | normal |
| Workspace / branch | stuck, setup_failed, blocked, conflicts, check_failed | GitBranch | AMBER | AMBER | ! | normal |
| Workspace / branch | merged | GitMerge | MUTED | MUTED | none | normal |
| Workspace / branch | settled_unmerged | GitBranch | MUTED | none | none | normal |
| Workspace / branch | settled_merged | GitMerge | MUTED | none | none | normal |
| Workspace / branch | check_waiting | GitBranch | MUTED | MUTED | Clock (MUTED) | normal |
| Agent / Reviewer agent | starting, working, checking | CLI logo | CLI colour | GREEN | none | normal |
| Agent / Reviewer agent | draft, idle, exited | CLI logo | CLI colour | MUTED | none | normal |
| Agent / Reviewer agent | hibernated, paused | CLI logo | CLI colour | MUTED | none | MUTED |
| Agent / Reviewer agent | waiting, retrying, agent_error | CLI logo | CLI colour | AMBER | ◐ | normal |
| Agent / Reviewer agent | stuck | CLI logo | CLI colour | AMBER | ! | normal |
| Shell | working | Terminal | row ink | GREEN | none | normal |
| Shell | idle, exited | Terminal | row ink | MUTED | none | normal |
| Run | working | Play | row ink | GREEN | none | normal |
| Run | idle, exited | Play | row ink | MUTED | none | normal |
| Check | waiting, idle | Terminal | row ink | MUTED | none | normal |
| Check | working | Terminal | row ink | ACCENT | none | normal |
| Check | passed | Terminal | row ink | GREEN | none | normal |
| Check | failed | Terminal | row ink | RED | none | normal |
| Specs task | starting, setting_up, working, checking, reviewing | `●` | ACCENT | none | none | normal |
| Specs task | merging | `●` | GREEN | none | none | normal |
| Specs task | draft | `·` | MUTED | none | none | normal |
| Specs task | idle | `○` | MUTED | none | none | normal |
| Specs task | hibernated | `◇` | MUTED | none | none | normal |
| Specs task | exited | `✕` | RED | none | none | normal |
| Specs task | setup_failed, stuck, blocked, conflicts, check_failed | `!` | AMBER | none | none | normal |
| Specs task | waiting, no_plan, plan_pending, changes, review_blocked, held, queue_stopped, agent_error | `◐` | AMBER | none | none | normal |
| Specs task | fixing | `◐` | GREEN | none | none | normal |
| Specs task | retrying | `◐` | MUTED | none | none | normal |
| Specs task | awaiting_you | `◐` | ACCENT | none | none | normal |
| Specs task | done, ready | `✓` | GREEN | none | none | normal |
| Specs task | merged, settled | `✓` | MUTED | none | none | normal |
| Specs task | workspace_wait, review_queued | `◷` | MUTED | none | none | normal |
| Specs task | merge_queued | `◷` | GREEN | none | none | normal |
| Specs module | quiet | Box | row ink | none | none | normal |
| Specs module | working | Box | row ink | ACCENT (trailing) | ● | normal |
| Specs module | waiting | Box | row ink | AMBER (trailing) | ● | normal |
| Specs architecture | quiet | Network | row ink | none | none | normal |
| Specs architecture | working | Network | row ink | ACCENT (trailing) | ● | normal |
| Specs architecture | waiting | Network | row ink | AMBER (trailing) | ● | normal |
| Specs goal | quiet | BookOpen | row ink | none | none | normal |
| Specs goal | working | BookOpen | row ink | ACCENT (trailing) | ● | normal |
| Specs goal | waiting | BookOpen | row ink | AMBER (trailing) | ● | normal |
| Specs review | running | `◐` | ACCENT | none | none | normal |
| Specs review | passed | `✓` | GREEN | none | none | normal |
| Specs review | changes | `!` | AMBER | none | none | normal |
| Specs review | failed | `×` | RED | none | none | normal |
| Specs review | pending | `○` | MUTED | none | none | normal |
| Center tab | Plan | ListChecks | MUTED | none | none | normal |
| Center tab | agent, reviewer, shell, Run, Check: all states | Same as associated row | Same as row | Same as row | none | normal |
| Report chip | workspace, Default, agent: all states | Same as associated row | Same as row | Same as row | none | normal |
| Merge inspector tab | empty | none | row ink | none | none | normal |
| Merge inspector tab | selected_repair, selected_repair_with_unattended, selected_guest_repair, aggregate_work | none | row ink | ACCENT (indicator) | none | normal |
| Merge inspector tab | selected_unattended, aggregate_unattended | none | row ink | AMBER (indicator) | none | normal |

SVG icons are 14px. Badge dots are 6px with a 1.5px background ring and 2px overhang.
The Merge inspector indicator is 6px without a ring.
Workspace and Default trailing ◐ marks use the activity dot's ink, including
muted retries and seen needs. All workspace surfaces aggregate members' seen
state with the same workspace-level helper.
MUTED `#a0a4ab`; ACCENT `#74ade8`; GREEN `#a1c181`; RED `#d07277`; AMBER `#dec184`.
Merged workspaces add a small verified check until settled. Settled workspaces have no activity dot.
Workspace rows show only the name. Hovering the row shows `<name> (<id>)`;
Default shows just its name. The row tooltip omits the title, branch, progress
and status; status marks keep their own tooltips, and details stay in the Report.
Agent badges stay at normal opacity when names are muted. Ended non-Check terminal views retain 55% opacity.
Center tabs share their row's icon and dot, with no trailing status mark. Active/inactive tab chrome keeps its existing ink.
Report chips share their workspace, Default or agent row's icon and dot, without trailing text marks or the merged check. Their coloured label names the state.
Visible ACCENT/GREEN Specs busy dots breathe together at 15Hz over a 2s cycle, from 40% to 100% opacity; reduced motion uses full opacity.
Specs metadata tags (draft, stale, deprecated), progress, ports, menus and close buttons retain their existing layout.
<!-- status-marks:end -->

The merge key `main_failing` uses the same marks as `held` on every surface.

A Specs row's activity dot says only `Needs you` (AMBER) or `In progress` (ACCENT)
in its tooltip and accessible label. Counts, status names and queue positions
stay in the task details; expand the spec row for each task's own mark.

The workspace overlap mark always says `Merge conflict`, including while a
shared part resolves. Its menu offers `Open overlap`, `Resolve` and `Ignore`;
multiple peers have disabled `With <workspace name>` headers, using the same
label or branch name as the sidebar. The land-first choice also uses that name;
literal `main` stays `main`. `Resolve` uses the default
base and stays disabled while pending. Peer, file and shared-part details open
in the Overlap tab, with the existing land-first choice beside Cancel shared
part. The Report's Overlaps section stays available. Existing TriangleAlert,
AMBER, Button, spacing and focus states
apply, with ENERGY 1 / RHYTHM 1 / MOTION 1: the mark identifies the conflict,
and the Overlap tab carries its details and ordering choice.

Every other status tooltip uses WorkspaceStatus::short_name() and updates while open. Detail remains in the Report. Progress counts, port chips, action icons and menus retain their layout.
Waiting checks add a trailing MUTED Clock at ICON size on the workspace and
project rows, using the overlap mark's icon helper. Its tooltip and accessible
name are “Waiting for check”. Clicking opens the workspace's Check tab, or its
Report when no Check tab exists. A conflict mark takes priority; its tooltip says only “Merge conflict”. Agent rows remain unchanged. Queue positions
and counts stay in the detailed views. Existing tokens and ENERGY 1 / RHYTHM 1 /
MOTION 1 apply: the quiet clock makes queued work visible without extra detail.
The [waiting check fixture captures](../docs/fixtures/check-wait-mark/README.md)
show the short tooltip, checking/idle controls and both clock actions.
Selected inspector tabs have one right BORDER divider and a BACKGROUND bottom
edge. Their fill ends at that divider; center tabs and the Changes switch keep
their existing single-edge geometry. Existing palette, compact rows and
ENERGY 1 / RHYTHM 1 / MOTION 1 remain the design contract.
Workspace members run alongside one another. A task gets an agent row and tab
when its agent starts; unstarted tasks keep their spec view. Independent rows
keep the daemon's member order. Explicit waits between workspaces use the
shared Waiting status and keep the paused agents' terminals available.
The existing row geometry, typography, colours and motion remain the direction.

Shells appear after agents beneath each expanded workspace, including Default,
using the same 28px keyboard-accessible tree row and the Status marks contract.
Titles use explicit names or foreground process names.
Counts continue to describe agent progress. Shell rows reuse tab focus and menus.
Run controls occupy the existing action area left of plus on every pane: Play
when stopped, Square when running, and a menu for Restart and Show Run tab.
Listening ports use compact mono chips on shell rows and tabs, keeping the
existing muted ink, spacing and focus treatment. These marks convey process
state and browser destinations without introducing new colours or decoration.
Run is hidden for an empty command. Its tooltip says “Run app” or “Stop app”. The Run commands menu shows the command as a muted heading and lists the ports; pending Run requests disable the button and errors show as
the title bar's inline error mark. The Run tab keeps its placement across
restarts, including restarts from the CLI. Port chips show two ports individually;
three or more use the first port plus a remaining count. Each tooltip names the port it opens; the context menu lists all ports. Chips use the system browser handler and Copy URL
uses the same localhost URL. Agent terminals use the Status marks contract.

## Inline errors

An error shows as a red ⚠ (`TriangleAlert`, RED, ICON) right after the name
of what failed: a section heading, a field's label, or the button whose action
failed. On a sidebar row (Home, a project) it joins the row's marks at the
right end: before Home's +, and after a project row's hover actions. Hovering or focusing the ⚠ shows the error as its
tooltip: its non-empty lines joined with " · " and clipped at
`Limit::Notification`. Its accessible name is `Error: <text>`. Where a Retry
exists, a ↻ (`RotateCw`) icon button follows the ⚠, runs the same action and
uses the Retry label as its tooltip and name. Both are tab stops. Error text
never goes below rows, headings, fields or buttons. A field's red border
stays, and `−N` deletion counts are not errors. Every view uses
`ui::kit::ErrorMark`, and a guard test fails on red error text.
`docs/inline-errors.md` lists each place.

## Loading views

While a surface's data has not come from the server, it shows a loading view
that says only that it is loading. It shows no text, and every view comes from
`ui/skeleton.rs`.

- **Bars:** the kit `Skeleton` in HOVER, 10px high, `ROW_RADIUS` corners.
  Bars pulse from full to half opacity over 2 s on the shared loop clock.
  Under reduced motion they hold still at half; a system Reduce motion change
  applies while the app runs.
- **Rows:** three rows in the geometry of the rows they stand for. Each has a
  14px icon square, a label bar of 56, 118 or 86px, and a trailing bar on rows
  two and three. The sidebar, Specs and Changes use tree rows; Home's
  workspace list uses its bordered rows. A group is one status named
  "Loading".
- **Spinner:** the kit `Spinner`, 16px, MUTED. It is centered in the terminal
  pane and the Specs graph.
- **Name bars:** before its state, a project shows its saved folder name. With
  none known, a 64px bar stands in, never "treadle" or "Project". Home's cards
  also use bars for the name and path, and lines for the activity. The status
  bar uses a 120px bar for its summary.

When each view shows:

- **Before the first state:** these surfaces load:
  - the sidebar under the project row;
  - the terminal pane, with New shell hidden;
  - Home's cards and workspace list;
  - the status bar, Specs and Changes.

  A diff fetched before the state does not show "No changes".
- **Loaded board:** the sidebar's rows give way to the skeleton only while a
  server start is in flight, or while the board poll is stale. The title then
  reads Starting server… or Reconnecting…. A stalled terminal stream keeps a
  current board. A plain stop keeps the rows at 55%.
- **Terminal pane:** a tab whose session has not come shows the spinner above
  New shell. New shell is disabled while a shell is pending.
- **Nothing loading:** a stop, a failed start or a failed attach before any
  state shows nothing under the row and an empty pane. The red badge, the ⚠,
  the title and Start server carry that state.

A skeleton never replaces an error, and errors keep the inline-error rule.
Real empty states such as "No changes" and "No saved output." stay as text.

To review these views in a fixture launch, hold the first state. Create an
empty file, then pass its path with `--env TREADLE_FIXTURE_HOLD_STATE=<file>`.
The state poll waits while the file exists, so delete it to let state arrive.
Create the file before launch. Once a state has arrived it is never cleared,
so holding later polls shows the stale-board view, not the first-load one.

## Code map

Agent pickers share the daemon's adapter catalog: Claude, Codex, Smith, other
agents alphabetically, then Shell. Launcher tiles wrap using the existing
card widths and 12px gaps so installed agents remain visible in narrow panes.
The plus menu and New workspace's Agent or profile picker hide missing commands;
the profile editor retains them with a plain “not installed” suffix. pi and
Grok use monochrome marks at the existing icon sizes; custom adapters use the
terminal icon to identify a CLI without implying a vendor. Existing typography,
colour tokens, hover and keyboard focus states apply. ENERGY 1 / RHYTHM 1 /
MOTION 1 keep the launcher consistent with the compact native workbench.

New workspace defaults to Request in a 360px popover. Request/Empty uses the
existing flat buttons; Request shows a multiline request, derived editable
Name, Branch, agent or profile picker and a muted read-only Review line. Empty retains
Name and Branch. Name follows the first request line up to 60 characters until
edited; Branch follows Name until edited. The last successful request profile
is remembered per project. Existing input, picker, error, focus and pending
states apply. Start is the primary action; no new tokens or motion are needed.
The Ask me before starting checkbox defaults from profile then project. Project
and global Workspaces settings expose the default; profile settings offer Use
project setting, Always ask and Start without asking. Plan pending belongs in
the Specs task row: accent ◐, explicit label, proposed steps expanded below.
Approve and Send back appear on hover or selection and in the task context
menu and report header. Sidebar marks follow Status marks. Pending step menus offer Rename and Remove. Send back
and Rename use the existing 360px Dialog, input, Cancel, pending and inline
error patterns. Labels keep the action accessible independently of colour.

- `src/main.rs` starts the app. `src/ui/mod.rs` owns the root view, layout,
  shared state and UI helpers; `src/ui/project.rs` handles project polling,
  terminal sessions and selection.
- `src/ui/title_bar.rs`, `sidebar.rs`, `status_bar.rs` and `terminal_panel.rs`
  each render their panel. `src/ui/specs/` owns `specs_panel.rs`,
  `changes_panel.rs`, the `spec_tree.rs` graph projection and the read-only
  `spec_preview.rs` markdown preview.
- `src/ui/commands.rs` and `project_actions.rs` handle actions and menus.
  `workspace_ui.rs` and `empty_workspace.rs` handle workspace presentation.
- `src/ui/project_window.rs` owns the project window and project list;
  `project_window/initialization.rs` handles initialization, `project_empty.rs`
  the empty window and `window_chrome.rs` the shared window surfaces.
- `src/settings/pages/` contains settings pages, one module per page. `src/monitor/projects.rs`
  contains the multi-project Sessions table. Tests live beside their code;
  `src/ui/test_support.rs` holds shared UI test fixtures.

## 1. Reference and purpose

`zed-ref.png` defines the dark material and compact chrome. The local Zed
source was consulted for measurements and interaction patterns only; this
implementation is original. Keep projects → workspaces, persistent terminal
tabs, Specs and Changes. The plan tree remains the main information surface.

## 2. Geometry

Use a single-line 34px native title bar, a 32px rectangular tab bar, 28px
panel/tree rows and a 28px bottom status bar. Projects is 250px; the right
dock defaults to 380px. Projects resizes from 160 to 480px; the right dock
from 240 to 640px. A 6px hit area surrounds each 1px divider and uses the
horizontal resize cursor. Dragging stops at the limits and reserves at least
320px for terminals (or the pane tree's larger minimum). Double-click resets
250/380px. Saved widths survive collapse, project switches and app restarts;
temporary window constraints do not overwrite them. Specs/Changes share a
strictly clipped dock in a 60/40 split.
Each has an independently bounded scroll viewport. A single visible panel
fills the dock. Both hidden return its width to the terminal. No edge rails.
Projects, Specs and Changes keep their scroll handles in the view state,
including while their panels are hidden. Save offsets before hiding and
restore after remount layout attaches the handles again.
Grid measurement mode keeps its terminal grid and no inspector/status bar.

Terminal panes use the existing 32px tab strip and terminal material. A tab
drag carries its title in a bordered TAB_BAR preview. The outer quarters of
a pane split left/right/top/bottom; its centre and tab strip move a tab.
The destination uses a translucent SELECTION fill with an ACCENT outline.
These marks explain the pending operation; there is no insertion marker or
tab reordering. Escape cancels. Each pane retains a plus and command chevron.
Pane groups are named `Pane N, <workspace>`; tab menus provide equivalent
move and split commands. Pane dividers use a 1px BORDER line and a 6px resize
hit area. Minimum content is 20 columns by 6 rows. Double-click evens a split.
The focused pane drives workspace context. Layout and panel widths persist
per project window; restoring drops missing tabs. ENERGY 1 / RHYTHM 1 /
MOTION 1 preserve the compact workbench and immediate interaction feedback.

Each pane can mix tabs from any workspace in its project. A tab has one
placement: selecting it elsewhere focuses its existing pane. Sidebar workspace
selection replaces the destination pane's tabs with that workspace's tabs,
including replacing tabs dragged in from another workspace. A remembered tab
already placed elsewhere focuses its existing pane. Other panes retain their
tabs. Mixed tabs created by dragging survive polling until a sidebar selection
replaces that pane. Selecting a workspace with no tabs shows its empty page.
Settled workspaces leave every pane on the next poll unless selected. Old saved
layouts receive the same settled-tab cleanup on polling and replacement on
selection. Title bar, Changes and sidebar selection follow
the focused pane's active workspace. The pane's plus uses that workspace too;
keep its tab-bar action area available for the future run button. Moving or
closing the last tab removes its pane and gives the space to its neighbour.

| Shortcut | Action |
|---|---|
| Cmd-D | Split right using the workspace's next tab, or a new shell |
| Cmd-Shift-D | Split down using the workspace's next tab, or a new shell |
| Cmd-Opt-arrow | Focus the neighbouring pane in that direction |
| Cmd-Shift-[ / Cmd-Shift-] | Previous / next tab in the focused pane |
| Cmd-W | Close the focused tab, retaining agent-close confirmation |
| Escape | Cancel a tab or divider drag |

Tab context menus offer “Move to new pane right”, “Move to new pane down” and
“Move to pane N”. Dropping on the same tab bar does nothing. Tabs retain the
workspace projection's creation order; drag order is never stored. Each visible
terminal measures its own pane and resizes its PTY. Hidden tabs keep their last
size, and newly opened shells or agents start at the focused pane's measured
size. Grid mode retains its existing separate layout.

`projects.json` stores each project's pane tree, active tabs, focused pane and
preferred side-panel widths alongside its window selection. Restore removes
missing tabs and collapses their empty panes. Panel toggles retain the preferred
width; a temporary window constraint only changes the effective width. Pane
ratios are also clamped against both subtrees' minimum content sizes.

Tab context menus start with Close (Cmd-W), Close Others, Close to the Right
and Close All in This Pane, then a separator and pane moves, then another
separator and Rename for live shells, Copy Working Directory and Reveal in
Finder. Agent menus end with Hibernate or Wake. Disabled rows remain visible.
Bulk close only affects the clicked pane. With active agents among the targets,
a confirmation popover anchors to the clicked tab and names up to three agents
and their workspaces, then “+N more”. Cancel, Escape or an outside click cancels;
Keep agents closes only shells and inactive agents; Stop and close stops and
closes every target. Without active agents, close immediately. The menu rows
carry no explanatory text. Single-agent close retains confirmation for busy or compacting
agents, with “Stop and close”. Every Stop agent entry uses that same busy test;
idle agents stop immediately. Close project uses the same busy-agent count in
Settings, the sidebar and File menu, and closes immediately when none are busy.
Settle with uncommitted files offers “Settle anyway” at the invoked control on
every surface, including Specs, agent rows and Monitor. Rename uses the existing Input and Dialog with a prefilled shell
title, Rename/Cancel controls, inline validation and pending/error states.
Enter in the field submits and stays open until the response; repeated Enter
while pending does nothing. Escape cancels. Successful names survive stale
shell-state polls until the daemon reports the new title.

## Read-only files

Image files and report thumbnails use the same center tabs, with an image icon
and basename. The image is the focal point on BACKGROUND; Fit contains it and
caps scale at 100%. Loading and missing-image states include the path. Compact
muted controls retain the existing type, colour and spacing tokens, ENERGY 1 /
RHYTHM 1 / MOTION 1, so inspection adds no competing decoration.
The bottom-right muted Fit/percentage control toggles Fit and Actual size.
An adjacent n / m label appears only for groups. Cmd-plus/minus, Cmd-0,
pointer-centred pinch and Cmd-scroll control scale; drag and plain scroll pan
only the oversized axes. Arrow keys page within a review or evidence group,
updating the current tab's filename. Copy image, Reveal in Finder and Open in
Preview belong in the existing tab menu.

After a settled workspace's worktree is removed, text and images read the
task's saved final commit. The common header has no settled banner. Its Open
on main icon says “Open on main” or “Not on main”. Muted header text shows “branch @ short-sha”, or “main (commit unavailable)” when the saved commit is gone.
Deleted and absent files have explicit text states; the action is disabled
when main has no file. The Files
tree uses the main checkout with “Worktree removed when settled · showing main”
above its rows. These labels explain the source without adding new colours or
geometry. Live missing files say “File not found”.

Files share the pane's 32px tab strip with agents and shells. A file tab uses
the file icon and its basename as both title and tooltip. Existing drag, split, move, cycle and close controls apply to
files. Closing a file releases its viewer without issuing a terminal command.

Text and image viewers share one 28px header. The left side shows the workspace-
relative path as breadcrumb segments with muted directories and chevrons and
the filename in TEXT. When space shrinks, leading directories collapse to “…”
before the filename is shortened. The path never wraps. The right side is one
fixed icon group: Open on main for settled files, Reveal in Files, and Copy
path. Every icon has a tooltip. Reveal opens the Files inspector, expands the
ancestors and selects the file; ignored entries become visible when needed.
Source-specific Open in Editor, Toggle Word Wrap and Toggle Markdown Preview
actions live in the file tab menu. Open in Editor parses `$VISUAL`, then `$EDITOR`,
as a program and arguments; it passes the path as a separate argument. When
neither is set, it uses the system file association. The source stays read-only.
The editor provides selectable text, copy, line numbers, Cmd-F with next and
previous matches, and a wrap toggle. Ctrl-G or Cmd-L opens the line field;
Enter navigates using one-based line numbers and Escape dismisses the field.

gpui-component's Apache-licensed tree-sitter highlighter provides Rust,
TypeScript/TSX, JavaScript, JSON, TOML, YAML, Markdown, Python, Go, Bash, CSS,
HTML, Swift, C and C++ grammars. Other extensions use plain text. Syntax,
gutter, caret, selection and active-line colours map to the existing theme
tokens. Source uses 13px JetBrains Mono to match terminal code. Wrap starts off
so the first viewport does not shape every line of a large file.

Reads run in background jobs and text is capped at 2 MiB. Larger files,
NUL-containing files and invalid UTF-8 show their byte size and Open in Editor.
PNG, JPEG, GIF, SVG and WebP use an image preview. Markdown's Source/Preview
switch uses the same selectable Markdown renderer and style as spec previews.
A 750ms metadata check reloads changed files, preserves source selection and
scroll, and shows muted Reloaded text in the header for two seconds. Copy path keeps its action-only tooltip. Loading and file errors remain
visible in the tab. Reloading a hidden tab does not take keyboard focus.

The upper right inspector has Specs, Files and Merge tabs in a 32px TAB_HEIGHT
strip. Flat cells reuse terminal tab chrome: BACKGROUND and TEXT for selection,
TAB_BAR and MUTED otherwise, HOVER only on inactive cells, and BORDER dividers.
Each cell reserves the same width across selection and count updates; the count
stays inside Merge's cell. Merge reserves a 24px count slot beside its label at
all times. Its notification bubble sits at the label's upper right: 16px minimum
width and height, 4px horizontal padding, rounded ends, 11px white text on ACCENT.
It counts queued, ready and held workspaces and is absent at zero. The reserved
slot and absolute bubble keep the tab cells and label fixed as counts change.
Square corners and a content-coloured bottom edge
join the selected cell to its panel. Native Tabs/Tab retain keyboard focus and
selection semantics. This keeps panel switching stable at the 240px dock minimum.
Files follows the
focused pane's workspace, using the main checkout for Default. Its virtualized
gpui-component tree reads each folder only when expanded. A disabled loading
child keeps unopened folders expandable; empty folders have an explicit state.
Gitignored files are hidden until Show ignored is selected, and `.git` is
always excluded. The change set is the same daemon snapshot used by Changes:
workspace edits against their base, committed or uncommitted; Default shows
uncommitted edits against HEAD. Added and untracked names use GREEN, modified
and renamed names AMBER, deleted and conflicted names RED. A right-edge letter
uses the same ink: A, U, M, D, R or C. Its tooltip names the status. Folder names
keep TEXT and show a small right-edge dot in their strongest descendant's ink,
with conflict/deletion above modification/rename above addition/untracked.
Deleted files stay in Changes and are not inserted into the disk tree.
Changes polling refreshes the marks and changed folder entries; Refresh also
reloads the visible folders. The filter performs a debounced background fuzzy search over relative
paths, with up to 2,000 matches. Clearing it returns to the expanded tree.
Expansion, ignored-file preference and the top visible row persist separately
for each workspace in `.treadle/files-view.json`.

Opening gestures are Shift-click on a filename in Changes, a file click or
Enter in Files, Cmd-click on an existing terminal path or `path:line[:column]`,
and `treadle open`. Plain clicks and Enter on Changes rows open the selected
file's own diff tab; images open the image viewer. Conflicts retain the Report
Files action. A changed Files row's context menu adds Open changes; its ordinary
click and Enter still open the file. Every changed-file
row is keyboard-reachable. Terminal and
CLI resolution canonicalize paths and accept files inside the workspace or
main project, rejecting missing files, directories and escaping symlinks.
The CLI command can target a task and opens its file in the app's focused pane.

The compact source surface remains the focus. Existing panel spacing, icons,
rectangular tabs and colour roles provide continuity with terminals and Specs.
ENERGY 1 / RHYTHM 1 / MOTION 1; reload feedback communicates disk changes and
does not animate source content.

Diff tabs share the rectangular tab strip, pane moves and close controls. Their
basename title and FileDiff glyph distinguish them from file tabs. One tab is
reused per workspace and relative path (`diff:<workspace>:<path>`). Report's
Diff view (below) renders the base diff without a second renderer. Polls keep
the view, its scroll and selection when the patch is unchanged. A clean path
shows one MUTED `No changes` line; loading, unavailable data and refresh errors
have explicit muted states. Failed refreshes retain the last readable patch.
The ROW-height PANEL header keeps the path on one truncated line, followed by
`+N −M` in SMALL_TEXT GREEN and RED, then Open file and the shared Copy path,
Reveal in Finder and Open in editor actions. Existing UI_TEXT, SMALL_TEXT and
SPACE_1/2/3 tokens keep source content prominent, ENERGY 1 / RHYTHM 1 /
MOTION 1. All four actions use compact icon buttons with action-name tooltips
so they remain reachable in a 160px pane; Open file uses the existing File glyph.

## Diff view

Diff tabs, Report Files and Report Commits share one diff view, after VS Code:
code with its line numbers and never patch header lines (`diff --git`, `index`,
`---`, `+++`, `@@`). The [fixture captures](src/workspace_report/fixtures/diff-view/README.md)
show both layouts.

- **Layout.** A view at least 900 px wide is side by side: base left, workspace
  right, split by a 1px BORDER rule under a 22px label row (DETAIL_TEXT MUTED,
  labels inset 68px, GUIDE bottom rule) reading `Base · <branch>` and
  `Workspace · <name>`, or `Parent · <sha>^` and `Commit · <sha>` for a commit.
  A narrower view is inline: removed lines above added lines, with 40px old and
  new number columns and no label row. The view's own width decides, live as
  the pane resizes, and the top visible line stays on top. There is no toggle.
- **Rows.** 20px rows of JetBrains Mono at UI_TEXT. Numbers are SMALL_TEXT MUTED,
  right-aligned in 48px columns; a 16px `−` (RED) or `+` (GREEN) marker keeps the
  change readable without colour. Removed rows are RED_SOFT, added rows
  GREEN_SOFT and context rows uncoloured; a side without a line is a DIFF_FILLER
  cell. Within a change block removed and added lines pair in order; a pair that
  shares at least half its words marks the other words RED_WORD or GREEN_WORD
  with 2px corners.
- **Folds.** Unchanged code outside the hunks is one full-width 26px row: 20px
  inset, ChevronsUpDown ICON and SMALL_TEXT MUTED `N unchanged lines`
  (`1 unchanged line`) on DIFF_FILLER, which stands in for the mockup's one-step
  darker #12151b, between GUIDE rules. The fold after the last hunk needs the
  live file's length. A click shows the lines from the live file while it still
  matches every hunk, with HOVER on such rows; commit diffs and missing or edited
  files keep the count.
- **Reading.** Rows are virtualized. Long lines do not wrap and both sides scroll
  sideways together. Drag, Shift-click, double- and triple-click select within
  one column, painted SELECTED; ⌘C and Select All use the Edit menu's actions,
  and a selection never mixes the two sides. Binary, text-less and too-large
  files keep their messages; overlap conflicts keep their hunk view.

## 3. Color and material

All implementation tokens live in `src/theme.rs`. Near-black editor/terminal
#0c0f14 and panel #101318 follow the screenshot; tab chrome #202226 and
window/status chrome #303236 reproduce its surface hierarchy. Border
#30343b, guide #252a32, hover #242a33. One Dark provides text #dce0e5,
muted/icon #a0a4ab on panel #0e0f11, accent #74ade8, selection #293b5b, done/additions
#a1c181, waiting #dec184 and errors/deletions #d07277. Square panel edges,
1px borders, no gradients or shadows. Empty-page actions use flat bordered cards.
Claude's logo uses its brand orange #D97757; Codex, pi and Grok use TEXT.
Smith and Shell keep their existing icon tints; custom adapters use the muted
terminal icon.

## 4. Type and spacing

Use the system UI font with the shared type scale in `src/theme.rs`:

| Role | Token | Size | Weight | Ink |
|---|---|---|---|---|
| Page title | `PAGE_TITLE_TEXT` | 18px | medium | TEXT |
| Section heading | `SECTION_HEADING_TEXT` | 13px | semibold | TEXT |
| Stat value | `STAT_VALUE_TEXT` | 20px | medium | TEXT |
| Body / row label | `UI_TEXT` | 13px | regular | TEXT |
| Secondary / help | `SMALL_TEXT` | 12px | regular | MUTED |
| Metadata / stat label | `DETAIL_TEXT` | 11px | regular | MUTED |

The shared `page_title`, `section_heading` and `stat_value` helpers apply
the role's size, weight and ink. Wrapped body copy uses `BODY_LINE_HEIGHT`
(20px) and a measure capped at `BODY_MAX_WIDTH` (680px). JetBrains Mono is
for terminal text, paths, SHAs and inline code. Use 4/8/12px spacing and 14px
row icons. Report sections leave `SECTION_SPACE` (24px) above each heading
and 8–12px between their contents. The empty-workspace and no-project pages
retain their separately documented sizes.

[docs/trees.md](docs/trees.md) defines Projects and Specs. Both use `tree_row`
with 28px single-line rows, an 18px step per depth, 8px inner padding, a reserved
14px chevron slot and 4px gaps. Labels elide instead of wrapping; completed-step
tooltips show the step title; summaries belong in the Report. There are no guide lines or pinned goal layer.
Labels grow to fill the row up to its trailing content, with a zero minimum
width and ellipsis only at overflow. Trailing content takes its natural width,
capped at 88px in both trees. A count is only as wide as its text and ends the
row, so counts end at the same edge. A sidebar row's age, status mark, overlap
and check-wait marks and ⚠ form one group right before the count:
"name ……… 0m ◐ 0/2".
Rows with no trailing content reserve no column. State tags elide before the
counts. Selection is a 1px accent outline and
35% selected fill, with 3px corners and a 4px panel inset. Hover uses HOVER with
the same inset and corners. Full titles and summaries remain in accessible
labels; tree hover hints are one line, capped at 50 characters.
Projects selection outlines only the active visible agent, otherwise its
worktree. Focus styling is `focus_visible`. Tree openings accumulate across
selection and polling; only manual chevrons close rows, and manual choices win.
Activity is a static 6px online dot on the icon's bottom-right, with a 1.5px
background ring and 2px overhang: GREEN working/starting, AMBER waiting/stuck,
MUTED otherwise. Settled worktrees have no badge. Worktree and Specs counts
remain trailing.

Zed references: DynamicSpacing Base04/08/12, default 14px and small 12px
text (13px UI here), Tab Base32 height, ListItem start/end slots, small
disclosure chevrons, StatusBar Base04 padding/Base08 gap.

All relative timestamps use `relative_time::relative`: under one minute is
"just now", then whole minutes (`12m ago`), hours (`3h ago`), and days from
24 hours (`2d ago`). At 30 days use a local calendar date (`Oct 2`), adding
the year when it differs from the current local year (`Oct 2, 2025`). Missing
timestamps use the existing unavailable mark; future timestamps read "just now".
Reports, Sessions and sidebar hints share this helper. Desktop notifications
use macOS's timestamp presentation. Elapsed durations remain separate metrics.

## 5. Parts and states

### Task review phase

Specs task rows, title bars, report headers and CLI status use the daemon's
`phase`. Sidebar workspace rows keep the branch icon with its activity dot and
show “<name> (<id>)” in their tooltip; the status glyph names the short phase.
Reviewing uses a static ● in ACCENT; Changes requested uses ◐ in AMBER and
counts toward needs-you; Done uses ✓ in GREEN. The static mark communicates
the review gate without adding motion (ENERGY 1 / RHYTHM 1 / MOTION 1).
Review tooltips show only the review state. Reviewers
count as running agents independently of the worker's phase. Existing 14px
marks, type, spacing and focus styles remain shared across the trees.
Review blocked uses the existing needs-you activity treatment. Its tooltip says “Review blocked”; the Report shows the reason. It counts toward needs-you at workspace and project
level and introduces no new color, geometry or motion.

Reports show a muted "Review off" label beside phase when review is disabled.

A task click selects both its workspace and its own agent tab. Clicking an
owner restores the owner's tab after viewing a guest. Specs outlines the
selected agent, so a guest's terminal and Specs row always agree. Shell tabs
outline no task; an empty workspace keeps its own selection.

### Profile row

Profile catalogs use two lines so launch recipes remain easy to scan. Rows have
8px vertical padding, a 20px first line and an 18px second line (54px plus the
separator). The name uses 13px medium TEXT. Its source tag follows with an 8px
gap, keeps its existing surface and never wraps; the name elides first. Native
tags include the lock and say “Native, read only”. View (read only) shows the config path beside Copy path and Reveal in Finder actions. The native
detail page retains that path.

The second line is 12px: `agent · model · approval — description`, omitting the
description separator when empty. Agent and explicit model use TEXT; fallback
models, approval and description use MUTED. It elides as one line, with the full
value in a tooltip and the recipe and description accessibility labels retained.

Right slots are scope action, Configure, Delete, then the switch. Each icon
slot is 28px square, with a 16px glyph and 4px gaps. Empty slots retain their
width so the actions align. Ghost buttons remain visible at rest, have a hover
fill, tooltips and keyboard focus rings. Scope uses copy-plus to override, undo
to reset and arrow-up-to-line to move to global; Configure uses sliders-horizontal
or eye for read-only native profiles. Delete uses the compiled trash glyph,
the nearest available glyph to trash-2 in gpui-kit-assets 0.8.1. These glyphs
describe the existing operations and are embedded by the app's AllAssets source.

Delete first arms an error-colored 28px-high, 64px-wide Delete button. The action
cluster grows leftward while the switch stays fixed. A second activation
deletes. Escape, clicking elsewhere, focus leaving the row or four seconds
without activation cancels. Unavailable deletion stays disabled and exposes
its reason through the tooltip and accessible name. Errors retain the slot
beneath the row. The catalog keeps the workbench's calm, uniform layout and
hover/focus-only motion (ENERGY 1 / RHYTHM 1 / MOTION 1).

- New workspace: keep the project-row popover and existing Input/Button styles.
  Request adds request text and a profile picker; Empty shows only Workspace
  name followed by Branch (optional). Derive a lowercase slug
  from the title until Branch is edited; clearing Branch keeps numeric naming.
  Show the stored branch preview in SMALL_TEXT, MUTED, JetBrains Mono because
  it is a Git ref. Show slug and server collision errors inline in RED; disable
  inputs while creating. Use existing SPACE_2 gaps and keyboard focus states.
  This keeps branch choice beside the title without changing workspace labels.

- Computer use: agent rows show an ACCENT, DETAIL_TEXT “Controlling” label
  while the daemon sends input, retained for 5 seconds so even a single click is noticed.
  The agent cursor uses a bounded click-through panel per target window. It
  attempts normal-level ordering directly above the delivered window, with a
  visibility-guarded floating-level fallback when cross-process ordering fails.
  Live on-screen window order hides the cursor and label together when covered,
  closed, moved away or on another Space; uncovering restores them within the
  original five-second fade. Transparent desktop hosts are excluded as covers.
  Its one-line label is the workspace's explicit label or branch without
  `treadle/`, supplied by the daemon. The existing 11 pt system font is measured
  with CoreText, capped at 180 pt including padding, and shortened in the middle
  at path or branch boundaries while retaining both ends. See
  [agent cursor design](src/agent_cursor/DESIGN.md) for the native stacking rules.
  The status bar names the task and app in ACCENT ink. Permission setup and
  Settings › Treadle › Permissions share the Settings row anatomy: a 13px TEXT
  label over a wrapped 12px MUTED description, 10px vertical text padding,
  a centered control on the right and BORDER hairlines only between adjacent rows.
  Missing grants show one outlined Allow… button. Applied grants show a GREEN
  14px check and 12px “Granted”, with no disabled button. Screen Recording
  granted after launch shows an outlined Reopen Treadle action until restart.
  Effective Screen Recording status comes from the daemon's cached capture probe.
  A failed probe with a positive preflight shows AMBER “Not working”, the wrapped
  recovery message, and outlined Open System Settings and Reopen Treadle buttons.
  The recovery message explains the toggle and restart because a macOS allowance
  alone does not establish capture access. Refresh the probe when Settings opens.
  Keep the existing row spacing, type scale and keyboard controls; add no motion.
  Settings handles both actions in place, with an eye nav icon distinct from
  Safety's shield. It has no Set up… action and never opens the main dialog.
  The dialog retains git-init's title size, with 12px MUTED introductory copy.
  Its reopen note appears only while a reopen is pending. The footer reads Done
  when both grants are present, otherwise Not now. First launch and the first
  missing-grant failure per session can show the dialog; fixture launches skip
  onboarding unless explicitly asked for the permissions screen. Preserve the
  one-second polling, status accessibility labels, stable ids, inline errors and
  existing Buttons, focus states and theme tokens. No new palette or animation.

- Worktree setup: use the workspace empty page's bounded, scrolling center,
  24px outer padding and 540px maximum width. Show “Setting up…” during local
  copying and the setup command, with the log tail beneath it. On “Setup failed”,
  show the reported error, the same log tail and its `.treadle/setup.log` path.
  Retry dispatches setup again; Start anyway dispatches with `skip_setup`.
  Retry receives initial keyboard focus. Both use existing semantic Buttons,
  focus outlines and disabled states while the request is pending. Use TEXT,
  MUTED and RED from the theme, existing title/body sizes and 12px gaps.
  Keep logs within two empty-project-card heights, with independent scrolling
  for long output. Agent and shell launch choices stay disabled until setup ends.
  These choices keep recovery beside the error using existing workspace controls.

- TitleBar: one-line project · workspace · branch breadcrumb; platform drag
  behavior and controls. At its right: a connection mark and label, then
  a 24px ghost Settings gear. Connected keeps its green dot. Project state retains
  the last good data silently until three consecutive failures or six seconds
  since the last successful /api/state response, whichever comes first. A hanging
  request, retry delay or starved polling worker cannot postpone that deadline:
  the UI checks freshness every 250ms. Stopped replaces the dot with the existing
  TriangleAlert in RED; Reconnecting… uses the same triangle and label in AMBER.
  The Stopped label stays MUTED for readable contrast on CHROME. Their ghost-button
  trigger opens the existing Popover beneath the mark, aligned right, with verified
  stop time/reason or the readable reconnecting error. The mark and its accessible
  label name only the state. Start server uses the existing action, shows a spinner
  and disables while starting. A failed start puts the existing RED ErrorMark beside
  the retryable button, with its message on hover. Connected stays a static label
  with its green dot. During a manual or automatic start, the top-right mark
  uses the kit Spinner and `Starting server…` in MUTED instead of the dot or
  triangle. Its button remains enabled to open the facts and disabled start
  action in the popup. The launch spawn precedes window creation and has no
  visible mark. A pending server handoff, except `failed`, or a running restart
  uses the same Spinner and `Updating server…`, overriding the connection mark
  through detachment and reattachment. Its popup shows `Notice::status()` and
  Details, which opens the existing update dialog. The banner keeps Update,
  Later and Details, with Update disabled while the handoff runs; the status
  bar shows the same phase. End states restore the ordinary connection mark;
  a failed update retains only its existing attention banner and Details.
  The Spinner is the kit's existing progress motion and replaces the existing
  status icon so work in progress stays visible without another badge.
  [Busy-state fixture captures](docs/fixtures/server-busy-mark/README.md)
  show both popups. Existing POPOVER, TEXT and 4/8/12px spacing apply; ENERGY 1 /
  RHYTHM 1 / MOTION 1 keep the recovery action focal. Success clears the state
  notice and failure history. Before any data loads, show the readable error
  immediately. Failed polls wait 2, 4, 8, 16 and then 30 seconds between attempts.
  While a selected workspace terminal is open, an advance in its daemon output
  timestamp without stream delivery progress for three seconds, or an unexpected
  stream close, also shows AMBER Reconnecting… and reconnects that stream. Fresh
  state polls compare daemon timestamp changes with delivered-byte progress;
  the watchdog measures the wait with a local monotonic clock, so clock skew
  between machines cannot mark a quiet terminal stale. Retried streams
  keep the notice until output arrives; retries are at least three seconds apart.
  Quiet terminals with no undelivered output do not trigger it. Saved, hibernated
  screens and terminals closed by the app do not trigger it. Changes, Sessions and
  workspace reports retain their existing three-failure or six-second pending
  request notice. Readable errors from one-shot user actions remain immediate and
  use existing error ink. The full bar remains draggable except the gear. Keep
  the existing spacing and type, ENERGY 1 / RHYTHM 1 / MOTION 1; add no animation.
  A UI timer more than two seconds late writes one stderr line with its duration,
  shared across project windows, without adding a visible app-stall state.
- Projects: project → worktree → agent, using the shared row and trailing
  count column. Only explicit settled flags move workspaces into Settled;
  settle and unsettle responses regroup immediately. Settled rows have no agent
  disclosure. Worktree progress includes every member, while activity uses the
  listed agents. The project row has no progress count in its text, tooltip or
  accessible name; its status badge remains.
  Project and worktree badges show needs-you, working or quiet, with a 2-second
  working hold. Idle projects still show a gray badge. Agent rows and tabs use
  the same colours from each agent's own status, without animation.
  Agent row logos never change with the task phase and always retain their
  activity badge. Reviewing (●, ACCENT), Changes requested (◐, AMBER) and
  Done (✓, GREEN) appear at the trailing edge, using the Specs tree's marks;
  other phases leave that edge empty. Tooltips and accessible labels name the phase.
  The project trailing column is empty normally. Hover or keyboard focus
  anywhere inside the row reveals two right-aligned 20px icon buttons: "+"
  (New workspace) and "⋯" (More actions), with existing icon-button styling,
  tooltips and accessible labels. Both stay visible while the form or either
  menu is open. Hidden actions take zero width; visible actions take 44px,
  returning unused space to the label while retaining the 28px row height.
  "⋯" opens below its button with Reveal in Finder, Copy path and Close project;
  right-click adds New workspace… first. Disconnected projects have a red badge
  and Restart daemon in both menus. Close detaches without stopping processes.
  The workspace form anchors to the project row. Worktree rows retain `done/total`.
  The header "+" opens a native directory picker for Open project…. Every project
  has its own tree; only the selected project shows selection outlines. See
  [docs/projects.md](docs/projects.md). Default can host guests before root dispatch, with
  the same rows and tabs as other workspaces; they cannot be settled.
  Settled is a muted shared tree row with the Archive icon and its total in the
  trailing count column. It starts closed and remembers its expansion per project
  across polls and project switches; settling a workspace never opens it. When
  open, it lists the three most recently settled workspace owners, newest first.
  Missing settle times sort last and equal times retain daemon order. A muted
  "Search settled…" row follows, with the settled total in the trailing count
  column; it opens Go to Workspace on that project's settled workspaces under a
  muted "Settled in <project>" line, and is absent when nothing is settled.
  There is no paging. Explicitly selecting a settled workspace (report,
  notification, Go to Workspace) opens its project and Settled group; while it
  stays selected, an older one shows as a fourth row above the search row.
  A later poll never undoes a manual collapse.
- Tabs: gpui-base semantic tabs, with original rectangular styling matching
  Zed; TabsState retains stable tab IDs and selection for future additions.
  Agent logos carry their badge; there is no trailing status dot. The add menu
  stays 160px wide. Claude and OpenAI logos are embedded over AllAssets, with
  attribution in assets/agents/NOTICE.md, shared with sidebar, menu and Sessions.
  Every agent tab can close, stopping the agent and removing its live terminal
  while retaining the workspace, persisted record and session. Only starting,
  working, waiting or stuck agents need a tab-anchored Stop/Cancel popover.
  Idle, hibernated and exited agents close immediately, regardless of origin
  or reviewer status. Escape cancels. Context lifecycle menus remain. Closing
  removes the tab and row optimistically, selects its neighbour, and restores
  the agent with an inline command error if the request fails. Confirmation
  wrappers use flex/stretch and pass full tab height through the inner context
  menu; settle confirmations keep their row's fixed height by the same method.
  Finished reviewers stay listed as Review, paused or with a saved screen
  according to project hibernation. Each new round replaces the prior terminal
  with a fresh reviewer, retaining records for reports. Closing a Review agent
  retains the target's verdict and full summary in its workspace report.
- Terminal pane: absolute fill in a bounded container. Measure with gpui-cn's
  TerminalAppearance/Geometry; send the same Viewport through the existing
  WebSocket thread once a changed layout is stable across two frames. The
  center has explicit dimensions derived from the viewport and visible docks.
  A fresh pane may commit its first measurement when it exactly matches those
  dimensions; changed/cached and frozen surfaces retain two-frame settling.
  Replay still waits for the engine to acknowledge the measured rows/columns.
  Terminal padding is 9px horizontally and 5px vertically, balanced.
  A quiet Connecting… label covers a new stream until nonempty output reaches
  the sized engine, and covers a pending shell request in an empty workspace.
  Revealing a cached terminal discards pending measurements while retaining
  its committed size; unchanged panes send no resize.
  Mouse-tracking programs receive ordinary clicks, drags and right-clicks.
  Shift-drag selects text locally; Shift-right-click opens Treadle's menu.
  Wheel input, including Shift-wheel, reaches tracking programs once per row:
  three rows per discrete notch, with fractional precision rows accumulated.
  Terminals without mouse tracking use local scrolling or the program's
  alternate-scroll mode. Tab tooltips show the tab title or short Check state. The tab menu exposes the working directory and a muted terminal-title heading for renamed shells.
  Paused, hibernated, exited and missing-screen views support ordinary text
  selection, Select All and Cmd-C. Paused viewers disable input modes while
  preserving the agent's model; resuming restores the live modes. Selecting
  and copying text keep the agent asleep and leave its input queue empty.
  Inactive agent content uses the theme's `scrim` token at 90% strength
  (45% black in the current theme). Paused, hibernated and waking agents,
  plus exited agents retaining output, stay dimmed until live output resumes;
  live agents and shells use their normal brightness. The scrim paints only the content below the
  banner, keeping its label and Wake button undimmed. It has no hitbox or
  input handlers. Selection, copy, scrolling and context menus pass through.
  Opacity transitions take 150ms, respect reduced motion, and retain their
  progress across renders and snapshot-to-live engine replacement. An
  already inactive terminal opens dimmed without a flash of bright output.
  Default terminal text retains about 4.72:1 contrast through the scrim.
  The terminal context menu starts with Copy (disabled without a selection)
  and Select All, followed by a separator and Reset terminal modes.
  An ended shell keeps its last screen with a muted “Shell ended” row and
  Close/Reopen controls. Reopen replaces it in the same pane after the new
  shell is created; failures retain the old tab and use the command error.
  A lost connection shows “Shell disconnected” and retries when the daemon
  still lists that shell. Reopen on that view reconnects to the existing
  process. The row uses the paused banner's PANEL, BORDER, SMALL_TEXT and
  existing button states; pending creation reads “Opening…”.
  Settled task polls carry identity, progress and Git summaries. Opening the
  workspace report loads its steps and review details on demand, using the
  existing loading, retained-data, error and retry states. Selection changes
  discard stale responses. Settled Changes use the saved commit and a stable
  cached diff; a retained, verified worktree still reflects its current files.
  Terminal and tab context menus, and the terminal commands menu, include
  “Reset terminal modes”. It resets the daemon model and all viewers through
  the output stream, without sending keys to or restarting the program.
  The menu retains existing keyboard focus and Escape behavior; request errors
  use the workbench's existing command error display.
  Buffer replay and live bytes until the first committed pane viewport has
  been acknowledged by the engine. Start replay-input suppression on delivery.
- Specs: the full parent-linked graph, goal → architecture → modules →
  submodules, including empty modules. Child modules precede a node's open
  tasks. Its settled tasks live in a final Archive row labelled `Settled (N)`,
  closed by default, with tasks one level below it when opened. Counts still
  include settled work. These groups reuse `tree_row`, existing muted ink,
  disclosure controls and focus/hover states. Their accessible labels name
  the module, task count and expansion state. Only real children produce a
  module disclosure; manual agents and reviewers cannot leave empty chevrons.
  Goal and architecture
  start open; other nodes start open when their subtree has a starting, working,
  waiting, stuck or idle task. Manual disclosure choices survive polling.
  Unknown or missing task module ids share one Unassigned group at the end,
  with the same Settled grouping. Manual agents, including Default-hosted
  agents without a spec, never enter Specs or drive its default expansion.
  Use per-module Settled groups without an Active/All filter: history stays
  beside its module, the structure stays visible, and there is no second
  visibility mode to remember. This follows the Projects tree's archive pattern.
  Goal/architecture titles
  stand alone; module titles have their spec directory as a muted prefix.
  Book, network and box icons distinguish the structural types. Draft, stale
  and deprecated tags are secondary; stale uses amber. Task and spec selection
  accumulate automatic openings, including ancestors and the Settled group
  when selecting a settled task;
  chevron choices persist independently. Reviewer tasks project onto their
  target as one Review child after the steps, using the shared tree row.
  It is styled like a step: the verdict glyph in the icon slot uses the
  existing status colours, the reviewer name is muted, the trailing slot is
  empty, and its tooltip names the review state only.
  This keeps the feature as the unit of work and its verdict beside its steps.
  Clicking Review selects its reviewer whenever listed, including paused and
  saved screens. Once closed, it opens the task's workspace report instead.
  An explicit report has a Close report button and Escape returns to terminals;
  task/workspace selection also closes it. Unsettle appears only for settled
  workspaces. The report's existing Review section retains the full summary.
  Tasks without steps or a review have no chevron.
  Progress uses the shared trailing column, without full-width tracks.
  The goal is the first row of the same scrolling list, with overall progress
  including Unassigned tasks. Clicking a spec
  opens a read-only markdown preview over only the center column. Type, status
  and path remain visible above the body, with Open in editor and Close controls.
  Escape or workspace/task selection closes it. Terminals remain mounted beneath
  the preview, and the preview never becomes a terminal tab.
- Changes: accurate pluralized summary, aligned folder/file icons and per-file
  counts. Directory expansion persists by full path. UI font for folders
  and files. List mode omits the tree disclosure slot and aligns its file
  icons with the summary. List/Tree segmented controls. No-change/loading/stale states.
  Settled workspaces use retained file counts read-only. Missing retained data uses
  the muted empty state: “Changes are no longer available for this settled task”.
  Refresh failures retain the last successful diff and keep polling. Brief failures
  show no error. At the shared polling threshold, show one 11px MUTED
  Reconnecting… line with the readable error above the retained file list; success removes it. This line
  wraps within the dock and has an accessible label. Settled/unavailable results
  stop automatic polling until selected again. ETags avoid retransmitting an
  unchanged patch. Untracked omission notes use the same muted detail style
  below their file row; a summary above the rows counts paths beyond the 200-file
  patch limit. Large and binary paths remain visible with their omission reason.
  Conflicting files replace the existing file icon with the Status marks table's
  Workspace overlap / conflicting_overlap TriangleAlert, AMBER, at ICON size,
  through the same observed_icon helper as the sidebar. A single muted detail
  line names main and peer workspaces using the sidebar naming rule; it elides
  within the dock and retains its complete accessible label. Clean overlaps
  keep ordinary file rows. The Conflicts toggle sits beside List/Tree only
  while conflicts exist; it filters both projections and changes the summary
  to the conflicting file count. Clearing the last conflict clears the toggle.
  List, Tree and Conflicts use SPACE_1 horizontal padding with no outer gaps,
  so all three and the close action fit the dock's 240px minimum width.
  Existing row hover covers the icon, filename, counts and note together.
  Clicking a conflict row opens Report's Files page, selects the path and
  scrolls once to the first conflicting hunk. Directly below each matching
  hunk, a flat PANEL/GUIDE block labels the other side and shows its read-only
  patch in SMALL_TEXT, MUTED, JetBrains Mono. Long lines scroll horizontally.
  The existing read-only diff editor remains the primary source view; ordinary
  files retain their current opening behavior. Refreshes preserve user scrolling.
  ENERGY 1 / RHYTHM 1 / MOTION 1: amber identifies the actionable file, while
  existing spacing and system type keep its explanation subordinate.
- Status bar: left-dock toggle, treadle agent/waiting/step counts, Sessions,
  and right-dock Specs and Changes toggles, all with actual SVGs and labels.
  Connection and Settings live only in the title bar.
  Open toggles use a blue selected fill/ink; closed toggles are dimmed.

## 6. Interaction and accessibility

Spec rows show only their names so feature boundaries remain readable in the
compact tree. Each tooltip and accessible label names the spec title. Spec tabs
show a read-only Markdown body and path. An unstarted task's proposal header
stacks its page title, a muted module · profile · step-count line (omitting
missing parts), then a primary Approve and dispatch button (Dispatch for active
specs). The button fills the available width up to 640px and is twice CONTROL
high, making approval the focal action before reading the spec. Errors sit
directly below it; Copy path, Open in editor and Reveal in Finder follow in a
small wrapping row with action-only tooltips and accessible names. The button
is the tab's first focus stop and Return activates it; Dispatching… disables
repeat submissions. There is no footer. Once dispatch is accepted or the task
starts or settles elsewhere, the tab returns to the structural Spec tab's
compact read-only header, without proposal metadata or approval. Existing tree
rows, tokens, focus and hover treatment apply; ENERGY 1 / RHYTHM 1 / MOTION 1
remain unchanged.

ENERGY 1 / RHYTHM 2 / MOTION 1: dense operational UI. Use library focus,
keyboard and control feedback. Icon buttons have accessible names/tooltips;
goal, module and task controls announce progress and expansion. Row hover,
selection, keyboard focus and disabled grid entries are distinct. Collapse
removes descendants from the element tree. Hidden scroll content is clipped
for painting and hit testing. All list highlights fill the row inside 4px horizontal panel padding,
with 3px corners; indentation belongs to content. Tooltips dismiss on click
and keyboard activation. Icon tooltips stay suppressed until the pointer
physically leaves the button and re-enters, including across renders and polls.
Row and icon tooltips prefer the bottom side and flip only when needed.
Tooltip text is resolved from current state when shown and capped at 320px.
Tooltips say one short thing in about four words: a state, an action with its
shortcut, or a name that the row cuts off. They never show counts, queue positions,
peer names, timestamps, durations, daemon detail, a second line, or facts joined
with `·`. Workspace rows may show `<name> (<id>)`; Specs task rows may append a
clipped task title. No tooltip shows a path: a file tooltip shows its file name.
Copy path, Reveal in Finder or Open in the item's menu/header makes the path useful.
Detail belongs in the Report, Check tab, Overlap tab, Changes panel or expanded row.
Document and agent text uses `short_text::clip`: Tooltip 60, Row 80, Notification
body 120, Menu 40 characters, including the ellipsis. Full detail views remain
uncapped. Accessible labels follow the same short text; repeated icon controls
also name their target, and number-only controls spell out the visible number.


Tooltips contain one logical line; only names may wrap. Missing agents never produce role:no-agent placeholders.
Steps show a done check or pending outline; started/in-progress steps use a
filled dot while the task is working and a hollow circle otherwise.
No decorative motion. Animation-frame requests occur only in prepaint/paint;
event handlers use refresh and notify.

## 7. Verification boundary

Run the applicable project checks and focused native rendering tests. UI tasks
also capture their changed states through an isolated `cua launch` fixture.
Test pane viewport math against gpui-cn Geometry,
viewport forwarding across geometry changes, replay suppression, diff polls,
plan ancestry, collapsed projections, icons, and summary grammar. Rendered
fidelity and OS window enumeration use fixture captures.

## Empty states

With no project open, keep the same 34px CHROME title bar and 28px CHROME
status bar as the project view, including their borders. The title is “Treadle”
in the usual title style, without a breadcrumb or connection indicator. Keep
the Settings gear disabled with “Open a project to edit its settings”. Sessions
remains available across all projects, including an empty list.

Center the no-project page in the area beside Projects, with the same 24px
outer padding, 540px maximum width and vertical overflow as workspace empty
pages. Show the embedded full-colour PNG app icon at 96×96px (use the 512px
asset on high-density screens), then 12px, “Treadle” in 20px medium TEXT, then
4px and a one-line 12px MUTED caption: “Run coding agents side by side in your
projects.” Leave 24px before a 240×68px Open project… card. Its folder icon and
13px title are TEXT; its 12px description is MUTED: “Choose a folder or git
repository.” Content is top-left aligned with 12px padding and the existing
card border, hover and focus treatments. Leave 24px before muted shortcut hints
for real commands only: Open project (⌘O).
The card starts focused and Enter opens the directory picker. The sidebar says
“No projects yet”, followed by a full-width, left-aligned 28px Open project…
button with a folder icon. Opening the first project replaces this page and
its chrome content with the normal project view.

Plain folder projects have the Default empty page's project-folder agent card
only, captioned “<folder> · no git”. They have a muted “folder” suffix in the
project tree, a disabled workspace + with “Workspaces need a git repository”,
and “Not a git repository” in Changes. Opening a non-Git folder uses the kit's
centered Dialog, using existing surface/type/spacing tokens. Include an optional
first-commit checkbox, file count, amber size/secret-name warnings, inline red
Git errors, Initialize git / Open without git / Cancel. The project-menu variant
omits Open without git. Escape cancels; no native alert or new colours.

Show the center's empty page when the selected, unsettled workspace has no
open tabs. A settled workspace keeps its report; connection/loading states
remain distinct. The tab bar stays 32px tall. Center the page within the
remaining terminal area, with 24px outer padding, a 540px maximum content width
and vertical scrolling when needed. Rows wrap instead of overflowing.

Use the UI font and existing colours only. The muted `treadle` wordmark is
32px, with a 12px muted caption 8px below it: workspace title · branch, or
project folder name · branch for Default. Leave 24px before the action area.

Default has two 240×132px cards, separated by 12px. They use PANEL on BACKGROUND,
a 1px BORDER, 3px corners and 12px padding; hover uses HOVER and keyboard focus
uses the existing ACCENT outline. Titles are 13px TEXT; body copy is 12px MUTED,
with a 1.2 line height so wrapped controls fit without overlapping.
The first card is a button: "New workspace", with "Give agents a separate
worktree and branch." It opens the existing workspace form. The second card
says "Work in the project folder", with "No isolation. Work runs on <branch>."
Its bottom row has compact 24px logo/name buttons for the installed registry
agents and Shell, using 12px logos and 11px labels. Buttons wrap as needed.
The project-folder card's heading is a separate focusable button that moves
focus to the agent choices; it does not silently choose an agent. Its choice
buttons are siblings, not nested interactive controls. New workspace reuses
the project-row form and reveals Projects if that dock is hidden.

Default hosts this page in a pinned Overview tab, first in its tab bar, with the
House icon, no close button and the tooltip `Overview`. Other workspaces have
none. It is selected when no other Default tab was remembered. The page keeps
the 24px padding and 540px column but starts at the top, without the wordmark:
the folder · branch caption, Home's counts, Needs you (oldest first, compact
ages) and Workspaces (each unsettled workspace but Default, with its mark and
short status), then the two cards and the New shell and Settings hints. Rows
reuse Home's need and workspace rows; a workspace row selects it, and a need
opens its source tab. Default's own needs stay on its agent tabs. There is no
digest and nothing new: existing tokens, marks and spacing only.

Other workspaces say "Start an agent in this workspace", followed by
112×80px logo/name buttons in the same order, separated by 12px. Use the
existing agent logos and tints, without an illustration or new accent colours.
Agent choices invoke the exact same bare-agent / extra-shell actions as the
tab-bar add menu; pending launches disable the corresponding controls.

Leave 24px before the shortcut list. It shares the card row's computed width,
so 12px muted labels start at the first card's left edge and keys end at the
last card's right edge: New shell (⌘T), Settings (⌘,) and Close tab
(⌘W). These bindings already exist; do not advertise a command palette or
New workspace shortcut that is not bound. Cards and agent buttons are semantic,
focusable buttons with contextual accessibility labels; Enter activates them.
When ⌘W closes the final tab, focus the first card after it mounts. Mouse close
does not steal focus from the user's next action. Empty pages keep the command
error banner, including a failed optimistic stop that restores its tab.
The shared width calculation fits whole cards and 12px gaps into the center
after its 24px outer padding, including when cards wrap. This keeps shortcut
edges aligned at narrower widths, for both Default and other workspaces.

## Menu bar

Use the native macOS menu bar: Treadle, File, Edit, View, Window, Help. Services
is the system submenu. About uses the standard macOS panel, the Cargo version
and the existing bundle icon. Quit closes only the app; project daemons and
agents keep running. File commands use the same picker, workspace form, shell
creation and tab-close confirmation as the window controls. Close Project only
detaches. Window-close and empty-tab ⌘W behaviour remain unchanged.

`menu_bar::bindings` is the app's shared binding table; GPUI derives menu shortcut
labels from it. Bindings are ⌘, Settings, ⌘O Open Project, ⌘N New Workspace,
⌘T New Shell, ⌘W Close Tab (Close Settings in Settings), ⌘H Hide Treadle,
⌥⌘H Hide Others, ⌘Q Quit, ⌃⌘F Full Screen and ⌘M Minimize. Edit uses the
input engine's Undo ⌘Z, Redo ⇧⌘Z, Cut ⌘X, Copy ⌘C, Paste ⌘V and Select All
⌘A. Terminal Copy/Paste/Select All route to its existing actions; terminal
bindings and Ctrl combinations retain precedence. View dock and Sessions
toggles have checkmarks and no new shortcuts. Zoom, Bring All to Front,
Show All, Close Project and Show Daemon Log have no shortcut.

Rebuild native menu state on project selection, polling and dock/Sessions
changes. GPUI also validates action availability against the focused view on
open, so editing items follow text-input focus. New Workspace needs a selected
Git project; New Shell needs an unsettled workspace with a worktree (or Default);
Close Tab needs an open tab. Settings and Close Project need a project, and
Show Daemon Log needs an existing `.treadle/daemon.log`. Recheck commands when
invoked and show stale-state errors inline. The log opens in its default app;
Help has no external links.

## Go to Workspace

⌘P and View › Go to Workspace… open one popup in the active window, from any
focus, terminals and text fields included. It sits under the title bar, 560px
wide (narrower windows keep a 16px margin), with the workspace form's panel
fill, border and row radius: the existing search Input (Search icon, clear
button, 28px), then 28px tree rows in a list that scrolls after 12. It lists
the owner workspaces of every project in the window, Home first, then window
order: each project's Default and active workspaces in sidebar order, then all
settled workspaces from the sidebar's Settled lists, newest first, missing
times last. A row shows the sidebar's status mark, the workspace name
(`workspace_name`), the project name muted only when several projects are open,
and the muted short status; there are no commands or actions. Typing filters
with the picker's matching over the name, task id, branch without `treadle/`,
task title and module title, keeping the order; an empty query lists
everything and no match shows a muted "No matching workspaces" line. Up/Down
move the choice, Enter or a click chooses, and Escape or a click outside
closes, returning focus. A choice selects its project, then an active workspace
exactly as its sidebar row click does, or a settled one's report with its
Settled group revealed. ENERGY 1 / RHYTHM 1 / MOTION 1: existing tokens, type
and marks, with no new colour or animation.

## Sessions and Settings

Settings rows identify project overrides with `● Overridden here` beside the
title, using the compact Profiles tag's muted ink, TAB_BAR fill, DETAIL_TEXT and
ROW_RADIUS. The dot marks a stored project key, including a value equal to the
inherited value. Inherited rows have no tag. Reset removes the key from the
selected file: project rows return to All projects; global rows return to the
built-in default. Reset is available for every explicitly stored key.
Under an All projects row, a muted `Overridden in treadle, foo` note names only
open projects that store that key. Each name is a keyboard-accessible ghost
button that keeps the page and opens that project's scope. Reuse existing focus
and hover feedback, wrapping long lists within the row's width. Background reads
refresh the project list without blocking controls. Notifications keeps only
the scoped waiting, stuck and done switches; Delivery keeps app-wide testing.
ENERGY 1 / RHYTHM 1 / MOTION 1 follow the compact Settings rows; the tag conveys
provenance and the note provides navigation, without decorative motion.

Sessions stays in the bottom bar as a 24px Activity + Sessions control. Its
selected treatment follows the existing dock controls. It covers the center and
right area, preserving dock state. Escape or the active control closes it and
restores workspace focus. The title bar owns the Settings gear.

Sessions merges all projects, with a Project column and actions scoped to a
project plus local task id. Notifications keep per-project config/baselines,
name their project, and carry a qualified click target.
Unstarted tasks have no agent session row. A workspace with only shells shows
its shell rows; started agents retain their session history after exit.
Sessions uses 28px table rows and 14px shell indentation, with 8px cell padding.
Columns shrink around a fixed 96px action slot. Shell indentation belongs to
the first cell's inner content; outer cell padding and flex metrics match the
headers and agent rows. Hibernate finished is a distinct
outlined action on the toolbar's right, with a visible count. Its tooltip says “Hibernate idle agents” or “No idle agents”. Clicking opens a confirmation with the names as muted rows, Hibernate and Cancel. Confirmation rechecks eligibility and acts only on the displayed targets. Running-agent labels exclude shell
tasks, extra shells, exited and frozen agents. Menus share the 14px icon builder.

Settings is one separate 900×750 OS window (minimum 720×560), with its own 34px
title bar over the sidebar only, with the same traffic-light center as the main window. An
app-global window handle lets the gear and Cmd+, focus the existing window;
opening is deferred and closing clears the handle. Under search, a full-width
28px segmented control reads “All projects | <project> ▾”. Its 1px BORDER
outline has a 6px radius, with a 2px inset to two equal 24px-high halves, each
with a 4px radius. Both labels use the same 13px system text and 16px line box,
centered horizontally and vertically. The project name and chevron form one
centered group; long names truncate. The selected half uses SELECTED fill and
TEXT; the other is transparent with MUTED text and HOVER fill. There is no
divider. The outline is painted independently of the inner layout so the 28px
outer height, 24px segment and even 2px inset remain exact. With one project the
project half has no chevron; multiple projects reuse Select and lists above five
reuse Combobox. With none, only
All projects remains. Both halves use the same full-height label container and
button. Unselected hover and pressed fills cover exactly the same 24px, 4px-radius
shape as the selected pill; selected hover, press and menu-open states keep the
same fill. Keyboard focus uses a 1px ACCENT outline on the whole half. The
project picker uses the shared Popover for placement, dismissal and focus, and
the shared Input and word matcher above five projects. It has no inner Select
trigger, border, background, padding, radius or hover layer. The project menu's
left edge aligns with its half and its minimum width is that half's width. Switching scope keeps the
current common page and its scroll handle. Settings opens in the current
project's scope, independently of workspace selection.

One page list has 11px uppercase MUTED group labels: GENERAL (Projects,
Notifications, Delivery, Terminal, Permissions, Agent skills), AGENTS (Profiles,
Memory, Review, Monitor, Safety), and WORKSPACES (Workspaces, Merge, Settled tasks). The
folder icon identifies Projects, which lists the machine server and its open folders.
Profiles, Memory, Review, Monitor, Safety, Notifications, Workspaces and Merge are overridable;
Projects, Permissions, Agent skills, Delivery and Terminal are app only. Settled
tasks is project only, hidden from navigation and search in All projects.
Switching from Settled tasks to All projects opens Profiles.
Project scope shows only Notifications, Profiles, Memory, Review, Monitor,
Safety, Workspaces, Merge and Settled tasks. App-only pages are hidden there;
All projects shows Projects, Notifications, Delivery, Terminal, Permissions and Agent
skills together under GENERAL. Searching from project scope can still find
app-only settings; opening a hit selects All projects, opens that page and
retains its row anchor. There is no separate APP group. Each
project keeps its endpoint, confirmed config and queued edits; late reads cannot
overwrite a newly selected project. Closing the last project hides the project
half and all project-only pages.
All projects reads and writes the global layer in `~/.treadle/config.json`
(or `TREADLE_HOME/config.json`); project scope reads effective project values
and writes only that project's file. Agent skills installation, desktop
notification permission/test delivery, Screen Recording/Accessibility grants
and Terminal preferences apply to every project. Task event notifications are
overridable. Edit config.json always opens the selected scope's file, including
on app-only pages. Profile tool attachments follow the profile's scope.

The single Profiles destination reuses the existing section rows, source tags,
Configure sub-pages, Undo buttons and inline error slots. All projects shows global
and read-only native profiles; Project shows the effective list tagged Global,
Native, Project or Overridden here. Global rows offer Override for this project;
project rows offer Move to Treadle (global); overrides offer Reset to global.
Profile fields set here carry the “Set for this project” note and an
Undo that removes only that field. Use existing tokens and wrapping action rows
so longer action labels fit at the minimum window width. No new visual assets,
colors or motion: the source tag explains where edits apply, and the Undo stays
beside the field it resets. ENERGY 1 / RHYTHM 1 / MOTION 1.

Memory follows Profiles in AGENTS. The existing filled scope capsule selects
user notes in All projects and the selected project's notes in project scope.
The page has no sub-tabs. NOTES starts with a search field and Add note button
in one row. Notes group by area and keep compact two-line rows: 13px title,
then 11px muted kind, area, author and relative age. STORAGE contains Track
memory in git, default off and visible only in project scope.

Rows open an in-page detail with a Memory › title breadcrumb. Back preserves
the note search. Selectable Markdown starts read-only, with Edit, Retire and
Promote on the right of the header. Add and Edit reuse labeled title, kind,
area and multiline body fields; Save and Cancel keep writes explicit.
Promote reveals a target field and creates a request workspace. Pending
actions disable controls; errors stay beside the form, and Reload resolves
a stale version. Empty, loading and disconnected states use muted/error ink.

The inspector has three rectangular tabs, Specs | Files | Merge, with the
existing single-pixel dividers and three-tab keyboard navigation. Spec rows
retain their note-count capsule and “Memory notes” tooltip. Activating a
capsule opens Settings › Memory in project scope with that exact area in the
search. Clearing the search restores all notes in the chosen scope.

Existing theme tokens, system font, focus outlines and SPACE_1/2/3 spacing apply.
Two-line rows preserve scan speed, the breadcrumb keeps editing beside the
scope control, and count capsules keep metadata out of titles. ENERGY 1 /
RHYTHM 1 / MOTION 1; no new palette, assets, decoration or motion.

Terminal uses the same row labels, descriptions, hairlines, outlined controls,
inline errors and row reset affordance. Its groups are Colors, Font, Agent
environment and Behavior. Colors has the Treadle Dark preset and hex fields
with 24px swatches; Configure › opens a Terminal › ANSI colors sub-page with
16 individually resettable fields. Custom marks a modified palette. Installed
monospace fonts are selected by equal character advances. Font size is in
points and line height is a percentage of the font's natural height. The
environment note explains that changes affect subsequently started processes.
Cursor controls include Program default to preserve program-controlled shape
and blink until overridden. All Profiles row action buttons use the same
28px control tier, 13px text, outlined style and fixed minimum/maximum height.

Terminal preferences come from the shared global config section. File reads
run on a background watcher; changes reach every open project within 250ms.
Colors and font appearance update existing terminal states; the established
pane measurement sends changed grids to the PTY. Scrollback limit changes
reconnect only the viewer engine to the same daemon PTY and retained output.
Returning cursor overrides to Program default also rebuilds the viewer so
replayed program requests restore its cursor. Settings chrome retains the
documented app theme while terminal surfaces use their selected background.

Monitor has a Hibernation mode selector: Pause (default), Close, Off, followed
by the existing idle/stuck timers. Its note explains the selected tradeoff:
Pause resumes instantly but retains memory; Close frees memory and resumes more slowly; Off disables the
automatic timer while manual Hibernate still closes. The hidden root policy,
restore limit (default 8), and all existing config fields round-trip unchanged.
Paused terminals stay mounted without repainting a saved frame. Closed previews
are normal terminal text, with scrollback and selection, never an image or a
different guest's cached screen. The existing single-line banner reads
“Paused · type to resume”, “Hibernated · type to resume”, or “No saved screen.
Type to resume.”, retaining Wake and inline wake errors. Badges remain gray.

The 226px sidebar starts with “Search settings…”, focused on opening. Each page
is a collapsible root with its section headings as child destinations. Clicking
a child scrolls to its heading. Up/Down select visible entries, Left/Right
collapse/expand roots, and typing outside search moves focus into it. Esc clears
search, then closes the window; Cmd+W closes directly. Sidebar, header and content
use tab groups. Nav rows are 28px with 14px icons, semantic tree roles, explicit
labels/expansion/selection, accent ink and tinted selection. Preserve each page's
scroll handle. Primary mouse-down selects on the first click.
Only the selected page starts expanded; selecting a different page collapses
the others. A chevron or Right arrow can select and expand a collapsed page.
Children align with their root's label and use MUTED ink, switching to TEXT on
hover/selection. There are no vertical guides beside the children. Search has a
14px magnifier, 13px text, 28px height and 10px side insets.
Sidebar uses PANEL; content uses BACKGROUND, separated by a 1px BORDER.
Search starts 40px from the window top, with 12px before the scope switch and
another 12px before the grouped page list.
The window title is Settings. A muted scope breadcrumb starts at y=24, such as
“treadle › Review” or “All projects › Review”. The title row is 16px below it,
with the outlined 22px “Edit config.json” button at the right. Content edges
are inset 32px. Leave 16px after the title before the first section. Sections
use 12px MUTED mono labels, 20px above and 6px from text to rule. Rows use 10px
vertical text padding, 16px row line height and a 2px description gap, targeting 40px for a one-line row
and about 56px for one line of help. Controls are vertically centered with a
24px gap; controls center independently of the text padding. Descriptions use
the available width to their left, capped at 680px.
Only adjacent rows within a section have hairlines; scope lives in the sidebar.
Selects are outlined 28px controls sized to their label, from 120px to 280px,
with paired up/down chevrons. Profile configuration and skills actions are
outlined 28px buttons. These measurements follow the supplied Zed reference
while retaining Treadle's palette, system type scale and native title bar.

Search covers pages and profile names/content in the current scope. Each query word must prefix
a word in the page, section, title or description; subsequence matching provides
a lower-ranked fuzzy fallback. The best page opens within the current scope and
scroll to the first matching row. Nonmatching rows, sections and nav entries
hide; clearing search restores them. No matches shows the query in an empty state.

Settings copy names the setting or action directly. Page headers have a title
and no introductory sentence. Omit notes that repeat a title, explain common
sense, or restate the selected scope. Keep help only for a consequence, timing,
limit, format or recovery action the control does not explain, such as
“Existing tasks keep their folders” or “Busy workers wait until idle”. Keep it
short and plain. State errors with the problem and a useful next action; avoid
loader, stderr and other implementation terms. Show human labels instead of
configuration keys. Keys and environment-variable aliases may stay in the
search index without appearing in titles or descriptions. Paths, file names,
commands and the values people enter remain literal when needed.

The content pane starts with the page name in the shared 18px medium title
style. Rows have left-aligned 13px TEXT labels and 12px MUTED notes/help,
right-aligned controls and 1px hairlines only between rows in a section.
Setting rows use 16px line height and the 680px maximum measure; standalone help
keeps the shared 20px line height. Modified values show an undo icon beside
the title, labelled “Reset [setting] to default”, and a muted project override
note. Reset writes that field's default, preserving other settings.
Loading and error/Retry containers share the title's 32px horizontal padding.
Opening Settings starts its reads immediately. Loading text disappears when
config rows are available, even while auxiliary reads finish. A failed request
shows its inline error and Retry; a lost
connection retries when it returns. Loaded drafts survive later polls.
Number fields join a 28px minus button, 64px editable number and 28px plus
button inside one outline, with the unit outside the group;
the review profile combobox sizes to its content between 120px and 280px.
Switches use the theme accent. Review contains the review gate, its profile
picker and "Close reviewers after their verdict" (off by default),
with a review/check icon in the nav. The close toggle reuses `toggle_row` and its
accessible Switch; it applies `review.close_after_verdict` immediately. Its note
explains that the verdict and summary remain in the workspace report.
Review also contains “Hibernate the worker after its review passes”, on by
default, using the same accessible switch, live apply and per-row reset. Its
note says busy workers wait until idle. This keeps worker release policy beside the review gate.
The next two rows are “Send review findings back to the worker” (on by default)
and “Automatic fix rounds” (default 2). Reuse the accessible switch and outlined
number stepper, with bounds 0–5. The note explains that zero disables automatic
fixes. Both rows apply live, use the existing override markers in project scope,
and reset individually. Keep the compact row typography, spacing and focus
treatment, ENERGY 1 / RHYTHM 1 / MOTION 1, so review policy stays in one place.
The [review-fix fixture captures](../docs/fixtures/review-fixes/review-settings.md)
show defaults, project override markers, global scope and the narrow layout.
Treadle's Agent skills page uses
the same setting rows and outlined buttons: per-agent Installed / Not installed /
Blocked / Unsupported labels, a reason when unavailable, Install or Reinstall,
and Uninstall only when the agent has Treadle-owned files, including partial
installs. Blocked rows offer Retry to refresh their status, without Install.
Checking/updating disables the actions; errors stay inline with Retry. Success
refreshes the status and shows a short result. These home-folder changes apply
immediately on a button press. Opening Settings
only reads installation state. All calls use the shared daemon skills endpoint
off the UI thread. The help text points to the CLI for a custom Codex folder
available only in a shell. There is no decorative motion.
Monitor contains the stuck
and idle timers; neither page assigns a root agent. The hidden `orchestrator`
and `hibernate_root` config values are preserved on save.
Projects begins with one compact Treadle server row. Connected, Starting,
Reconnecting and Unreachable come from the live app lease and read-only server
info; a different build adds Old build. The muted second line contains the
socket, pid, eight-character build SHA and uptime. Paths collapse in the middle
on one line; accessible labels retain every character. Restart server uses the
normal update restart path and disables while any tenant has busy agents. Its
tooltip reads “Agents are working”. A fresh activity read guards the restart.
Notifications keeps its existing delivery and test action.

Workspaces is project only, with no global default editor. Its STORAGE section contains the
Worktree folder, whose default is `.treadle/worktrees` relative to the project.
Show the full effective path below in muted 11px mono text, with an accessible
label and visual ellipsis. Change…,
Reset to default and Reveal in Finder wrap together below the label when space
is tight. Change uses the native directory picker; Change and Reset apply
immediately. The note says existing tasks keep their folders. Reveal selects the folder, or
its nearest existing parent before the first dispatch. Pending controls disable;
picker/reveal failures appear inline. Project switches discard stale responses.
An amber inline note warns when the configured folder is inside the repo but
outside its root `.treadle/`, where worktrees may appear in Git and spec scans.
Its SETUP section contains Setup command (`worktree_setup`, empty by default)
and Setup timeout (`worktree_setup_timeout`, 600 seconds by default, at least 1).
Both commit on Enter or blur, validate inline and support reset/live rollback.
OPEN PROJECTS follows the server. Its Open folder… button uses the existing
folder picker. Each tenant uses the same two-line row in app order: name and
Open, N working or Needs you, then its muted path. The server owns this summary.
Three 28px ghost icon buttons open that tenant's .treadle/config.json, reveal its
folder in Finder and close it. Each has a tooltip and accessible name. Busy
close asks “N agents are working in <name>. Closing pauses them.” Cancel keeps
the tenant; Close uses the app's existing tenant-close action. Loading, empty
and retrying-error messages replace unavailable project rows. GLOBAL CONFIG has
one compact row with the global config path and Open. WHEN TREADLE QUITS keeps
the existing lifecycle switches and numeric input below it. The existing
TEXT/MUTED/GREEN/AMBER/RED inks, row geometry, outline buttons and keyboard focus
states apply, ENERGY 1 / RHYTHM 1 / MOTION 1. State text supplies meaning without
decoration or motion; section spacing separates the machine, folders and policy.

Settled tasks follows Workspaces in PROJECT. Use 36px history rows: a 13px
title and muted task id above 11px muted settled time, merge state, branch and
step progress. Keep the title and metadata clipped with ellipsis so long branch
names cannot widen the page. Right-align additions/deletions in the existing
GREEN/RED inks. The compact two-line layout fits report context without the
height of editable settings rows. Use the existing BACKGROUND, HOVER, BORDER,
focus treatment and system font; there are no new colours or motion. Rows have
stable task ids and complete accessible labels. There is no time tooltip; clicking opens the Report with the exact local settle time. List every settled task newest first; missing
times sort last and ties preserve daemon order. Read existing state/report
routes off the UI thread and discard responses from a previous project.
Keep a 28px “Search settled tasks…” input above the scrolling list, with the
matching “N of M” count beside it. Search uses case-insensitive word prefixes
across title, id, branch and module; all query words must match. Clear restores
all rows, and a query without matches gets its own empty state. Settings search
indexes only the page via settled/history/archive, never individual tasks.
Rows are semantic buttons with the library's Enter activation, hover fill and
visible accent focus outline. Opening dispatches the project endpoint and task
id to the main window, selects through the existing sidebar reveal path, opens
the report and brings that window forward. Settings stays available.

Changes apply live, without Save/Revert or Apply profile. Each accepted edit
sends one scoped PATCH /api/config/scopes, serialized behind the previous request. Text and
number fields commit on Enter or blur. Numbers filter non-digits while typing
and clamp to their bounds on commit with a muted minimum/maximum note.
Model IDs remove whitespace and control characters; profile names trim on commit.
Other invalid text shows an inline error. Failure rolls back the field and shows its row error. Later
edits rebase on confirmed config so failed values cannot leak into later writes.
Accepted writes finish even if the window closes. Inline errors use at least
a 14px line. A red outline is painted above the library focus state, so invalid fields
stay red while focused. Profiles are launch
recipes agents can choose when dispatching tasks, in two labelled sections:
Profiles has an Add profile action on its title row and editable
rows with Configure ›/Delete and enable controls, and “No Treadle profiles yet.” when
empty. Native has a read-only note, source-labelled groups, config file paths
in small muted mono text, Configure › and enable controls. Configure opens a
sub-page with a Profiles › name breadcrumb. Editable sub-pages contain name,
agent, model, approval, description, tool attachment and advanced args fields;
native sub-pages contain read-only recipe values and their source path.
Names omit the native prefix;
the locked source tag and its accessible “profile, read only” label remain.
Missing native paths read “Config path unavailable”; config contents are never
shown. Its independent empty state is “No native profiles found.” Turning on
Review, disabling its profile or deleting it chooses a replacement: a name
containing “review”, then Claude, then the first enabled profile. The row says
“Using <profile>”. Without an enabled profile Review turns off with a muted note.
Description help addresses agents choosing a task profile.
All surface/type/spacing tokens remain in theme.rs.

## Select and Combobox

`src/picker.rs` owns the shared controls, using GPUI's popup, focus and list
navigation. Settings and profile forms use the same outlined 28px trigger;
the scope picker uses the full 24px scope half described above. The outlined
trigger takes its label's width between 120px and 280px, aligns right
in the control slot, and ends with a muted paired chevron. Source tags sit beside
profile names in the menu. Hover and open fills belong to the outer box and
reach its border. The transparent, borderless inner trigger fills the 26px
interior, with value text and chevron centred vertically; it adds no inset fill.
Short enums use Select; review profiles, models,
terminal fonts, presets and project lists above five entries use Combobox.
New workspace uses the shared compact picker for the request's enabled profiles.

The popup aligns its right edge with the trigger, following the supplied Zed
font picker. GPUI clamps it within the window, flips above when needed, keeps
it at least as wide as the trigger and scrolls long lists. Rows use 28px/13px
geometry; fonts use 31px rows and their own family, with platform glyph fallback.
Treadle, Native and Project headings separate review sources in a 280px menu
with 12px heading insets. Profile names share a left edge; sources occupy a
96px right-aligned column followed by the selected check. Disabled rows
state their reason and expose it in a tooltip. Hover and keyboard
highlight use the same rounded tinted fill. The focused search field starts
the combobox; fuzzy word/prefix matches filter results and an empty query shows
all choices. Free text adds a final `Use "<typed>"` row. Models use one combobox,
with the current model as its label. Font lists start with monospace families;
All fonts at the end switches to the complete installed catalog.
Enumerate installed font families when Terminal first opens, so unrelated
Settings pages do not wait for font discovery.

Arrows move between enabled items, Enter selects, Escape closes and returns
focus, and plain Select supports letter type-ahead. Opening a picker focuses
its search/list; outside clicks and Tab dismiss it. An open popup owns Escape
before Settings navigation. Existing BORDER, BACKGROUND, TEXT, MUTED, HOVER and
ACCENT tokens maintain the native workbench's quiet hierarchy. ENERGY 1 /
RHYTHM 1 / MOTION 1; no new decoration or visual assets.

The profile description textarea is 280px wide, at least 80px tall, with
8px of space above and below it so the control clears adjacent row dividers.

Settings values should prevent or repair routine mistakes. Workers clamp to
1–256, timers to 0–525600 min, setup to 1–86400 s, terminal size to 6–72 px,
line height to 50–300% in steps of 5, and scrollback to 0–100000 lines in steps
of 1000. Zero retains the documented timer-disable meaning.

A single banner below the title reports malformed config files with the line
and message. Last-good values keep running; writes wait for repair. Open
config.json targets the failing scope. Restore last good first preserves exact
broken bytes in `config.json.broken-<timestamp>`. Valid reads maintain a private
`config.json.last-good` copy so recovery survives restart. A first-ever broken
file with no saved copy uses defaults and disables Restore. File changes refresh
the Settings banner without replacing text still being edited.

Unknown top-level config keys are ordinary configuration errors. Loading never
rewrites settings or translates old recipes. `orchestrator` and `hibernate_root`
remain current file settings.
UI patches change only touched values, preserve all untouched key order and
formatting, and use atomic replacement in both project and global files.

“Edit config.json” opens the selected project's `.treadle/config.json` in the
default editor from the title row. Projects offers explicit per-folder config
actions and a separate Global config row.
TREADLE pages open `~/.treadle/config.json` (or `$TREADLE_HOME/config.json`).
Opening it creates an empty file only if absent, preserving
existing content. OS permissions remain managed by macOS and skills by the installer.
Searching for a file-only setting shows its human label, or “Advanced settings”
when it has no label. Its key remains searchable without being displayed. UI edits
preserve unrelated current settings.

Settings read-only text, row descriptions, section headings, error text, and
page containers have stable IDs and explicit AccessKit roles and labels. Every
control is named for its row, including contextual profile action names. The
title-bar gear is named Settings. Connected is a static label; Stopped and
Reconnecting are named popup triggers with the shared keyboard/focus behavior.
Visible numeric/input captions use Label::for_field for focus-on-label-click;
the packaged widgets do not expose a native labelled-by relationship setter,
so their accessible names are supplied directly. See docs/accessibility.md.

## macOS app

Run `bash app/scripts/bundle-macos.sh` from the repository root to build the
`treadle-app` crate offline and create `app/target/release/Treadle.app`.
Both bundle versions come from `app/Cargo.toml`.
The stable bundle id is `dev.treadle.workbench`; macOS notification permission
belongs to this identity. Keep it unchanged across builds.

The script uses `CODESIGN_IDENTITY` when supplied, otherwise the hash of the
first valid Apple Development certificate in the keychain. Without one it
warns and signs ad-hoc. It verifies the signature before printing the app path.
Developer ID signing, hardened runtime and notarization are a later step.

Opening the app restores `~/Library/Application Support/Treadle/projects.json`
and its last qualified selection, best effort. `TREADLE_SOCKET` adds a temporary
project; `attach --socket PATH` overrides it. Explicit TCP development can use
`attach --url URL` with the token URL printed by `serve --tcp`. Connection
information displays the actual `unix:///.../<hash>.sock` endpoint, including
the private per-user temporary directory used when a home path is too long. With no projects, show the sidebar's
Open project… button and a centered wordmark with one matching Open project…
card. Opening resolves the main worktree and reuses or starts a detached port-0
daemon with `--no-root`, without a fresh agent. The bundle includes a release
`Contents/MacOS/treadle`, signed with the app's identity. Resolve that sibling
before `TREADLE_BIN`, checkout builds and PATH.
On first launch, Treadle requests native notification permission.
If denied, enable it in System Settings → Notifications → Treadle. The test
action reports Notification Center submission or disabled permission. Foreground
notifications request a banner, list entry and sound. Clicking one activates
the workbench and selects its task, waiting for daemon state when necessary.

The bare binary uses the same project window by default; an explicit program
still opens a local terminal, and `attach --grid` retains its test mode.
It uses the existing osascript → terminal-notifier fallback, whose sender and
notification permission depend on those tools. Native permission prompts,
visible banners/sound, and notification-click focus require a signed-app launch
check; the offline tests do not launch the GUI or access the keychain.

## Workspace and terminal commands

Terminal images use the Kitty graphics protocol in the vendored gpui-cn
element. Ghostty resolves the source crop, cell anchor and scaled pixel extent.
Frames share BGRA textures cached by image ID and generation. The painter
clips images to the terminal grid and draws the below-background, below-text
and above-text layers in order; each layer sorts by z, image ID and placement
ID. Geometry is refreshed on scroll and resize, and deleted or cleared
placements release their cached textures. No overlay, new palette or chrome
is introduced. Unicode virtual placements await a resolved-cell geometry API
from Ghostty. The upstream patch is recorded in
[TREADLE_PATCHES.md](vendor/gpui-cn/TREADLE_PATCHES.md).

Use gpui-cn Input and controlled Popover for workspace creation. The 360px
form defaults to Request, with a multiline request and profile picker. Both
modes have Workspace name, Branch (optional), a muted mono branch preview and
Start / Cancel (Create in Empty mode). Request starts focused in Request mode;
Name starts focused in Empty. Branch follows the derived title slug
until edited, and clearing it uses the task number. Slug and collision errors
stay inline. Enter inserts a newline in Request; the Start button submits.
Enter in Name or Branch submits; Escape closes. New workspace
uses a hover action on the project row and its context menu; the header plus
opens a project. All HTTP commands run outside the UI thread.

Each workspace remembers its own agent/shell tabs and selected tab. Tabs
stay 32px tall, with a 16px close control visible on hover and when selected.
Exited shells retain a dimmed tab until closed. Every agent tab has the same
close control; Close/Cmd+W stops it and removes its listed row and tab. The tab bar ends with Add shell or agent and a
command-menu chevron. Cmd+T / Cmd+W
work in terminal focus. The empty page is defined above.

Use gpui-cn ContextMenu for workspace actions, and DropdownMenu for terminal
commands. Commands reflect current state on open. Worktree/branch copying
uses daemon fields; Default uses repo / HEAD. Settled uses only the explicit
settled flag and moves immediately on settle/unsettle responses.

Merged workspaces (an owner whose gate is Merged or whose merge key is
`merged`) sort after every other active workspace, keeping daemon order within
each part. They get no group, header, mark or colour; Default stays first and
Settled last. Polls keep listed rows in place. Only a regroup reorders them,
and it runs after the pointer has been outside the sidebar for 2 s or on a
selection or settle. With at least one merged unsettled workspace, the project
row's context menu and its More actions menu offer "Settle merged (N)…". The
per-project Monitor shows the same action under its Merged filter. The
all-projects Sessions view has the Merged filter but no bulk action. Each
action opens one native prompt, "Settle N merged workspaces". It lists each
name, lists a workspace whose agent is starting, working, waiting or stuck as
"Skipped: agent working", and says what settling removes under the project's
`settle_cleanup`. Settle then settles the rest one at a time, without force,
and each daemon refusal shows as its own line in the command-error line.

Worktree size shows in four places, from the daemon's `worktree_bytes` and
`disk_free_bytes`. The Settle merged prompt follows each measured name with
"about X GB" and adds "About X GB in these worktrees" for the workspaces it
would settle; skipped ones are not counted. Report › Summary shows a Worktree
tile, in the Agent time tile's style, for an unsettled workspace with a
measurement: "about X GB", with the detail "estimate, includes build output".
Settings › Workspaces › Storage has one read-only Disk use row under Worktree
folder: "N worktrees · about X GB · Y GB free", read when Settings loads the
project. The New workspace popover shows one muted line above Start, "Y GB free
· workspaces here use about X GB", when free space is below twice the median
measured worktree; X is that median. Start still works, and the line is absent
until something is measured. Every size is an estimate: file lengths count
seeded build directories in full, though they share blocks with the main
checkout until rebuilt, so surfaces say "about". Sizes are decimal (GB, as
Finder shows them). Sidebar rows, the Merge tab and status marks show no size.

Traffic lights occupy a 16px control box centered in the 34px bar: the
inset is (34 - 16) / 2 = 9px. Breadcrumb padding is 78px with macOS SDK 26+
and 71px with older SDKs, discovered at build time. The full-height text row
uses centered alignment and a 16px line height, with zero top padding.

Manual workspace creation starts a plain shell owner. The plus menu adds any
installed registry agent or Shell, without profiles.
Tree icons, labels and trailing columns follow [docs/trees.md](docs/trees.md);
branch and approval details remain in accessible labels.

Context menus outline their workspace row, dismiss tooltips on open, and use
14px icons. Separate lifecycle, New shell, Copy, and Reveal command groups.
Workspace, owner-agent and Specs rows have separate menu states even when their task
ID matches, so one activation renders one menu panel and one focus target.
Stuck uses an amber warning triangle; hibernated uses a moon and slightly dimmed
content. A 28px Hibernated / Wake strip sits above the saved terminal. Waking
retains its socket and engine so the daemon's live redraw replaces the snapshot.
Both explicit settle and unsettle responses regroup the sidebar immediately.

Profile names use primary ink; descriptions use muted ink. Agent pills toggle
the profile filter, with All profiles clearing it. The bounded profile list
has the library's overlay scrollbar and a short scroll hint. The Wake control
is a 24px outlined button with primary ink. Settled non-done rows retain their
status glyph and dim their content. Draft root status adds no dot to the goal.
Sidebar tooltips omit session identifiers, fit inside the sidebar width, and
stay suppressed after a context menu closes until the pointer moves.

Live conflicts add one 14px TriangleAlert in AMBER to the existing 28px row's
trailing status area, with no extra badge or overlap text. The primary status,
glyph and activity dot stay unchanged. The tooltip says only “Merge conflict”. Peer, file and notice detail belongs in the Overlap tab. Clean,
pending, unavailable and ignored overlaps have no row mark or menu; their
evidence remains in the report. The icon's existing ghost button and 240px
ContextMenu offers Open overlap, Resolve and Ignore, once per peer, on right-click.
A normal click selects the first conflicting peer's Overlap tab. Workspace context menus have no overlap
items. The report's Overlaps section retains full paths, delivered notice time,
the merge-time resolve/review path and pending/ignored choices. Report mentions
and overlap notifications select the same per-pair Overlap tab. Clean overlaps
produce neither an icon nor a muted row line. Detection never tells agents;
only the user or root lead requests Tell agent. ENERGY 1 / RHYTHM 1 / MOTION 1: existing
semantic ink, typography and 4/8/12px spacing keep the workbench quiet.
Badges use the short status name for accessibility; tooltips never append multiline context.
Possible conflicts use existing amber ink; neutral context uses muted ink,
with primary ink on selected rows. Settings → Workspaces exposes Collisions
in both scopes, with the existing enum selector and one ignore glob per line.
Each field uses the normal source, reset, pending and error presentation.

Frozen terminals commit their measured surface below the banner after two
stable frames. Replay release requires an acknowledged matching cell grid;
physical cell-pixel differences do not block parsing. A frozen engine retains
its final frame if its socket closes, rather than restarting on each poll.
For a local frozen stream, matching TREADLE2 snapshot dimensions are read off
the UI thread. The snapshot is parsed at that saved grid and fitted to the
pane before its final screen is restored, preventing out-of-range cursor
addresses from overwriting the bottom row. Raw replay/scrollback and subsequent
live bytes retain their order; unavailable or stale metadata leaves them intact.

## Multi-agent workspace rows, tabs and settled reports

Evidence follows its step's verification in the same hanging-indent column.
Unassigned captures follow the agent's steps; review captures follow the verdict.
Each block has a 12px label and muted relative time, using the report's existing
8px spacing and flat BORDER outline. Terminal evidence uses the terminal colour
tokens and Ghostty's renderer at the recorded rows and columns, with 12px
JetBrains Mono. It never reflows when the report narrows: horizontal scrolling
keeps the grid intact. The initial viewport shows the first 12 rows; Expand and
Collapse change only the clipping height. Copy copies the complete plain text
and acknowledges with Copied. These are keyboard-accessible library buttons.
PNG evidence uses the existing 240 by 150px contain-fit thumbnail and opens the
system image preview. Labels and capture times stay visible for both kinds.
ENERGY 1 / RHYTHM 1 / MOTION 1 retain the workbench's compact report hierarchy.

Completed, reviewed workspaces that have not landed show Ready to merge. Their
leading branch icon becomes a green merge icon and keeps its activity dot.
Held, conflicting and check-failed records use AMBER; there is no trailing icon.
Specs starts with Pending plan and human-review decisions, then the spec tree.
Pending rows retain their compact title and phase label. Merge has its own
inspector tab and the notification bubble described above. Its single bounded
list includes every unsettled workspace with work steps, including guest work.
Drafts, reviewers, guests as separate rows and empty workspaces are omitted.
Queue entries follow `/api/merges` order, then ready workspaces, then the rest.

Each 56px row follows the compact Profiles hierarchy: a short 13px medium
TEXT label or slug, then a 12px muted branch followed by ` · ` and one short status.
Status names and ink come from `workspace_status`, exactly as in the sidebar,
Specs and report header. The daemon's detail is available in the Report. Status tooltips and labels use short_name(). Long names elide within 80% of the subtitle width,
leaving room for the branch. Status text
carries meaning independently of colour. Hover belongs to the outer row and
covers its title, control and right padding with HOVER. Inner action buttons
and queue pills have transparent fills so the row paints as one surface;
the queue number still swaps to X on pill hover. The selected workspace uses SELECTED
across the full row, including the control column and right padding. Rows focus the same sidebar
agent and center as a sidebar click while keeping Merge open. Controls do not
select the row. No summary expands; commits, files, steps, review evidence and
check details remain in the workspace report.

One 24px action area sits at the right. Ready work offers Merge, which queues
with settle, and a small chevron with Merge, keep workspace. Unfinished work
offers Auto-merge, which queues with when-ready and settle. Queued or merging
work shows an outlined queue pill, #1, #2 and so on, from the daemon's queue.
Its width stays fixed on hover while an X replaces the number; its tooltip and
accessible name are Cancel. Held or conflicting work offers Retry, with Cancel
in the row context menu. The report header reuses these direct actions without
changing inspector tabs. Pending controls disable repeat submissions; failed
actions show a readable error and allow retry. Queue reads and mutations run
off the UI thread, poll only while visible, and retain the last known order
while reconnecting. The empty list reads Nothing to merge. Existing 4/8/12px
spacing, flat surfaces and native keyboard focus keep ENERGY 1 / RHYTHM 1 /
MOTION 1; pills communicate queue position and notifications without decoration.

Settings has a Merge page in both scopes. Auto-merge offers Off, Merge only,
and Merge and settle. Project scope adds path-pattern and command rows plus
check and resolution timeouts. Validation appears at the edited row. Controls
use existing setting-row labels, reset/inheritance actions and keyboard focus.
These choices keep merger authorization visible and preserve the workbench's
compact hierarchy without adding palette, shadow or motion tokens.

Projects contains owner rows only, with listed agents beneath them. Guests remain
tasks in Sessions; spec-backed guests also appear in Specs. Their owner is shown
as `in <workspace title>` in workspace descriptions.
Both trees use the shared row defined by [docs/trees.md](docs/trees.md). Progress
includes all members; activity and agent rows use the shared live-agent filter.
Expansion retains manual choices across polls. Selecting an agent opens its
workspace and agent tab without changing another workspace's remembered tab.

Tabs start in the default order: agent tabs first (owner then guests), followed
by extra shells in agent order. Dragging a tab over any tab strip, its own or
another pane's, shows a 2px accent insertion marker at the gap nearest the
pointer, and dropping places the tab there; over the terminal area the split and
center zones are unchanged. The tab menu's Move Left and Move Right, next to the
pane moves, step a tab one place and are disabled at the strip's ends; there is
no shortcut. After the first reorder, that workspace keeps your order through
refreshes and restarts: closed tabs leave, new tabs (a reviewer, a shell, a
file, a Report) append at the right end, and Default's Overview stays first.
Agent tabs show agent/profile identity and status, with close/Cmd+W confirmation
only for starting, working, waiting and stuck agents. Idle,
hibernated and exited agents close immediately. Closing a hibernated
session ends hibernation, keeping its session id and report history; closing
an owner keeps the workspace available. Tabs follow daemon presence, with no
hidden-agent flag or Show agent terminal command.
Their context menus reuse Hibernate/Wake/Stop. Shell
close and exited-tab behavior is unchanged. The plus menu offers installed
registry agents, then Shell. Network requests stay
off the UI thread; pending/error and profile-loading states remain visible.

An explicitly settled workspace replaces the center with a report; a completed
but unsettled agent still has terminals. Report polling starts on selection,
runs about every 10 seconds while visible, and stops when hidden. Failed refreshes
back off for 2, 4, 8, 16 and then 30 seconds, retain the last report, and use
the shared quiet-failure and muted Reconnecting… behavior with a readable error. Loading, empty and stale-refresh states are explicit. The report uses the
existing flat surfaces, borders, 4/8/12px spacing, the shared type scale and semantic
ink. No new palette, shadows or decorative charts are introduced.

Every Report, live or settled, has Summary, Spec, Agents, Commits and Files in
that order in the existing Settings capsule, with a remembered page per workspace.
Spec stacks read-only task documents on one scrolling page: the owner first,
then members in dispatch order, using creation time before dispatch. Each task
title is clipped with `Limit::Row` above selectable Markdown in the Spec tab's
shared file-viewer style. Existing Open in editor, Copy path and Reveal in Finder
controls and the shared path-actions menu use the endpoint's actual main-project
path, including after settlement. No new typography, colour or motion is needed;
the document is the focal content, with 24px between tasks and 8px within them.
Tasks without a spec are omitted. An empty page says “No task spec” in MUTED;
loading uses the same muted status, and failed reads show readable RED text
under the affected task's title with Retry. Other documents remain readable.
The not-started task's Spec tab keeps approval and dispatch.

The report header uses the shared page title. Its badges row places status and
settled time on the left and Unsettle / Copy branch on the right. Actions wrap
under the badges when space is tight and remain right-aligned. The branch stays
below that row in JetBrains Mono. This keeps title actions together without a
separate action row in wide centers. Summary tiles form three
equal columns when the content is at least 560px wide and two below that, with
8px gaps. An incomplete final row keeps the same column width. Each card has
an 11px muted label, 20px medium TEXT value and 11px muted detail. Agent time
remains a full-width card underneath, with its single stacked bar. Working is accent,
waiting amber, idle muted and stuck destructive. Hibernated is a separate
segment filled with BORDER and a MUTED legend, distinguishing released time
from idle without adding a status color. All five durations contribute to
the total, including hibernation in pause and close modes. Legends carry labels and
values, so color is never the only distinction. Agent time is explicitly summed
across agents and is never labeled wall time. Tables have bounded horizontal
scrolling and clipped cells; the report has one retained vertical scroll handle.
Agents, Review, Steps, Commits and Files use the shared section heading, with
24px above each section and 8–12px within. Step titles use 13px TEXT, summaries
12px TEXT and verification lines 12px MUTED. A step's status and number occupy
their own natural-width prefix; title, summary, note and verification share the
adjacent column, so wrapped text keeps its hanging indent. Agent group labels
above steps use the secondary 12px MUTED style. Review starts with the task title,
a small verdict pill with 11px status ink, 8px horizontal and 2px vertical
padding and a 12% status-colour fill, then muted reviewer
identity and duration. Its body uses 13px TEXT, a 20px line height and a 680px
measure. Newlines separate paragraphs; inline numbered findings and dash lines
become hanging-indent lists; backtick spans use JetBrains Mono. A trailing
Verified: or Checked: group is a separate muted paragraph. This is a small
formatter, without Markdown headings, links or other Markdown features.
Review screenshot evidence follows the verdict in a wrapping row with 12px gaps.
Each flat, bordered button contains a 240 by 150px image box using contain fit
and the screenshot filename in 12px TEXT. The image keeps its aspect ratio and
the filename truncates within the button. Existing hover and keyboard focus
styles apply; activating the button opens the PNG at full size with the system
viewer. Images load from the review's retained directory in the main project.
No screenshots means no thumbnail row; a permission skip remains visible in the
verdict text. The fixed preview box prevents layout jumps while images load.
Paths, SHAs and verification use JetBrains Mono. Missing usage is an em dash, cache hit uses read / (input +
read + write), memory is the maximum agent peak, numbers use k/M and durations
use compact hours/minutes. Report controls and rows keep library focus and
hover feedback. No event handler requests an animation frame.

Headless verification uses the offline release build and tests, including the
daemon fixtures. Reviews of `app/` changes also launch the isolated fixture
below and inspect screenshots when Screen Recording permission is available.

### Human review from the report

Review settings offers a Human review Select: Off, After agent review and
Instead of agent review. Global/project scopes use the existing override/reset
rows. Profile editing adds Use project setting to the same choices, preserving
any existing agent-review override. These are short enums in existing Select
geometry, with immediate saves and the standard pending/error feedback.

The report header offers Approve and Request changes… for each completed,
active worker. A multiline note box opens above the agent details, keeping
the draft close to the steps and evidence below. Comment actions on steps and evidence add removable
chips labelled with the evidence title and step number; each chip has its own
note field. Cmd-Enter submits, Escape closes the draft, and Cancel preserves
it until the workspace changes. Opening an image tab preserves the draft when
returning to the same workspace. Sending disables inputs and duplicate actions;
errors stay beside the note and retain all draft text. Successful submissions
refresh the task and show reviewer “you” in the same history as agent rounds.

Use existing Button, Textarea, BORDER, HOVER, TEXT, MUTED, ACCENT and SPACE_1/2/3
tokens. Flat rectangular controls preserve report hierarchy; wrapped chips
keep long evidence labels inside the report. System typography keeps notes
readable; spacing separates each quoted comment from the overall note. Existing
focus and disabled states apply. ENERGY 1 / RHYTHM 1 / MOTION 1, with no new
assets, colours or motion. Awaiting your review uses accent ◐ from the daemon's
phase and shares the inspector's pending list with plan approvals.

The [human-review fixture captures](../docs/fixtures/human-review/README.md)
show the pending decisions, quoted draft with terminal evidence, and retained
human review history. The native fixture verifies Cmd-Enter submission;
headless tests cover draft validation, comment deduplication and rendering.

## Fixture launch for review

Build the worktree's CLI and app from its root. The app's toolchain file selects
Rust 1.99.1; Ghostty requires Zig 0.17.x on PATH or selected with `ZIG`.

```sh
cargo build
(cd app && cargo build --release --offline)
fixture_dir=$(mktemp -d /tmp/treadle-review.XXXXXX)
app_pid=$(target/debug/treadle cua launch "$PWD/app/target/release/treadle-app" \
  --env "TREADLE_BIN=$PWD/target/debug/treadle" -- \
  --fixture "$fixture_dir" --screen workspace)
```

`--fixture` must name an existing directory below the system temporary
directory. It creates a fresh `treadle-fixture-<pid>-<time>/` child, re-execs
before app initialization with HOME, CFFIXED_USER_HOME and XDG paths inside
its `home/`, then creates `treadle/` and `sample-app/`, each with sample Specs,
an unsettled workspace and a settled report. Existing fixture runs are never reused.
The sample branches are `treadle/fixture-workspace` and `treadle/fixture-report`,
with matching named worktree folders and stable fixture selection ids.
The sidebar also includes Reviewing fixture task, Changes requested fixture
task, Done fixture task and Review blocked fixture task, with a queued review,
deterministic verdicts, reviewer identities and a missing-review-profile block.
The `request` fixture is Fix flaky login test with a pending plan and two proposed
steps. Use `--screen specs --select request` for its in-place actions, then
Cmd-N for Request mode. The [request captures](../docs/fixtures/request-workspaces/README.md)
record the form, proposed plan and approval lifecycle.
Done fixture task has a committed edit conflicting with the current base, and
Held merge fixture task retains a failed-check reason. Select `done` or `held`,
then open Merge to inspect its compact row and direct action. See the
[Merge tab captures](../docs/fixtures/merge-tab/README.md).
They launch no agent processes. Capture `--screen specs`
to inspect all three phase glyphs together in both trees.
Committed captures show [the three task phases](docs/fixtures/review-status/review-phases.png),
[the Reviewing report](docs/fixtures/review-status/report-reviewing.png) and
[the report after review is turned off](docs/fixtures/review-status/report-review-off.png).
The [blocked-review release captures](../docs/fixtures/review-status/review-blocked.md)
show the amber marks, selected phase, tooltip, needs-you activity and full
accessibility reason for the blocked fixture.
Saved projects and native profile discovery use the isolated HOME. Desktop notifications are
disabled for this launch. `TREADLE_URL` is ignored; `--url` and `--grid` cannot
be combined with fixture options. `TREADLE_BIN` selects the worktree's daemon.
Logs and generated project data remain in the fixture directory for inspection.
Each project's supervisor stops its daemon even if the reviewer terminates the app
process. Delete only the temporary fixture directory when finished.
Fixture daemons use `Pool::fixture` in each project's `.treadle/check-slots/`
for checks, reviews, merges and their status reads. They never join the real
machine-wide check pool. Production CLI fixture tests verify private slot
acquisition and daemon cleanup.

Pass `--env TREADLE_FIXTURE_COLLISIONS=1` to `cua launch` for live collision
evidence. The selected Status reasons workspace runs a controlled local TUI
fixture; no vendor agent runs. Its dirty edits conflict with t247's committed
edits and merge cleanly with t248's dirty edits. Two `views.rs` paths test suffix
disambiguation. Escape ends the fixture's busy state so Wait can be exercised.
The project overrides global Off with Show, for both Settings scope captures.

Launch again with the same `--fixture` directory and one of these options:

| Screen | Options |
|---|---|
| Unsettled workspace | `--screen workspace --select workspace` |
| Default workspace | `--screen workspace --select root` |
| Settled report | `--screen report` or `--select report` |
| Settings | `--screen settings --page review` |
| Permission setup over the workspace | `--screen permissions` |
| Specs tree | `--screen specs` |
| Settings › Memory, with project and user notes | `--screen memory` |
| Project memory list | `--screen settings --page memory --scope project` |
| User memory list | `--screen settings --page memory --scope all-projects` |
| Project note detail | `--screen settings --page memory --scope project --note mfixture-writer` |
| User note detail | `--screen settings --page memory --scope all-projects --note ufixture-style` |
| Open Hibernation dropdown | `--screen settings --page monitor --scope project --dropdown hibernate-mode` |

For deterministic permission UI captures, pass
`--env TREADLE_FIXTURE_PERMISSIONS=missing`, `granted`, `not_working` or `reopen` to `cua launch`.
This overrides only the fixture's displayed grant state and initial Screen
Recording state, and is ignored outside fixture runs. Capture both
`--screen permissions` and `--screen settings --page permissions` in these
states. It does not change macOS grants. Allow… still requests the exact pane;
Reopen Treadle in an unbundled development build shows an inline error.

To capture New workspace, launch the workspace screen, send `cua key cmd+n`
to its window. Check Request and its profile default, then select Empty and
type a workspace title. Verify the Branch slug follows it,
then edit Branch, change the title again, and clear Branch. Capture the derived,
invalid and cleared states. Creating a workspace with a taken slug must leave
the form open with the server collision error. Use the disposable fixture only.

Settings pages are `profiles`, `global-profiles`, `memory`, `terminal`, `terminal-palette`, `review`, `merge`, `monitor`, `workspaces`, `settled`, `safety`, `notifications`,
`permissions`, `projects`, `skills` and `delivery`. Pages start in the project's
scope, with app-only pages selecting All projects automatically; prefix other
pages with `all-projects/` for the global scope. `global-profiles`
is retained as an alias for `all-projects/profiles`. Defaults are the
unsettled workspace and Profiles page.
`--scope project` or `--scope all-projects` explicitly chooses the Settings
scope; `user` is an alias for `all-projects`. The legacy `--screen memory`
selects the Memory page and accepts the same scope and note options.
`--note` opens an existing note after configuration and note data load, using
the normal in-page detail. Project notes are `mfixture-writer` and
`mfixture-review`; user notes are `ufixture-style` and `ufixture-env`.
`--dropdown hibernate-mode` opens Monitor's loaded selector directly. These
fixture targets require no mouse or Accessibility input to prepare a capture.
`--page profiles/codex` opens the seeded fixture profile's sub-page after loading.
`--page all-projects/profiles` shows the reusable catalog. Use `--projects 1`
for the name-only scope half and `--projects 6` for the searchable project picker;
the default is two projects. Both projects have isolated supervised daemons.
The fixture includes global
shared/portable profiles, a model-only project override and a project-only codex
profile. It also supplies a deterministic, read-only `codex:fixture` native profile
and its isolated `~/.codex/fixture.config.toml`, without running an agent CLI.
Capture both `profiles` and `global-profiles` when reviewing inheritance.
`--page search/review` runs a cross-section search after loading. Capture each
fixture through `treadle cua` and close that fixture process immediately after
the capture or failed capture attempt; do not leave review windows running.
Fixture launches suppress automatic first-launch permission onboarding; missing-grant
failures and `--screen permissions` can still show setup. Settings handles grants
in its own window. The sample project is explicitly labeled as a fixture; customize only its
temporary data when a task needs longer titles, more rows or other states.

Wait for the selected screen's data to load and layout to settle, then capture
the affected screens into the directory named by the review brief:

```sh
shot=$(target/debug/treadle cua screenshot --pid "$app_pid")
cp "$shot" /path/from/review/brief/workspace.png
# For Settings, find this pid's window titled Settings and use its id.
target/debug/treadle cua apps
target/debug/treadle cua screenshot --window <settings-window-id>
```

Open each PNG with the reviewer's image tool. Check layout, alignment, clipping
and text against the task's acceptance criteria and this design contract.
For inactive-terminal review, capture a hibernated agent beside a live agent
in split panes. Check that only the saved content is darkened and that the
status banner and Wake control retain their normal brightness. Drag-select,
copy, Select All, scroll and open the context menu before waking the agent;
these actions must leave it asleep. Typing or Wake resumes it, with the scrim
remaining until live output arrives. The terminal-panel UI tests also inspect
the painted scrim bounds and opacity, exercise these interactions, and cover
paused, hibernated, waking, exited, live and shell states.
Capture changed screens at the default 1440 by 920 workspace size and check
narrow-window behavior when the task changes responsive layout. Screenshot
buttons in reports wrap at the available width, preserve the whole image and
open it at full size; verify hover, keyboard focus and activation in a live pass.
The daemon retains screenshots in the main project's `.treadle/reviews/<task>/`
with the verdict. Report those paths and explicit visual rulings in the summary.

If capture reports no permission, continue the code review and include
`visual check skipped: no Screen Recording permission`. The user can grant
Screen Recording once in System Settings > Privacy & Security > Screen &
System Audio Recording (Screen Recording on older macOS), enable the app
running Treadle.app, or use Settings > Treadle > Permissions > Allow… and Reopen Treadle.
Only a user click on Allow… requests a grant and opens the exact System Settings pane.
Treadle never changes a setting. A build, launch or other capture error remains a review finding.


## Computer-use verification

Follow [the manual acceptance commands](../docs/computer-use-checks.md) for
window-only capture, GPUI click/shortcut input, focus restoration and native
permission setup. The permission dialog uses the same 520px Dialog geometry as
git initialization. Granted/Missing is live text with semantic ink; Allow…,
Reopen Treadle and Not now retain library keyboard and hover behavior. Native
runtime behavior requires a signed-app GUI pass; unit tests do not establish
macOS grant attribution. State.capture_backend records the successful process.

## Machine server lifecycle

Cmd-Q with working, waiting or compacting agents opens the existing 360px
Dialog above the project window. The message names the count and explains
that reopening resumes the agents. Cancel keeps keyboard focus in the app;
Quit is the primary action. The existing checkbox stores “Don't ask again”
only when Quit is chosen. Escape dismisses the dialog. With no busy agents,
quit is immediate. No new colours, typography or motion are introduced.

Settings › Projects is in All projects, including when the last folder closes.
Its single server row uses the live lease and GET /api/server; tenant rows use
GET /api/projects in the app's folder order. App lifecycle rows use the existing Switch and numeric input:
“Confirm quit while agents work”, “Resume working agents on launch” (default
on), and “Server idle timeout” (seconds, default 600, range 0–3600). Its help
explains that the app must be gone and nothing running for the whole timeout;
busy work and user needs keep the server running. Saved values stay unchanged.
These preferences live
at app scope. Errors use the existing inline setting error surface. The current
compact dark workbench, restrained accent and keyboard focus treatment remain
the direction for these controls.
