---
id: app-workspaces
type: submodule-design
title: Workspaces sidebar
parent: module-app
paths: ["app/src/workspaces.rs", "app/src/workspaces/settle_merged.rs", "app/src/agent_stops.rs", "app/src/workspace_tabs.rs", "app/src/workspace_form.rs", "app/src/ui/sidebar.rs", "app/src/ui/commands.rs", "app/src/ui/workspace_ui.rs", "app/src/ui/empty_workspace.rs", "app/src/ui/default_overview.rs", "app/src/ui/glance.rs"]
status: active
---

## Responsibility

Own the workspace sidebar, workspace/agent rows, tab memory, creation form and
workspace actions. Project daemon records into owner/guest groups and route
selection to the terminal or report surfaces.

## Owned files

Paths are repository-relative; this spec also owns its own document.

- `app/src/workspaces.rs`, `app/src/agent_stops.rs`: grouping, status badges
  and optimistic stopped-agent reconciliation.
- `app/src/workspaces/settle_merged.rs`: Settle merged's plan, prompt and
  one-at-a-time run, shared by the project menus and Monitor.
- `app/src/workspace_tabs.rs`: remembered workspace/agent/shell selection.
- `app/src/workspace_form.rs`: Request/Empty creation form and branch names.
- `app/src/ui/sidebar.rs`: workspace and agent rows, activity and tooltips.
- `app/src/ui/skeleton.rs`: loading views (skeleton rows, bars and the pane
  spinner) shown while a board has not come from the server.
- `app/src/ui/commands.rs`, `app/src/ui/workspace_ui.rs`,
  `app/src/ui/empty_workspace.rs`: workspace actions, selection, confirmations
  and empty workspace presentation.
- `app/src/ui/default_overview.rs`: Default's pinned Overview tab.
- `app/src/ui/glance.rs`: the agent hover card on agent rows, agent tabs and
  Overview rows, and its on-hover glance fetch.

## Interfaces

Windows and projects supplies project/state selection; App supplies transport,
menus and common rows. Terminals displays selected sessions. Workspace report
and Merge tab displays settled work and review. Specs and Changes selects
agents through the same workspace/tab path. Core owns lifecycle and records.

Overlap context keeps the existing row geometry, system typography and semantic
ink (ENERGY 1 / RHYTHM 1 / MOTION 1). Only non-ignored real conflicts show the
14px amber TriangleAlert in the trailing status area, following the Status marks
table and its render guard. No overlap text appears on rows. Its tooltip gives
the peer/location, additional files, verified notice time and “Fixed at merge”.
The icon's menu offers exactly Open report, Resolve when the peer lands (Resolve
after landing), and Ignore per peer. Workspace right-click menus have no overlap
items. Open report scrolls to Overlaps, which also retains clean/unverified and
ignored evidence and pending choices. Resolve and Ignore use the daemon's
persisted journal actions; neither automatically pauses work.

## Invariants

- Keep `app-workspaces` stable so existing task parents resolve. Group guests
  under their recorded owner without rewriting tasks or inferring settlement.
- Remember tabs independently per workspace. Agent tabs precede extra shells;
  closing an agent retains its record, session and report history.
- Only explicit settlement replaces terminals with a report. Manual workspace
  creation starts a shell owner; adding an agent without a prompt is manual.
- Pending plans use the ListChecks mark and open a dedicated `Plan` tab. The
  proposal is a page, with its daemon documents, steps, owns/shares, enabled
  runner picker and per-peer shared-file lead pickers. The default lead is the
  workspace already in progress; approval persists ownership and guard policies.
  Approve closes the tab and continues the pending steps; Send back requires a note.
- The Plan header and Settings → Workspaces edit project `requests.approve_plan`.
  Settings names enabled profile overrides. The creation form exposes Project
  default, Always and Never. Disabling approval leaves already pending plans open.
- Confirm closing starting/working/waiting/stuck agents; other statuses close
  immediately. Keep pending/failure feedback visible and reconcile later polls.
- Agent rows, agent tabs and Overview rows open the agent hover card after the
  pointer rests 400 ms, and leaving closes it. The card asks
  `GET /api/tasks/<id>/glance` only while open (on open, then every 5 s) and
  shows the last glance it had until the next arrives; the board poll never
  carries the words.
- Agent tabs read `<agent> · <chat title>` once the agent titles its chat, and
  title changes never reorder tabs. Workspace rows, in the sidebar and on the
  Overview, keep their names, except Default and `workspace new` (manual)
  workspaces, whose rows take the chat title their agent sets; the row's
  accessible name leads with that title and keeps the workspace name.
