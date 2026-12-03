---
id: app-settings
type: submodule-design
title: Settings
parent: module-app
status: active
---

## Responsibility

Own live settings, validation and the Profiles, Review, Monitor,
Workspaces, Settled tasks, Safety, Notifications, Delivery, Permissions, Agent skills,
Terminal, Projects and Remote access pages. Present the shared skills
installer's status/actions. Core owns configuration and launch policy.

Workspaces exposes “Approve coding plans before work starts” using the scoped
`requests.approve_plan` setting, with enabled profile overrides named below it.
The Plan header edits the same project setting. Changes apply to new work;
pending plans still require a decision. The creation form offers Project default,
Always and Never using the workspace API's existing `approve_plan` override.

## Owned files

Paths are repository-relative; this spec also owns its own document.

- `app/src/settings/`: Settings pages, models, loading, saving and tests.
- `app/src/settings.rs`: Settings state, loading, saving, live apply and project switches.
- `app/src/remote.rs`: private-socket Remote v1 settings, pairing, device and action-log bindings.
- `app/src/remote/`: disposable Remote v1 contract fixtures for native settings verification.
- `app/src/settings/model.rs`: app config, draft types, scope selection and profile sources.
- `app/src/settings/profile_editor.rs`: profile editor state, validation and rendering.
- `app/src/settings/rows.rs`: shared rows, labels, controls, sections and errors.
- `app/src/settings/pages/mod.rs`: page tables, headers, navigation and search glue.
- `app/src/settings/pages/render.rs`: shared window and page composition.
- `app/src/settings/pages/profiles.rs`: catalogs, profile rows, native details and profile actions.
- `app/src/settings/pages/review.rs`: review controls and reviewer selection.
- `app/src/settings/pages/monitor.rs`: agent limits, hibernation and timer controls.
- `app/src/settings/pages/workspaces.rs`: workspace folders and setup controls/actions.
- `app/src/settings/pages/safety.rs`: approval policy controls.
- `app/src/settings/pages/notifications.rs`: task notification controls.
- `app/src/settings/pages/delivery.rs`: desktop notification delivery and test action.
- `app/src/settings/pages/permissions.rs`: computer-use grant controls.
- `app/src/settings/pages/skills.rs`: skill status, installation and removal.
- `app/src/settings/pages/projects.rs`: existing daemon details and config-file controls.
- `app/src/settings/pages/tests.rs`: page tables, navigation, layout and copy checks.
- `app/src/settings/loading.rs`: independent, bounded settings reads.
- `app/src/settings/loading/tests.rs` and `loading/tests/pages.rs`: loading fixtures
  and integration tests.
- `app/src/settings/loading/tests/scopes.rs`: scope navigation, picker thresholds,
  stable profile anchors and global/project write isolation.
- `app/src/settings/live.rs`: serialized writes, confirmed state and rollback.
- `app/src/settings/live_tests.rs`: scoped removal, inheritance and file-order tests against a real daemon.
- `app/src/settings/search.rs`: searchable rows and ranked word/fuzzy matching.
- `app/src/settings/settled.rs`: complete project history, report facts, filtering
  and report-opening targets.
- `app/src/settings/terminal.rs`: global terminal rows, palette, validation and resets.
- `app/src/settings/number.rs`: bounded stepper fields and digit normalization.
- `app/src/settings/recovery.rs`: config banners, backed-up recovery and file watching.
- `app/src/picker.rs`: shared compact Select and searchable Combobox controls.
- `app/src/picker/scope.rs`: scope buttons and project picker with a shared popup,
  optional search, keyboard navigation and selection.
- `app/src/permissions.rs`, `app/src/permissions/`: permission setup and
  native grant observations.

## Interfaces

App's `workbench.rs` owns the single Settings window and selected-project
context. HTTP API provides config/profiles/models/skills routes. The existing
state/report routes supply settled history without a new API.
Settings dispatches a project-qualified reveal action to the main window, whose
task-selection path reveals history hidden by the sidebar's limit. Notifications
provides permission/test delivery. Windows and projects supplies folder
selection and connection context; Sessions consumes monitor configuration.

## Invariants

