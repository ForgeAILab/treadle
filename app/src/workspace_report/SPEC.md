---
id: app-report
type: submodule-design
title: Workspace report and Merge tab
parent: module-app
status: draft
---

## Responsibility

Own workspace reports, human review screens and the Merge inspector tab.
Present steps, task specs, agents, review rounds, evidence, commits, files and merge/check
state, and send explicit review/landing actions to Core.

## Owned files

Paths are repository-relative; this spec also owns its own document.

- `app/src/workspace_report.rs`, `app/src/workspace_report/`: report polling,
  rendering, review summaries, human review drafts and merge presentation.
- `app/src/ui/merge_panel.rs`: Merge tab queue, selection and actions.
- `src/daemon/away.rs`: chronological report events from retained daemon and
  branch records, plus guarded use of the existing question options.

## Interfaces

Windows and projects and Workspaces sidebar select reports. App supplies
transport, file/image viewers, evidence and common tokens. Core Board supplies
report records; Core Review and Merge queue and checks own policy and results.

## Invariants

- Report is a workspace tab with a document icon. Live reports close locally;
  settled reports stay pinned, including during bulk close and keyboard close.
  Selecting a settled workspace opens Report by default.
- Summary, Spec, Agents, Commits and Files share the Settings capsule primitive and
  remember the selected page per workspace. Normal tab chrome stays visible.
  Shared workbench typography, semantic ink and 4/8/12px spacing apply. ENERGY 1 /
  RHYTHM 1 / MOTION 1: the selected page is the focal control; flat list/detail
  splits keep long agent output and patches readable without new visual tokens.
  Selectable rows mix destructive RED toward TEXT to keep small deletion counts
  and exited outcomes above 4.5:1 on selected, hovered and pressed surfaces.
- Spec is available in every Report, live or settled. Its single scrolling page
  stacks task specs under their task titles, owner first and then members by
  dispatch time (creation time before dispatch). Titles use `short_text::clip`
  with `Limit::Row`; selectable read-only Markdown uses the Spec tab's shared
  file-viewer style. Copy path, Reveal in Finder and Open in editor use the
  endpoint's actual file path in the main project, including settled paths,
  and the shared path-actions menu. Tasks without `spec_file` are omitted;
  an empty page says “No task spec” in muted text. Failed reads show the readable
  error under that task's title, preserving other tasks' bodies, with Retry.
  Fetch off the UI thread only when the Spec page is opened, refresh with the
  visible report, and reject results from previous workspace selections.
  Approval and dispatch stay in the not-started task's own Spec tab.
- Summary keeps step titles and one-line summaries, with held/failed work first,
  the latest review per agent, checks and at most eight Worth a look items.
  Conflicting overlaps count against that eight-item budget. Their compact rows
  group locations by peer and expose daemon tell time and resolver state; Resolve
  uses the existing overlap mutation and preserves pending/error feedback.
  Active shared parts keep the existing Cancel shared part mutation in that row.
  A ghost land-first choice sits beside it and uses the sidebar workspace name
  for the other side. It calls the same overlap mutation with the opposite base
  and remains disabled while a resolution or cancellation is pending.
  Open report from an overlap switches to Summary and scrolls to those rows, or
  to the quiet context line when the overlaps merge cleanly.
- Agents lists retained runs with profile, duration, token usage and outcome.
  Its last-screen reader uses only GET /api/terminals/:id/screen. The standard
  read-only editor supports scrolling, selection and copy without terminal input.
  Missing screens explicitly say “Not retained for this workspace”.
- Files keeps paths and their +/− counts in a left-aligned list and the selected
  file's diff in the adjacent diff view; the first path is selected initially.
  Commits adds full messages and per-commit metadata above the same split.
- The diff view (`diff_model.rs` builds rows from one file's patch, `diff_view.rs`
  renders them) shows no patch header lines. A view at least 900 px wide puts
  the base left and the workspace right under `Base · <branch>` and
  `Workspace · <name>` (`Parent · <sha>^` and `Commit · <sha>` for a commit);
  narrower views stack removed lines above added ones with old and new numbers.
  The layout follows the view's own width and keeps the top row. Unchanged code
  outside hunks folds into `N unchanged lines` rows; the last fold needs the live
  file, and folds expand only from a live file that still matches every hunk.
  Pairs within a change block that share half their words highlight the rest.
  Rows are virtualized; a selection stays in one column and copies with ⌘C.
  Binary and text-less files keep their messages; overlap conflicts keep their
  own hunk view.
  Open workspace file reuses the existing retained/live file viewer.
