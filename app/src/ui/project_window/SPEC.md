---
id: app-projects
type: submodule-design
title: Windows and projects
parent: module-app
status: active
---

## Responsibility

Own the project window, restored project list, folder opening/initialization,
daemon discovery and window chrome. Coordinate per-project state
polling and selection; workspaces own the terminal/tab content being selected.

## Owned files

Paths are repository-relative; this spec also owns its own document.

- `app/src/project_store.rs`, `app/src/folder_project.rs`: persistence,
  daemon discovery/start and folder inspection.
- `app/src/ui/project_window.rs`,
  `app/src/ui/project_window/initialization.rs`,
  `app/src/ui/project_window/server_projects.rs`, `app/src/ui/project_empty.rs`:
  project list/window, initialization dialog, following the server's open
  projects and empty window.
- `app/src/ui/project.rs`, `app/src/ui/project_actions.rs`:
  polling/selection and project actions.
- `app/src/ui/home.rs`, `app/src/ui/home/`: Home overview, project digests,
  cross-project attention navigation and Scratch entry point.
- `app/src/ui/switcher.rs`: Go to Workspace (⌘P), the popup over every
  project's workspaces, settled ones included.
- `app/src/app_lifecycle.rs`, `app/src/server_lease.rs`,
  `app/src/ui/daemon_update.rs`: quit/resume preferences, machine lease and
  update/reconnect presentation.
- `app/src/ui/window_chrome.rs`, `app/src/ui/window_chrome/`, `app/src/ui/title_bar.rs`,
  `app/src/ui/status_bar.rs`: shared/project window surfaces and dock controls.
- `app/docs/projects.md`: project behavior reference.
- `app/docs/fixtures/server-stopped-popup/`: stopped popup and recovered
  Connected fixture captures.
- `app/docs/fixtures/server-busy-mark/`: running start and update popup captures.

## Interfaces

App provides transport, root layout/state, menu actions and common tree rows.
Workspaces sidebar supplies owner/guest grouping and workspace commands;
Terminals supplies tabs and terminal content. Sessions
opens selected workspaces; Notifications routes clicks through project selection.
Settings follows the selected project's shared context.

## Invariants

- Persist the project list at `$TREADLE_HOME/app/projects.json` when
  `TREADLE_HOME` is set. Otherwise keep
  `$HOME/Library/Application Support/Treadle/projects.json`. Home visit records
  (`home-seen.json`) and the first-launch permission marker
  (`permission-setup-v1`) live beside that list in either case. An explicit
  Treadle home never reads, writes or migrates the Application Support list or
  its sibling app state.
- Resolve Git projects to their main worktree and reuse or start a detached
  daemon without starting a fresh orchestrator.
- Closing a project detaches the view; it does not stop its agents.
- The sidebar follows the local server's open projects from its lease pushes,
  never a poll. Missing listed projects are added unselected and saved. Rows
  only ever join: a repo that leaves the list keeps its row. A project closed
  here while the server lists it stays out until the server stops listing it.
- One machine server state (Connected, Reconnecting, Stopped) comes from the
  lease and a pid check of `run/server.json`; the folder badge, status bar,
  Settings and ⋯ menu read only it. The top-right state replaces its dot with
  the existing TriangleAlert while Stopped (RED) or Reconnecting (AMBER), with
  a state-only label (MUTED for Stopped, AMBER for Reconnecting). Clicking
  either opens a small anchored popup:
  verified stop time and reason use the status bar's facts, for example
  `Stopped 22:02 · app quit`; reconnecting details stay in the popup too.
  Its Start server button dispatches the existing action, which runs
  `ensure_machine()` and reattaches every open project. While starting it shows
  progress and disables duplicate activation. Failure restores the button and
  shows a RED warning icon beside it, with the failure message on hover and
  no error text beneath it. The shared Popover handles keyboard activation,
  Escape, outside dismissal and focus restoration. Connected keeps its green
  dot and static label, with no click behavior. The status bar's Start server,
  ⋯ menu item, Settings and command remain available.