- Remote access is app-only, beside Projects in General. Search for remote,
  iPhone, Tailscale or HTTPS finds it from either scope. Management requests
  use only the private machine socket, without a project header. The daemon
  owns enabled, listener and verification state; writes stay pending and retain
  confirmed values on failure. Show the observed HTTPS origin and copy only
  the origin. While the page is visible with remote access
  on and a Tailscale address known, create an in-memory pairing QR automatically.
  Check the daemon's HTTPS connection first if verification is missing or older
  than five minutes, with Checking connection… while pending. There is no Verify
  button or initial Pair click. A failed check shows its error in the pairing
  pane with Try again, which repeats the check and creates a QR on success.
  Off and disconnected states explain what to turn on and show no QR.
- Pairing shows an in-memory QR, countdown and Cancel. An expired, unsubmitted
  QR is replaced automatically while the page stays visible; cancel the old
  pairing before replacing it and keep at most one live QR. Hide, navigation,
  disabling remote access and phone submission stop renewal. A submitted
  phone replaces the QR with "iPhone '<name>' connected", Remove and Pair
  another iPhone. There is no confirmation code or approval action. The
  connected state survives the QR deadline. Remove revokes that device and
  creates a new QR only after the daemon confirms revocation; failure keeps
  the connected state. Pair another iPhone creates a fresh QR and keeps
  existing devices paired. Expiry, cancel, Escape, page navigation and window
  release discard an unsubmitted QR and cancel its daemon pairing, including
  a late create response. Closing a connected pane does not revoke its device.
  Devices show scope, added/seen times and an armed Revoke, retaining
  confirmed values on failure. Recent actions keep a bounded 100-record tail
  of action/result/time/device/project/task metadata. Failed list reads keep
  the last verified records and read time with Retry; no terminal content or
  credentials are rendered. Local terminal typing uses the existing socket
  input path for daemon takeover; passive Mac fits wait while phone control
  is observed, and resume only after the daemon releases it.

- Apply each accepted edit with one serialized scoped PATCH; preserve hidden config
  fields. Text/numbers commit on Enter or blur. Numbers clamp to bounds,
  model whitespace is removed and profile names trim automatically; failed
  writes roll back the row and later writes rebase on confirmed values.
- Settings opens in the active project's scope. A full-width All projects/project
  segmented control follows search. One project shows a name without a chevron;
  two through five use Select, above five use Combobox. With no open projects,
  only All projects remains. Choosing a project does not move the main workspace.
  Both segments center their labels on the same line; the project menu aligns
  with the project half. Selected, hover, pressed and focus states use the whole
  24px half at a 2px inset and 4px radius. The project menu adds no inner trigger
  fill or border. Keyboard focus is visible on both scope controls.
- One grouped page tree contains GENERAL (Projects, Notifications, Delivery,
  Terminal, Permissions, Agent skills), AGENTS (Profiles, Review, Monitor,
  Safety), and WORKSPACES (Workspaces, Merge, Settled tasks). There is no APP
  group. Projects uses a folder icon and is an app-wide destination for the
  machine server, open tenant folders, global config and lifecycle preferences.
- Profiles, Review, Monitor, Safety, Notifications, Workspaces and Merge are overridable:
  All projects edits only the global layer, project scope only the project layer.
  Projects, Permissions, Agent skills, Delivery and Terminal are app only and hidden from
  project navigation. All projects groups them with Notifications under GENERAL.
  Project scope lists only Profiles, Review, Monitor, Safety, Notifications,
  Workspaces, Merge and Settled tasks. Search still finds app-only
  settings from project scope; opening a hit switches to All projects and keeps
  the page, section and row anchor. Settled tasks is project only and hidden in
  All projects, including search. Switching from it to All projects opens Profiles.
  Scope changes keep the current common page and scroll position. Breadcrumbs name
  the scope; Edit config.json opens that scope's file even on app-only pages.
- Projects reads machine info and tenant summaries off the UI thread every
  second. One machine row shows the shared connection state (Connected,
  Reconnecting… or Server stopped, the same state as the sidebar badge, status
  bar and ⋯ menu), pid, build, socket and uptime; different builds show Old
  build. While Stopped its button is Start server, which starts the machine
  server and reattaches every open project. While Connected it is Restart, which
  disables unless a successful read verifies zero busy agents across every
  tenant; the existing update restart path rechecks activity before stop.
  Reconnecting disables Restart.
  Tenant rows follow app order, render server-owned Open/N working/Needs you
  state and retain complete paths in accessibility labels. Config, Reveal and
  Close icons have labels and tooltips. Close prompts only for busy tenants and
  delegates to the main window's existing snapshot/hibernate close action.
  Open folder uses the existing picker. Global config opens the configured
  global path, independent of the selected tenant. Lifecycle preferences remain
  under When Treadle quits. Daemon, server, connection, url, socket, lease and
  project searches all reach Projects in All projects.
