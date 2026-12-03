# Trees: Projects and Specs

The left **Projects** tree and the right **Specs** tree use one row design. The
structure follows ThinkRail's spec tree; the material is ours (Zed, see
`DESIGN.md`).

## The row

One component for both trees.

```
| indent | chevron | icon | label ...................... | trailing |
  18px×d    14px     14px    flex, one line, ellipsis      right-aligned
```

- **28px, one line, never wraps.** Long labels end in an ellipsis; the full
  text is in the tooltip.
- **Indent, like Zed's project panel:** one fixed step per depth and nothing
  else.
  - The step is the chevron slot plus its gap (14 + 4 = 18px), so a child's
    chevron sits directly under its parent's icon.
  - Every row starts with the same 8px inner padding from its inset edge.
  - No row type adds its own padding, spacer or offset. The sidebar used to
    stack a container indent, a per-row `pl` and a blank icon slot, which pushed
    agents too far right.
  - The chevron slot is always reserved, blank when the row has no children, so
    icons line up within a level.
- **One function draws every row** in both trees (e.g. `tree_row(depth, ...)`),
  so the Projects sidebar and Specs can't drift apart again.
- **Icon** says what the row is (project, worktree, agent, goal, module…).
  Status never takes the icon slot, except for tasks and steps, where the status
  is the thing.
- **Trailing** holds muted `done/total` on worktrees and Specs rows, right-aligned
  in a 44px count slot. It takes its content's width, capped at 88px when tags
  are present. The label fills the remaining space up to that content, with
  a zero minimum width so it elides only at overflow. Empty trailing content
  reserves no column. Specs also put draft and stale tags here. The project row
  has no count: its trailing content holds hover/focus actions only.
  Projects has no trailing status glyphs.
- **No guide lines, no separators, no pinned header layer.** The root row
  (project, goal) is the first row of the same scrolling list, styled like the
  others.
- **Hover:** a `HOVER` fill, 3px radius, inset 4px from the panel edges.
- **Selected:** a 1px `ACCENT` border with a faint `SELECTED` fill, the same
  radius and inset. This is ThinkRail's outlined selection, in our accent.
  In Projects, only the most specific visible selection gets the outline: the
  active agent row when listed and expanded, otherwise its worktree. Never both.
  Keyboard focus uses `focus_visible`.
- **Chevron** toggles without selecting. Clicking the row selects. Manual
  toggles persist and take precedence. Selection and default expansion only
  open rows; openings accumulate. Only chevron clicks close them, in either tree.
- **Tooltip:** one short line, at most about 50 characters. Review rows wrap
  their full summary so findings remain readable.

## Status

Project and worktree rows show activity from **listed live agents only**, the
same agents as the sidebar and tabs. They have exactly three outcomes:

| Activity | Badge colour |
| --- | --- |
| needs you: any agent waiting or stuck | amber (`AMBER`, the waiting colour) |
| working: otherwise, any agent working or starting | green (`GREEN`) |
| quiet: idle, hibernated, done, exited, or no agents | gray (`MUTED`) |

Needs you takes priority over working. Hold working for 2 seconds after the
last working poll before returning to quiet, so brief quiet polls do not blink
the badge. The badge is static: a 6px dot over the icon's bottom-right corner,
with a 1.5px ring in the surrounding background and a 2px overhang. The project
always shows one, gray when idle. Worktrees (including Default), agent rows and
agent tabs use the same badge. Agent colours come from their own status:
working/starting green; waiting/stuck amber; everything else gray.
Settled workspaces have no badge, only their counts. No lifecycle checks,
crosses, moons or separate stuck warnings appear on Projects rows or agent tabs.

Specs tasks and steps, and Sessions, keep their existing status glyphs:

| State | Look |
| --- | --- |
| working | accent, animated |
| needs you (waiting, stuck) | amber, or red for stuck |
| idle | muted hollow circle |
| hibernated | muted moon |
| done | green check |
| exited or failed | muted or red cross |

## Projects

```
PROJECTS
▾ [folder•] agents-lab                 + ⋯  (hover/focus)
  ▸ [house•]  Default
  ▾ [branch•] settled-spec-read          2/4
       [codex•] codex
       [codex•] report-spec-page
       [claude•] Review
       [term•]   Check
  ▸ [branch] Format names                2/2
  ▸ [archive] Settled                      10
```