- The read-only report handler adds check results and merged commit identity;
  optional commit queries read only commits already listed in that report.
  Removed Git objects and missing saved screens use explicit retained-data gaps.
  No new persistence, migrations or repair logic belongs to this module.
- On entry to an unseen workspace, retain its last-seen cutoff for that visit.
  Acknowledgement does not clear “Since you last looked”; leaving the workspace
  does. Poll the events endpoint only with a visible report and reject stale
  selections. Hide an empty event list. Needs lead as rows with their options;
  then one summary line folds the changes into a part per kind (`N steps done`,
  `N commits`, the diff's `+a −b`, the latest review, check and merge state;
  the queue's log lines are not shown); then "You said" rows. Needs and
  instructions show at most eight rows plus Show all. Each part opens its latest
  event: steps and review verdicts scroll to their report record, commits/diffs
  open Changes, checks open Check, merges open Merge. Needs, tells and Open
  terminal open the agent's own terminal tab, even while the report is pinned
  for a review.
  Question options reuse the daemon's guarded adapter catalog. Keep the section
  hidden until its feed arrives. Failed reads and failed submissions remain
  visible; duplicate answers are disabled.
- Workspace-scoped views capture the visit before Report opens and retain its
  cutoff through acknowledgement and page/file navigation. Leaving the workspace
  clears that visit. Recap step targets use the compact Summary step anchors;
  review rounds referenced by the recap remain available beside the latest round.

- Poll reports only while visible and reject results for stale selections.
  Settlement is explicit; completed steps alone do not switch the workspace.
- Keep a separate report view for each viewed workspace so simultaneous panes
  cannot display another workspace's report. Create those views lazily. Retain
  the last readable file diff during refresh and expose refresh errors inline.
- Display retained review rounds and evidence from Core without deriving a
  separate verdict or readiness policy.
- Hide successful cleanup bookkeeping in the report header; retain cleanup
  warnings. Core still records cleanup and the settle command prints it.
- Show a branch line only outside Default and only for a nonempty branch other
  than main or master. Append its report diff in green/red and its file count;
  activation opens that workspace in the Changes dock. Settled reports use the
  retained report diff, including after the worktree and branch are removed.
- Reviewer rows say Review; the Recipe cell carries the agent and profile.
  Clipped name cells expose their title capped at 60 characters; status tooltips show only short_name().
- Preserve human review drafts while opening evidence in the same workspace;
  disable duplicate submits and retain drafts with inline errors on failure.
- Merge/check actions use daemon requests and expose their pending/failure
  state. The App never merges a branch or writes a verdict on its own.
- Render workspace status, agent now/needs and merge-item status from Core.
  The report header shows one state; its settlement line shows the exact local settle time.
  Missing live agent details fall back to the report's canonical status,
  never its legacy phase or raw run/review state.
- Merge rows use daemon positions and merge keys for ordering and controls.
  Auto-merge intent uses one compact GitMerge + Auto capsule: outlined when off
  with tooltip and accessible name “Merge when ready”. Armed intent has no
  number or waiting dot; the same capsule uses accent ink and selected fill,
  swapping only its icon to X on hover to cancel. Its tooltip and accessible
  name say “Cancel merge”. Cancel merge is also available from both the row and
  Report capsule menus, confirming only during a running merge check or landing.
  Failed requests show a clipped daemon reason with “click to retry” in the
  capsule tooltip; Retry repeats the failed action. Numbered queue capsules,
  Merge, Retry and menus remain unchanged. A worker check keeps its branch icon.
  The Merge tab shares the state poll, with no separate merges poll.
- Plan actions use typed needs. Approve continues at the first pending step;
  Approve and add agent takes a profile and moves only the proposal. Existing
  dialog focus, pending and inline error states apply.

## Retained-data gaps for the storage lead

The current report retains one latest run record per agent. Separate historical
runs and their per-run usage are not available. Terminal reads can return no
saved screen after cleanup. Commit identity/message/files/diffs can be read while
their Git objects exist; missing objects produce `unavailable:true`. Per-commit
agent attribution is not retained, so the UI says “Agent not retained” and shows
the independently read Git author in detail. This task adds no storage for these
gaps.