- The existing lifecycle numeric row is “Server idle timeout”: stop the server
  after the app is gone and nothing is running for the chosen seconds. The
  default is 600 seconds (10 minutes), with the existing 0–3600 range and
  `grace_seconds` storage. Saved values, including 60 seconds, are unchanged.
  Work or a user need in any tenant holds the server and restarts its idle
  countdown. Normal Quit still stops it. Successful saves update the heartbeat's
  cached grace immediately; it does not reread preferences on every beat.
- Profiles has one page id and reuses the global/native catalog in All projects
  and the effective project catalog in project scope.
- Rows use the raw selected layer to decide whether Reset is available, including
  explicit values equal to the default or inherited value. Project rows with a
  stored key show a compact `● Overridden here` tag beside the title. Inherited
  rows show their effective value without a tag or Reset.
- Reset removes only the row's key from the selected scope's file. Project Reset
  restores the All projects value; All projects Reset restores the built-in
  default. The scoped PATCH preserves untouched keys, formatting and order.
  Editing an inherited row stores an explicit project key, even for the same value.
- All projects shows only its own values, without override notes or project links.
- Notifications contains only the waiting, stuck and done event switches in both
  scopes. Desktop delivery and its test action remain on the app-only Delivery page.
- Workspaces owns the project-relative worktree folder, setup command and
  positive setup timeout in seconds. The default folder is `.treadle/worktrees`.
  Folder, setup, run and timeout edits write only the selected project's file.
  There is no workspace default editor in All projects.
- Workspaces > Storage includes Storage limit in MB (`archive.limit_mb`,
  default 1024, positive integer). Use the existing numeric input, Enter/blur
  saving, scoped reset, pending state and inline errors. It writes only the
  selected project's limit. Hourly background maintenance removes the oldest
  settled files first and vacuums the archive; records remain in history and
  reports show “Files removed by the archive limit”. Schema v1 keeps the
  unused summary column and derives list rows from records. Bad records are
  skipped, logged once per archive change, and counted by `archive_bad_rows`
  on the existing Settled history row beside its inline red ErrorMark.
- Settled tasks follows Workspaces and lists every settled task for the selected
  project, newest first, with missing times last and stable ties. Each 36px row
  shows title/id, relative settle time without a tooltip (the Report shows the exact time), merge state,
  branch, step progress and additions/deletions. Fetch retained facts once per
  workspace through existing reports off the UI thread; reject stale project
  results and retain the task list with Retry if report details fail.
- History search is separate from Settings search. Every query word must prefix
  a word in title, id, branch or module, ignoring case. Show N of M, a no-match
  state, and all tasks after clear. Settings search indexes only the page via
  settled/history/archive. Click and Enter reveal its report in the correct
  project's main window and bring it forward, including sidebar-hidden tasks.
- Search filters rows, section children and page roots in the current scope;
  the best match selects its page and scrolls to the first matching row. Row anchor
  keys are `{page:?}/{id}` and page ids do not change with scope.
- Headers have no intro sentence. Help explains only a non-obvious consequence,
  timing, limit, format or recovery action. Keep configuration keys in search
  aliases rather than visible titles or descriptions, including file-only matches.
- Native profile content remains read-only. Removing a selected reviewer
  chooses an enabled review-named profile, then Claude, then the first enabled
  profile. With no enabled profile, Review turns off with a note.
- Malformed config retains last-good values and shows one banner with restore
  and open-file actions. Restore backs up original broken bytes.
  Unknown top-level keys are config errors; untouched formatting/order survives UI patches.
- Profiles open as breadcrumb sub-pages, with live fields and individual reset
  controls. Native profile content and its source path remain read-only.
- Review offers "Close reviewers after their verdict", off by default and
  applied immediately as `review.close_after_verdict`.
- Review offers "Hibernate the worker after its review passes", on by default
  and applied immediately as `review.hibernate_on_pass`, with per-row reset.
- Skills install/uninstall acts immediately.
  Opening Settings only reads installation state.
- Keep errors inline, reject stale project responses and perform I/O outside
  the UI thread. Window reuse and shared style tokens belong to App.
- Each load request has a ten-second deadline. Apply successful responses
  independently; Retry fetches failed resources without replacing the loaded draft.
- Opening Settings starts its reads directly, independently of the main window's
  connection notifications. Switching projects clears failed-resource state.