- **Project (depth 0):**
  - folder icon with an activity badge and repo name; the badge aggregates the
    listed live agents of all active worktrees, Default included;
  - trailing: empty normally; on hover or keyboard focus anywhere within the
    row, show two right-aligned 20px icon buttons, "+" (New workspace) and "⋯"
    (More actions). Keep both visible while the form or either menu is open.
    Hidden actions take zero width and visible actions take 44px; labels use
    the space while actions are hidden. Row height stays fixed. The project
    has no total in its row, accessible name, or tooltip;
  - "+" opens the existing name-only form anchored to the project row. "⋯"
    opens below its button with Reveal in Finder, Copy path and Close project;
    right-click adds New workspace… first, since + sits beside ⋯. While the
    machine server is Stopped, the project has a red badge and Start server in both menus. Both actions use the existing
    icon-button hover/focus styles, tooltips and accessible names. The Projects
    header "+" opens the native directory picker for Open project…;
  - Clicking the label opens the project; its chevron toggles it. An overview is a later
    round.
- Projects share one scrolling tree. Only the selected project has a selected
  workspace/agent outline. Expansions and workspace/tab selections remain per
  project. Close detaches viewers while leaving its daemon and agents running.
  [projects.md](projects.md) defines discovery and persistence.
- **Worktree (depth 1):**
  - branch icon (house for Default), its activity badge and the workspace name;
    activity reads `workspace_status.key` using the Status marks table in
    `app/DESIGN.md`, including green Merging and a muted waiting-check clock.
    Plan approval uses ListChecks; Default otherwise keeps its house icon;
  - trailing: `done/total`;
  - a chevron only when it has live agents.
  - Default hosts manually added agents in the main worktree without requiring
    another agent first. Its add menu is Shell, Claude, Codex, Smith. Guests of
    Default have ordinary agent rows/tabs and Hibernate/Wake/Stop controls,
    plus the same close button as all agent tabs. They cannot be settled; closing retains
    the record but removes the terminal from the active tree.
- **Agent (depth 2):**
  - agent logo with its own status badge and its task name: short label, spec
    file stem, then title clipped at `Limit::Row`. Owners and agents whose name
    matches the workspace use their profile. Manual Default agents also keep
    their profile, falling back to the CLI name;
  - no status text after the name. The dot and trailing mark carry status;
  - terminal tabs, Monitor and Report's Agents page use the same names.
    Duplicates receive ` 2`, ` 3` in creation order. Hover and accessibility
    text read `<name> · <profile> · <status name>`, clipped at `Limit::Tooltip`;
  - only agents that are actually there (they have a terminal or hibernated
    screen). A finished reviewer stays until closed. Its label and tab title read
    **Review** for the owner or **Review · &lt;task name&gt;** for a member,
    retaining the agent's logo and activity badge.
- **Settled (depth 1 header):** a muted Archive icon and "Settled" label, using
  the shared row like Specs, with its total in the trailing count column. It
  starts collapsed per project and remembers the user's choice across polls
  and project switches. Settling another workspace never opens it.
  When open, it shows the eight most recently settled workspace owners, newest
  first by settle time. Missing times sort last; equal times keep daemon order.
  If more exist, a muted **Show all (N)** row at depth 2 expands the rest in
  place, with the total `(N)` in the trailing column. The Show all row disappears
  once all are shown. Collapsing Settled resets it to eight for the next opening.
  Explicit selection from Specs, Sessions or a notification opens the project
  and Settled group, and shows all when the selected workspace is beyond the
  limit, even after a manual collapse. Polling never performs this reveal.
  Settled workspaces sit at depth 2 with a branch icon, no chevron and no agents.
  They show only `done/total`, with no status mark. Clicking one opens its report.

Claude uses the supplied `claude.svg`, tinted brand orange `#D97757`; Codex uses
`openai.svg`, tinted `TEXT`. Smith keeps `Hammer` in its existing tint; Shell
uses `Terminal`. The same icons appear in agent tabs, the 160px-wide add menu
and Sessions. Logos are embedded through an asset source layered over GPUI's
icons; `assets/agents/NOTICE.md` retains their attribution. Plain shell tabs
keep their terminal icon and close control, without an agent badge.

