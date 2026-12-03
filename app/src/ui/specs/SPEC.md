---
id: app-specs-and-changes
type: submodule-design
title: Specs and Changes
parent: module-app
status: active
---

## Responsibility

Own the native inspector's spec/task tree, Markdown Spec tabs and
selected workspace's changes panel. Project the daemon's graph and review
records; Core owns scanning, validation, review policy and git diffs.

## Owned files

Paths are repository-relative; this spec also owns its own document.

- `app/src/ui/specs/`: graph/task/review projection, rows, selection, read-only
  preview and changes/diff display. Modules retain their existing UI namespace.
- `app/src/plan_expansion.rs`: retained manual/automatic tree expansion.
- `app/src/ui/plan_actions.rs`, `app/src/ui/plan_review.rs`: plan documents,
  review tabs, approval and send-back actions.
- `app/docs/trees.md`: shared Projects/Specs row behavior reference.

## Interfaces

App supplies common rows/tokens, dock layout and HTTP data. Windows and
projects coordinates polling and selection; Workspaces opens selected agents
and reviewers in their existing workspace/tab. Core supplies spec bodies and
diffs through the contract, with no client-side spec scan.

## Invariants

- Keep spec parent links and direct tasks, including tasks attached directly
  to Core. Unknown module IDs remain visible as unassigned work.
- Preserve manual expansion across polls; selection may open ancestors.
- The Specs header has the Settings-style Tree | Graph capsule, defaulting to
  Tree and retained with each project's expansion state. Tree keeps its module
  hierarchy. Graph includes exactly spec tasks with inputs or dependents,
  including settled inputs, and excludes isolated tasks, manual agents and
  reviewers. Use the daemon's resolved task ids; never scan spec files.
- Graph columns use longest dependency depth, from left to right, with arrows
  from inputs to dependents. Its viewport scrolls on both axes. Empty Graph
  shows only “No specs have inputs.” Nodes use short task names, the shared
  selection outline, keyboard focus in column order and Return activation.
  Their accessible labels name the task and state. Click and Return follow
  the same leading-tab rule as Tree.
- Graph marks are muted GitMerge for verified landing, the existing accent
  breathing dot for running, an amber dot for needs-you, a muted Clock for
  unfinished inputs, and the shared red inline-error mark for blocked inputs.
  Draft nodes are dimmed. Settled alone never implies landed. Other states
  retain their existing task marks. Hover names only the state, one waiting
  input or the blocked reason, using the shared length helpers.
- Unstarted Tree tasks show their input Clock or shared error mark in the
  right-edge group immediately before the count. The Clock's capped tooltip
  is “Waiting for <name>”; the error mark shows the daemon's reason. Never
  insert input text or marks immediately after the name. Full input names
  appear only inside the opened Spec tab.
- Spec rows show only the feature name. Use the capped title for their tooltip
  and accessibility label. Clicking opens or selects a read-only Spec tab in
  the selected live or settled workspace. Highlight the row while its tab is
  active. Spec tabs show rendered Markdown and the path, with Open in editor,
  Copy path and Reveal in Finder. Editor actions share file-tab behavior;
  Finder reveals and selects the file. Tab titles use the clipped spec title.
- Spec rows show no step count; only task rows show their own count. Counts
  stay on one line in the shared right-aligned column.
- Review presentation uses the target's recorded review and reviewer task;
  it does not independently decide readiness.
- Review selects its reviewer whenever listed, including hibernated screens;
  if closed, it opens the task's workspace report with the full verdict summary.
- Workspace selection follows one leading-tab rule: never-started spec tasks
  lead with a pinned Spec tab, waiting worker plans with Plan, running tasks
  with their agent terminal, settled workspaces with Report and Default with
  Overview. Unstarted tasks without specs keep the empty workspace. Specs task
  rows share need navigation with sidebar, Home, Overview, Sessions, notifications
  and Next Needing You: waiting plans open Plan, human reviews open Report and
  replies open the source terminal. Other tasks use their normal leading tab.
  Inherited needs resolve their source tasks. Plan tabs are created on demand.
- A never-dispatched owner task without a worktree has no workspace yet. The
  sidebar, Home and the Overview's Workspaces list omit it until dispatch; a new
  empty workspace has its worktree and stays listed. Default's Overview lists
  these tasks under `To approve · N`, between Needs you and Workspaces, and
  omits the section when there are none. Drafts that can start (no unfinished
  inputs) lead in daemon order, eight at most until Show all. Drafts waiting
  for inputs fold into one `Waiting for inputs · N` line that expands below.
  Each row shows the muted agent icon (there is no branch yet), the name, and
  at the right edge a muted module · step count · `after <input>` line, with the
  shared inline-error mark for a blocked input or a failed archive. A row opens
  the task's Spec as a closable tab in Default (`draft-spec:<id>`) with the same
  Approve and dispatch header; accepted dispatch selects the new workspace's
  agent tab. Hovering a row shows Archive, which posts
  `/api/tasks/:id/spec/archive` and drops the row once it succeeds.
- Task Spec tabs read the daemon's task-spec endpoint. Draft files offer
  Approve and dispatch when inputs are finished or absent; drafts with
  unfinished inputs offer Approve. Approval that leaves inputs waiting keeps
  the pinned Spec tab selected and shows the waiting input or blocked reason
  beside the manual Dispatch action. Manual Dispatch uses the explicit dispatch
  endpoint to override the wait. Active files offer Dispatch. For unstarted tasks, the
  header stacks the task title, a muted module · profile · step-count line
  (omitting missing parts), adding a capped “after <names>” when inputs exist,
  and a primary button twice CONTROL high, filling
  the band up to 640px. The button is the first focus stop and Return activates
  it. Pending requests say Approving… or Dispatching… and disable duplicate submission.
  Rejected dispatch keeps the daemon's clipped error directly under the button.
  Copy path, Open in editor and Reveal in Finder follow in a small wrapping
  row with action-only accessible names and tooltips; the path remains visible.
  There is no dispatch footer. Accepted dispatch selects the agent tab and
  leaves the Spec tab closable and read-only. A task that starts elsewhere or
  settles also returns to the structural Spec tab's compact header, without
  proposal metadata or a dispatch button. Loading, unavailable and Retry states
  remain explicit. Structural specs never offer dispatch. Input waits reuse
  Clock and blocked inputs reuse the shared inline-error mark. The Spec body's
  Inputs section shows every input name and the daemon's input-state detail.
- Markdown stays read-only. Handle unavailable specs, Git-less projects and
  projects without commits explicitly; retain independent dock scrolling.