- While `ServerStatus.starting` holds, the top-right control replaces its
  triangle or dot with the kit Spinner and `Starting server…`. It stays
  clickable; its popup retains the current connection facts and disabled
  `Starting server…` button. Manual starts from every surface and the single
  automatic start share this flag. Launch still runs `ensure_machine()` before
  GPUI creates a window, so that initial spawn has no visible progress mark.
- An update is in progress when `ServerUpdate::pending()` holds except in
  `failed`, or while the existing restart is running. A failed observation
  always ends the busy mark. This presentation adds no connection state.
  In progress, `Updating server…` with the same Spinner overrides both
  Connected and Reconnecting, including while the old server detaches.
  Clicking opens the same popup with the phase line from `Notice::status()`
  and Details, which closes the popup and opens the existing update dialog.
  The popup has no Update or Later action. The banner retains those actions
  and Details, with Update disabled throughout a pending handoff; the status
  bar retains the same phase line. Completion restores the ordinary connection
  mark. Failed updates retain their attention banner and Details without
  adding a top-right mark; failed starts retain the popup's red error mark.
- The single automatic start runs only from a verified Stopped state, at most
  every ten minutes. A running app recovers from a recorded `app quit` too:
  the quit came from another app copy. Staying Stopped does not retry. An app
  that is itself quitting releases its leases and never requests an automatic
  start, including one that was already pending when its lease was released.
- Start server waits up to 15 s for a live predecessor whose marker pid matches
  its recorded exit and which still holds the machine lock; other start
  failures fail fast.
- Retain project/workspace/tab selection best effort. Ignore stale async
  results after a project is removed or an initialization request changes.
- Sidebar grouping projects daemon records; it does not rewrite guest tasks
  or infer settlement from completed steps.
- Home precedes the projects in the sidebar and is selected when there is no
  project selection. Its All projects / project capsule reuses the Settings
  control geometry, system type and existing theme tokens. Project cards use
  flat bordered PANEL surfaces, SPACE_3 padding and whole-card hover/focus;
  paths use secondary text and elide or wrap within the card. This keeps project
  identity above the digest without introducing palette, shadow or motion.
- Home reads the existing project state polls. Counts use daemon statuses;
  completed steps alone never imply merge readiness. Each digest has at most
  four single-line categories: merged, failed, held and newly needs you.
  Needs you retains seen but unresolved requests, deduplicates inherited
  attention, orders by oldest need across projects and opens its source tab.
  Home never sends workspace seen acknowledgements. ENERGY 1 / RHYTHM 1 /
  MOTION 1 preserve the workbench's quiet status hierarchy.
- Focused Home shows the project's digest, active workspace icons/statuses,
  report links and Needs you, with Open project restoring its ordinary view.
  Each project path has a persisted visit time and observed attention/outcome
  identities in `home-seen.json` beside `projects.json`. Foreground project
  viewing updates that baseline. Focused Home freezes its previous baseline
  until navigation away, so its digest remains readable while polls continue.
  All projects does not mark every project viewed, and no daemon attention
  identity is acknowledged by this app-local visit record.
  Settled workspaces remain available in the normal project's Settled group;
  they do not push current Needs you items below an archive on Home.
- All projects ends with Scratch, including with no folders open. New terminal
  creates or reuses `$TREADLE_HOME/scratch` when `TREADLE_HOME` is set,
  otherwise `$HOME/.treadle/scratch`, through the ordinary plain-folder
  attachment and starts a root shell. The automatically registered Scratch
  entry uses that same resolved path; registration alone does not create it.
  New agent opens the same folder and an installed-agent choice before
  dispatch. Opening disables duplicate actions;
  errors remain inline. Existing Buttons, Dialog, focus, spacing and status
  roles apply; the actions have no new visual tokens or motion.