Every agent tab also has the 16px close control: visible on the active tab and
on hover for inactive tabs. Close and Cmd+W stop the agent; they never merely
hide a tab. Idle, hibernated or exited sessions close immediately, regardless
of launch origin, root identity or reviewer status. Starting, working, waiting
or stuck agents show a small Stop/Cancel popover anchored to the tab;
Escape cancels. Closing a hibernated agent ends hibernation while preserving its
session for history. Closing an owner leaves the workspace and its other
agents/shells intact. Tabs and sidebar rows disappear optimistically, selecting
the neighbour; errors restore them. Cleanup runs behind the daemon's lifecycle
lock. Confirmation wrappers preserve full tab/row height at both wrapper
levels. There is no Show agent terminal command. The empty center is specified
in DESIGN.md's Empty states section.

## Specs

```
SPECS                                       ×
▾ [book]    Agents lab                   4/8
  ▾ [network] Agents lab architecture    4/6
    ▾ [box] Greeter                      4/6
      ▸ [box] Name formatting            draft
      ▸ ◐ Render tests                   2/4
      ▸ [archive] Settled (1)
▾ [folder] Unassigned
    ○ Investigate a report               0/2
```

- **Goal (depth 0):** book icon and title; trailing `done/total` for the whole
  project. It is the first row of the list, not a separate header.
- **Architecture:** network icon and title.
- **Module and feature:** box icon and name only. Tooltip and accessibility
  label use the capped title; the Spec tab shows the path. Every spec remains in the tree even when it has no open
  tasks or no tasks at all. Child modules appear before their parent's tasks.
  A module has a disclosure when it has submodules or spec tasks, including
  settled tasks. Hidden manual agents and reviewers do not create a disclosure.
- **Tasks** that are not settled sit directly under their spec, after its
  submodules. Their icon slot is the task's status glyph; trailing is `done/total`.
  An unstarted task waiting on spec inputs adds a muted Clock in the right-edge
  group immediately before the count. Its capped tooltip is `Waiting for <name>`
  with one input name. A blocked input uses the shared red inline-error ⚠ in
  the same position, with the daemon's reason on hover. Neither adds text or
  a mark immediately after the task name. Started and settled tasks keep their
  existing Tree marks. Full input names appear only after opening the Spec tab.
  Completion alone does not settle a task: a done task stays here until explicitly
  settled.
- **Settled:** a module with settled tasks ends with one muted archive row,
  `Settled (N)`, collapsed by default. Opening it lists that module's settled
  tasks one level deeper, with their usual status, steps and Review children.
  Submodules own their settled groups; a parent's group contains only tasks
  assigned directly to it. Counts on the module, its ancestors and the goal
  still include settled work. Each group remembers its own chevron choice,
  independently of other modules, polling, and settle/undo changes.
- **Unassigned:** tasks with an empty or unknown module share one folder node
  at the end of the tree, after every spec. It uses the same task and Settled
  grouping. It opens by default when it has active work; otherwise it starts
  closed. Omit it when there are no eligible unassigned tasks.
- **Manual agents:** records with `manual: true`, and Default-hosted agents
  without a spec, are workspace activity and never appear in Specs or affect
  its default expansion. This applies even when a manual record is linked to
  a module. Spec-backed guests remain eligible.
- **Steps** sit under their task: the step glyph and `n. title`, one line. A
  done step's summary goes in the tooltip, not a second line.
- **Review** sits after the steps at the same child depth, using `tree_row`
  and its reserved chevron, icon, label and trailing slots. Reviewer tasks
  (`review_of`) never appear as separate task rows, including in Unassigned.
  One child shows the latest round from the target's current review, styled
  like a step: the verdict glyph in the icon slot, then the **Review** label
  and the muted short reviewer name, with an empty trailing slot. The glyph is
  running (accent `◐`), passed (green `✓`), changes (amber `!`), failed
  (red `×`), or not started yet (muted `○`); the state word is in the tooltip. A task with a queued
  reviewer and no verdict record shows not started yet; an unreviewed task
  has no Review child. A task with only a review still has a disclosure.
  The full summary appears in a wrapping tooltip and accessible label.
  Clicking selects a listed reviewer's workspace and tab, including paused or
  saved screens. When its reviewer is closed, clicking opens the task's workspace
  report and its full Review summary. Close report, Escape or task/workspace
  selection returns to terminals. Task counts include
  steps only. Plain `treadle status` likewise nests `↳ review  claude  passed`
  below the target, while its JSON remains the daemon's unchanged task list.
- **Spec status:** `draft` is a muted tag in the trailing column, `stale` is
  amber, `deprecated` is muted with strikethrough. `active` shows nothing.
- **Defaults:** goal and architecture open; a spec node opens when it has
  unsettled starting, working, waiting, stuck or idle tasks in its subtree.
  Other modules start closed. Once open, it stays open across task status
  changes and later selections. Selecting tasks/specs opens their ancestors,
  including a settled task's Settled group, unless a manual chevron choice
  closed one. Only a chevron click closes a row; the tree never auto-collapses.
- **Clicking a spec** opens a read-only Spec tab in the selected workspace,
  including a settled workspace. Reopening the same goal, architecture, module
  or submodule selects its existing tab. The spec row stays selected while that
  tab is active. The center has no spec overlay.

The Specs header's **Tree | Graph** capsule uses the Settings segmented-control
geometry. Tree is the default; each project retains its choice across polling,
panel hiding and project switches alongside expansion state.

Graph shows only spec tasks that have inputs or are inputs to another spec task.
Isolated tasks remain in Tree. Nodes form columns from left to right by the
longest dependency path, with an arrow from each input to its dependent.
The graph scrolls horizontally and vertically, with the same theme tokens in
light and dark. An empty graph has one muted line: “No specs have inputs.”

Each node contains the short task name and one status mark: muted GitMerge for
verified landing, the existing blue breathing dot for running, an amber dot for
needs-you, muted Clock for waiting, or the shared red ⚠ for blocked inputs.
Drafts are dimmed; other lifecycle states retain their existing task mark.
Settled alone does not prove landing. Hover shows the short state, the one capped
waiting input or the blocked reason. Node accessible labels include the name
and state. Tab visits nodes in left-to-right column order; Return and click
select the task using Tree's leading-tab rule and selection outline.

## Workspace leading tabs

Selecting a task from Specs, the Workspaces sidebar or another entry point
uses the same leading tab:

| Workspace state | Leading tab |
| --- | --- |
| Not started, with a task spec | Spec, pinned first |
| Waiting worker plan | Plan |
| Running | Agent terminal |
| Settled | Report |
| Default | Overview |

Unstarted tasks without specs keep their empty workspace. Plan tabs are opened
on demand rather than synced. A waiting-plan task row still opens Plan directly,
resolving the source task for reviewer rows. Polling preserves the active tab;
the leading-tab rule applies when selecting a workspace.

Spec tabs share a title, selectable rendered Markdown, path, Open in editor,
Copy path and Reveal in Finder. They use file tabs' editor selection and reveal
the file itself in Finder. Titles and daemon errors use `short_text::clip`;
tooltips use short action labels. Loading, error and Retry states stay in the
tab. Existing flat surfaces, type, spacing, buttons and document icons apply;
input waits reuse the muted Clock and blocked inputs reuse the shared red
inline-error mark.

A never-started task's draft spec offers **Approve and dispatch** when inputs
are absent or finished. With unfinished inputs it offers **Approve**. Approval
keeps the pinned Spec tab selected, shows the waiting input or blocked reason
in the button area, and offers **Dispatch** as the explicit manual override.
The muted module · profile · step-count line adds capped `after <names>`;
the opened Spec body's Inputs section lists every name and input-state detail.
An active spec offers **Dispatch**. Pending requests say Approving… or
Dispatching… and disable the button. A rejected
dispatch shows the daemon's error inline. Acceptance, including a queued
dispatch, selects the agent tab and unpins the Spec tab. That tab remains
read-only and closable without a dispatch button. Structural Spec tabs are
always read-only and closable, and never show a dispatch button.

Use per-module Settled groups without an Active/All filter. The module structure
and its all-task counts remain visible, and history can be opened in place
without changing a global visibility mode. This follows the Projects tree's
existing Settled pattern.

`treadle status` hides settled task rows and their step/review details by default.
`treadle status --all` includes them. Both keep every module and the unchanged
all-task progress totals. `--json` still returns the full daemon state, with
settled tasks and reviewer records, regardless of `--all`.

## Defaults chosen (change in review)

1. Selection is an accent-blue outline (ThinkRail uses green).
2. Projects activity is a static online badge on the icon. Worktree counts stay
   on the right; the project reserves that space for hover actions. Specs task
   and step glyphs keep their meaning.
3. Steps are one line, with their summaries in the tooltip.
