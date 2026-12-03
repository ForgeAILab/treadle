# Inline errors

Task t788. This lists every place in the Mac app that shows an error inline,
what shows it today, and where its ⚠ goes. The user approved it on 2026-11-08;
their answers and the lead's calls are under [Decisions](#decisions-2026-11-08).

## The shared mark

- **⚠**: `TriangleAlert`, `RED`, size `ICON`. It sits right after the name of
  what failed: a row's name, a section heading, a field's label, or the button
  whose action failed.
- **Tooltip**: the error text. The mark joins its non-empty lines with " · ",
  then clips the result with `short_text::clip` at `Limit::Notification` (120
  characters). `short_text::clip` itself doesn't change for its other callers.
- **Accessible name**: `Error: <text>`. Keyboard focusable, and the tooltip
  shows on focus as well as hover. Where today's error is announced to screen
  readers (`Role::Alert`), the ⚠ is announced the same way when it appears.
- **↻**: `RotateCw` icon button, only where a Retry exists today. It runs the
  same action as today's Retry. Its tooltip and accessible name are today's
  Retry label. The text Retry button goes away.
- **No error text** below rows, headings, fields or buttons.
- **Kept as they are**: a field's red border (`error_frame`, `field_paint`) shows
  the field is invalid. `validated_input`'s accessible name stays
  `"<label>: <error>"`.
- **Lives in** `app/src/ui/kit/` (new `error_mark.rs`, exported from
  `kit/mod.rs`). Every place below uses it.

Line numbers are from `7d26f0b2`.

## Sidebar and Home

| # | File | Surface | Trigger | Today | Planned |
|---|---|---|---|---|---|
| S1 | `ui/home/local.rs:76` | Sidebar, Home row | Home project's attach failed: `Entry.error`, set at `ui/project_window.rs:762–770` | Red note under the Home tree | ⚠ after **Home** in its tree row. See [Home's note](#homes-note) for the cause |
| S2 | `ui/home/local.rs:107` | Home page, Workspaces section | Same `Entry.error` as S1 | Red note under the workspace rows | ⚠ after the **Workspaces** heading |
| S3 | `ui/home.rs:216` | Home page, project card | That project's attach error, or its poll error (`Project.error`) | Red note at the bottom of the card | ⚠ after the card's project-name heading. The muted "Activity unavailable…" line stays |
| S4 | `ui/home.rs:125` | Home page | Saving `home-seen.json` failed (`home/visits.rs:78`) | Red note under the scope buttons | ⚠ after the **Home** page title |
| S5 | `ui/project_window.rs:1160` | Sidebar, project row | That project's attach failed (`Entry.error`) | Red detail text under the project's tree | ⚠ after the project's name in its tree row (`project_tree`) |
| S6 | `ui/project_window.rs:1223` | Sidebar, top | Opening a project failed ("That project is already open.", or resolving the folder failed), New workspace or the daemon log with no project open, or saving preferences failed (`Attach.error`) | Red text under the sidebar header | ⚠ after the sidebar's **Projects** header title |
| S7 | `ui/sidebar.rs:312` *(outside Scope, approved)* | Project sidebar, bottom | Project poll error, often "Reconnecting… <message>" (`Project.error`) | Muted text at the bottom of the panel | ⚠ after the project's name in its tree row. If S5 already shows a ⚠ there, it shows one ⚠ with S5's text |

### Home's note

Step 2 traced S1 and S2. `Entry.error` has one writer: `Attach::attached`
(`ui/project_window.rs:770`), when opening or restarting Home's daemon fails
(`project_store::open`, `restart_updated` or `restart_idle`). Those paths never
run git for Home: `project_store::resolve` returns before any git call when the
path is Home's folder (`project_store.rs:163`). A daemon started on a new,
non-git Home folder also starts cleanly and logs no worktree error (tested
2026-11-08 with an isolated `HOME`). So the note doesn't come from Home's folder
not being a git repository. It's a real attach or restart failure, such as
"Daemon did not become ready within 10 seconds: …" or "The replacement daemon's
build differs from this app". It shows as the ⚠ after **Home**, and no daemon
code changes.

## Workspace panes

| # | File | Surface | Trigger | Today | Planned |
|---|---|---|---|---|---|
| W1 | `ui/terminal_panel.rs:422` | Terminal pane, overlay | Project command failed (`Project.command_error`: run controls, palette commands, plan actions, "Wait for the project to connect.") | Red bar over the terminal with an × Dismiss button | ⚠ after the workspace name in the title bar breadcrumb (`ui/title_bar.rs`, approved). Hovering shows the error, and it clears when the next command starts. The red bar over the terminal and its × go away (Q1) |
| W2 | `ui/workspace_ui.rs:1035` | Report pane | Same `Project.command_error` as W1 | Red text above the report | Same ⚠ as W1. The red text above the report goes away |
| W3 | `ui/diff_tab.rs:139` | Diff tab | Loading the patch failed, or "Reconnecting…" | Muted line under the header | ⚠ after the file path in the tab header |
| W4 | `file_viewer.rs:360` | File tab | "Open in editor" failed (`file_viewer.rs:269`) | Red line under the header | ⚠ after the **Open in editor** button |
| W5 | `image_viewer.rs:342` *(outside Scope, approved)* | Image tab | Loading the image failed | The error replaces "Loading image…" in muted text, then the file path | ⚠ after the file path. The body shows the path only |
| W6 | `ui/files_panel.rs:582` | Files panel | Listing a folder or filtering failed | Red line under the search row | ⚠ before the **Refresh files** button, which already does the retry. No ↻, so no second refresh control |
| W7 | `ui/specs/changes_panel.rs:78` *(outside Scope, approved)* | Changes panel | Refreshing the diff failed (`diff_error`) | Muted line above the file list | ⚠ after the **Changes** header title |
| W8 | `ui/memory_panel.rs:223` | Memory panel | Loading notes failed | Red line under the search row | ⚠ after the search field, before **Add note** |

## Specs

| # | File | Surface | Trigger | Today | Planned |
|---|---|---|---|---|---|
| P1 | `ui/specs/spec_preview.rs:468` | Spec tab body | Loading the spec failed | Red text, then a **Retry** button ("Retry loading spec") | ⚠ + ↻ "Retry loading spec" after the spec title in the tab header |
| P2 | `ui/specs/spec_preview.rs:382` | Spec tab, dispatch header | Dispatching the spec failed (`dispatch_error`) | Red text under the dispatch button | ⚠ after **Dispatch** / **Approve and dispatch** |

## Report

| # | File | Surface | Trigger | Today | Planned |
|---|---|---|---|---|---|
| R1 | `workspace_report/spec_page.rs:147` | Report › Spec, whole page | Loading the task's specs failed | Red text, then a **Retry** button ("Retry loading specs") | ⚠ + ↻ "Retry loading specs" after the **Spec** label in the report's page control |
| R2 | `workspace_report/spec_page.rs:229` | Report › Spec, one spec | That spec's document failed to load | Red text under its title | ⚠ after that spec's title. The page's ↻ from R1 shows after the Spec label too, as today's Retry does |
| R3 | `workspace_report/overlap_tab.rs:437` | Overlap tab | `ReportView.error`, the same field as R8: loading the report failed, or cancelling a shared part failed | Red prose under the heading | ⚠ after the overlap heading |
| R4 | `workspace_report/overlap_tab.rs:545` | Overlap tab, one peer | Tell, resolve or ignore failed for that peer (`overlap_actions.errors`) | Red prose under "Told …" | ⚠ after the peer's action buttons (**Resolve** / **Ignore**) |
| R5 | `workspace_report/overlaps.rs:471` | Report summary, overlaps block | An overlap action failed for that peer | Red prose under the peer's files line | ⚠ after the peer's name button |
| R6 | `workspace_report/copy_back.rs:201` | Folder copy-back form | Copying back failed | Red text above the buttons | ⚠ after **Copy files to main folder** / **Copy selected files and settle** |
| R7 | `workspace_report/human_review.rs:231` | Human review form | Sending the review failed, or a validation error | Red text under the note | ⚠ after **Request changes** |
| R8 | `workspace_report.rs:1315` *(outside Scope, approved)* | Report, top | Loading the report failed (`ReportView.error`) | Muted text under the page control | ⚠ after the current page's label in the page control |
| R9 | `workspace_report/changes.rs:672, 707, 864, 905` *(outside Scope, approved)* | Report › Commits and Files | Loading commits, a commit's files or a file's patch failed | Prose in place of the list or patch | ⚠ after the list's or detail's title (the commit subject, or the file path) |
| R10 | `workspace_report/away.rs:523` *(outside Scope, approved)* | Report › Summary, "While you were away" | Loading recent changes, or sending an answer or reply, failed | Prose under the section heading | Load error: ⚠ after the section heading. Send error: ⚠ after the **Send** button that failed |
| R11 | `workspace_report/agents.rs:293` *(outside Scope, approved)* | Report › Agents, last screen | Loading an agent's last screen failed | Muted text under "Last screen · read-only" | ⚠ after "Last screen · read-only" |

## Sessions

| # | File | Surface | Trigger | Today | Planned |
|---|---|---|---|---|---|
| M1 | `monitor.rs:1187` | Sessions (one project) | Polling sessions failed, often "Reconnecting… …" (`daemon::poll_error`) | Muted text under the filters | ⚠ after the **Sessions** title |
| M2 | `monitor.rs:1188` | Sessions (one project) | Settle, a row action or a bulk action failed. Bulk failures are "<task>: <error>" lines | Red text under the filters | ⚠ after the **Sessions** title. With M1 it's one ⚠ with both texts. The mark joins a bulk failure's lines with " · " before clipping (Q2) |
| M3 | `monitor/projects.rs:229` | Sessions (all projects) | Any project's poll or command error, as "<project>: <error>" | One red line per failing project | ⚠ after the **Sessions** title. Its tooltip names the first failing project. Rows aren't grouped by project, so a project has no heading to anchor a ⚠ to |

## Dialogs and sheets

| # | File | Surface | Trigger | Today | Planned |
|---|---|---|---|---|---|
| D1 | `workspace_form.rs:545` | New workspace form | Three failures in one `error` field: empty name ("Enter a workspace name"); invalid branch (`task_name::validate`); request mode with no request or no agent; plus the server's create failure (`failed`) | Red text above Cancel / Create | Empty name: ⚠ after the **Workspace name** label. Invalid branch: ⚠ after the location label. Missing request or agent: ⚠ after **Start**. Create failure: ⚠ after **Create** / **Start** |
| D2 | `ui/plan_actions.rs:291` | Plan note / rename step dialog | Empty note, or the request failed | Red text under the input | ⚠ after **Send back** / **Rename** |
| D3 | `ui/tab_menu.rs:939` | Rename shell dialog | The rename failed | Red text under the input | ⚠ after **Rename** |
| D4 | `ui/memory_panel.rs:613` | Memory note sheet | Save, retire, promote or create request failed, or title/body validation | Red text under the note | ⚠ after the button whose action failed (**Save**, **Retire**, **Promote**, **Create request**). Validation: after **Save** |
| D5 | `ui/plan_review.rs:523` | Plan review, plan document | A plan document failed to load (`doc.error`) | Red text under the document | ⚠ after the **Plan** heading |
| D6 | `ui/plan_review.rs:797` | Plan review, action bar | Approve, request changes or decline failed | Red text with `Role::Alert` above the buttons | ⚠ after the button whose action failed. It's announced as an alert when it appears, as today's text is (Q3) |
| D7 | `ui/project_window/initialization.rs:255` | Initialize git dialog | `git init` or the first commit failed. The error is git's multi-line output | Red text, scrolling up to 160 px | ⚠ after **Initialize git**, then a small copy icon button that copies git's full output. Its tooltip and accessible name are "Copy error" (Q4) |
| D8 | `permissions.rs:556` | Set up computer use dialog | Requesting a grant, opening System Settings or reopening Treadle failed | Red text under the grant rows | ⚠ after the button that failed in that grant's row (**Allow…**, **Open System Settings** or **Reopen Treadle**) |

## Settings

Settings rows show errors through `settings/rows.rs`: `error_slot` (`:117`) puts
red text under the row, and `setting_row_labelled` (`:194`) adds one for every
row with a write error. Planned: the ⚠ goes in the row's label line through
`title_extra`, which already holds the reset ↶ and "Overridden here". It sits
right after the label, before those two. `error_slot` stays only if a caller
below still needs it, and it renders the ⚠ there instead of text.

| # | File | Surface | Trigger | Today | Planned |
|---|---|---|---|---|---|
| G1 | `settings/rows.rs:219` | Any setting row | Writing that row's setting failed (`row_error`) | Red text under the row | ⚠ after the row's label |
| G2 | `settings/profile_editor.rs:268` | Profile editor field | That field's validation (`error-<label>`) | Red text under the field, red border | ⚠ after the field's label. The red border stays |
| G3 | `settings/profile_editor.rs:727` | Profile editor, Model | Listing models failed (`models_error`) | Muted text under Model | ⚠ after the **Model** label |
| G4 | `settings/pages/monitor.rs:18, 51` | Monitor page | None: both slots always get `None` | Nothing | Remove the two dead `error_slot` calls. Write errors already show through G1 |
| G5 | `settings/pages/review.rs:78` | Review page, review profile row | Review settings are invalid (`review_error`) | Red text under the row | ⚠ after the row's label |
| G6 | `settings/pages/merge.rs:276` | Merge page, one check | That check's paths or command failed to save or validate | Red text under the check's fields, red borders | ⚠ after the check's **Command** label. The red borders stay |
| G7 | `settings/pages/merge.rs:308` | Merge page, checks list | Saving the checks failed (`merge-checks`) | Red text under the list | ⚠ after the **CHECK COMMANDS** heading |
| G8 | `settings/pages/projects.rs:811` | Projects page | A project action failed (`project-actions`) | Red text under the project rows | ⚠ after the **OPEN PROJECTS** heading |
| G9 | `settings/pages/projects.rs:840` | Projects page, crash grace | Writing the grace period failed (`lease-grace`) | Red text under the row, twice: G1 also shows it | ⚠ after **App crash grace period** (one, through G1). Remove the extra slot |
| G10 | `settings/pages/projects.rs:703` | Projects page, open projects | "Couldn't reach the server. Retrying…" / "Couldn't load projects. Retrying…" | Muted text in place of the list | ⚠ after the **OPEN PROJECTS** heading. The list line says nothing (no "No open projects" while it's failing) |
| G11 | `settings/pages/permissions.rs:42` | Permissions page, grant row | Opening System Settings or reopening failed | Red text under the row | ⚠ after the grant's label |
| G12 | `settings/pages/workspaces.rs:140` | Workspaces page, Worktree folder | The chosen folder is invalid (`folder_error`) or writing it failed | Red text under the folder | ⚠ after **Worktree folder** |
| G13 | `settings/pages/workspaces.rs:266` | Workspaces page, Setup timeout | None: `timeout_error` is always `None` | Nothing | Remove the dead slot, as in G4 |
| G14 | `settings/pages/workspaces.rs:248` | Workspaces page, Setup command | Writing the command failed | Red border on the input, plus G1's text | ⚠ after **Setup command** (G1). The red border stays |
| G15 | `settings/pages/profiles.rs:464` | Profiles page, profile row | Enabling, deleting or writing that profile failed | Red text under the row | ⚠ after the profile's name |
| G16 | `settings/pages/remote.rs:975` | Remote page | Reading or changing remote access failed | Red text, then a **Retry** button (accessible name "Retry") | ⚠ + ↻ "Retry loading remote access" after the **ACCESS** heading (Q5) |
| G17 | `settings/pages/remote.rs:958` | Remote page, Connection | The server reports a remote-settings error | Red text under the address help | ⚠ after the **CONNECTION** heading |
| G18 | `settings/pages/remote.rs:567` | Remote page, Pair iPhone | Pairing failed | Red text above the pairing controls | ⚠ after the **PAIR IPHONE** heading |
| G19 | `settings/pages/remote.rs:749` | Remote page, Devices | Listing or revoking devices failed | Red text, "Last read …", then a **Retry** button | ⚠ + ↻ "Retry loading devices" after the **DEVICES** heading. "Last read …" stays as metadata (Q5) |
| G20 | `settings/pages/remote.rs:812` | Remote page, Recent actions | Loading the audit log failed | Red text, "Last read …", then a **Retry** button | ⚠ + ↻ "Retry loading recent actions" after the **RECENT ACTIONS** heading. "Last read …" stays (Q5) |
| G21 | `settings/pages/skills.rs:89` | Skills page | Checking, installing or uninstalling skills failed | Red text, then a **Retry** button ("Retry checking agent skills") | ⚠ + ↻ "Retry checking agent skills" after the **INSTALLATION** heading |
| G22 | `settings/settled.rs:219` | Settled page | Loading settled tasks failed | Red text, then a **Retry** button ("Retry loading settled tasks") | ⚠ + ↻ "Retry loading settled tasks" after the **Settled tasks** page title (`settings/pages/mod.rs`, approved) |
| G23 | `settings/pages/render.rs:176` | Any Settings page | Loading Settings failed | Red text, then a **Retry** button ("Retry loading Settings") | ⚠ + ↻ "Retry loading Settings" after the page title (`settings/pages/mod.rs`, approved) |
| G24 | `settings/pages/render.rs:153` | Any Settings page | Opening `config.json` or restoring settings failed (`config-file`) | Red metadata above the page | ⚠ after the button that failed in the config banner (**Open config.json** / **Restore working settings**). If the banner isn't showing, after the page title |

## Not inline errors (unchanged)

These use `RED` or show a failure, but aren't error text. They keep their look,
and the guard test allows them.

- **Deletion counts** (`−N`): `ui/kit/text.rs:58` (diffstat),
  `ui/specs/changes_panel.rs:123, 317`, `settings/settled.rs:324`,
  `workspace_report.rs:993`, `workspace_report/changes.rs:844`,
  `workspace_report/overlap_tab.rs:482`.
- **Status marks and colours**: `ui/status_bar.rs`, `ui/status_marks.rs`,
  `workbench.rs`, `workspaces.rs` (Review failed, Disconnected),
  `ui/workspace_ui.rs:26, 2228`, `ui/specs/specs_panel.rs:588`,
  `workspace_report.rs:99, 266` (Stuck), `workspace_report/away.rs:539, 541`,
  `workspace_report/summary.rs:110` (check passed or failed), `file_tree.rs:115`
  (deleted and conflicted files).
- **Already an icon with a tooltip**: the title bar and status bar connection
  mark (`ui/window_chrome.rs:133`), and the merge capsule
  (`workspace_report/merge_ui.rs:410`; the Merge tab is settled).
- **Danger controls**: `ui/kit/button.rs:81`, the confirm-delete button
  (`settings/pages/profiles.rs:426`), the armed revoke button
  (`settings/pages/remote.rs:706`).
- **Kit internals**: `ui/kit/mark.rs:42`, `ui/kit/chip.rs:33`,
  `ui/kit/field.rs:50` (invalid border), `ui/kit/sheet.rs` (components sheet),
  `Callout` with `CalloutTone::Red` (`ui/kit/text.rs:110`, used only on the
  components sheet).
- **Blocked skill rows** (`settings/pages/skills.rs:31`): "blocked: <reason>"
  is the row's state in its muted description, and **Retry** ("Recheck <agent>
  agent skills") is the row's control. No error text.
- **Settle warning popover** (`monitor.rs:975`): a confirmation about
  uncommitted files, not an error.

## Shown, and unchanged

- **Setup failed page** (`ui/empty_workspace.rs:526`, outside Scope). An empty
  workspace whose setup failed shows a page: the "Setup failed" title, the
  detail in red, `.treadle/setup.log`, the log tail, then **Retry** and **Start
  anyway**. The failure is what the page is about, not an error under something.
  The user chose to leave it as it is (Q6), so `ui/empty_workspace.rs` stays
  out of this sweep. The guard test allows it.
- **Config recovery banner** (`settings/recovery.rs:42`, outside Scope). It
  shows "config.json has an error on line N: …" in amber, with **Open
  config.json** and **Restore working settings**. It's a needs-you banner with
  actions. It stays as it is. G24 covers its action errors.

## Files outside Scope

Approved on 2026-11-08:

- `ui/sidebar.rs` (S7)
- `ui/title_bar.rs` (W1, W2)
- `image_viewer.rs` (W5)
- `ui/specs/changes_panel.rs` (W7; the error line only, deletion counts unchanged)
- `workspace_report.rs` (R8), `workspace_report/changes.rs` (R9),
  `workspace_report/away.rs` (R10), `workspace_report/agents.rs` (R11)
- `settings/pages/mod.rs` (page-title ⚠ for G22, G23 and G24)

`ui/empty_workspace.rs` stays out (Q6).

## Decisions (2026-11-08)

- **Q1 (user). Project command errors (W1, W2).** The ⚠ goes after the
  workspace name in the title bar. Hovering shows the error, and it clears when
  the next command starts. The red bar over the terminal and its × go away, and
  so does W2's red text above the report.
- **Q2 (lead). Several lines.** Inside the shared mark only, join the error's
  non-empty lines with " · " before clipping. `short_text::clip` doesn't change
  for its other callers.
- **Q3 (lead). Announcements.** Wherever an error is announced to screen
  readers today (`Role::Alert`), the ⚠ is announced the same way when it
  appears.
- **Q4 (user). Git init output (D7).** A small copy icon button follows the ⚠.
  It copies git's full output, and its tooltip and accessible name are "Copy
  error".
- **Q5 (lead). Remote Retry labels.** "Retry loading remote access" (G16),
  "Retry loading devices" (G19) and "Retry loading recent actions" (G20).
- **Q6 (user). Setup failed page.** Left as it is; `ui/empty_workspace.rs`
  stays out.
- **Tooltip limit (user).** 120 characters (`Limit::Notification`), applied
  after the lines are joined.

## As built (steps 4–6)

Where the code differs from a row above, and why. The lead accepted these on
2026-11-08, and approved `file_viewer/header.rs`, `settings.rs` (one `use`
line) and `settings/recovery.rs`.

- **W4, file tab.** The file header is drawn in `file_viewer/header.rs`, not
  `file_viewer.rs`, so the ⚠ after **Open in editor** is one line there. That
  file wasn't on the approved list.
- **R1, R8, R9, report load errors.** The page control's segments are
  buttons, so these ⚠s sit right after the page control, not inside the
  **Spec** segment. They are: the report (R8), the Spec page (R1, with its
  ↻), and Commits and Files with nothing selected (R9).
- **R8 with nothing to show.** When the report failed to load, no earlier copy
  is on screen and the server isn't reconnecting, the page body shows
  **Report unavailable** with the ⚠ and a ↻ "Retry loading report" after it,
  and one muted line: "Treadle couldn't read this workspace's report." The
  page control then shows no second ⚠. While reconnecting, R8 stays as above.
- **R2, one spec.** Each failed spec has its own ↻ "Retry loading specs" after
  its ⚠, by its title. The page-level ↻ shows only when the whole list failed.
  It runs the same refresh.
- **G24, config.json actions.** A failed **Open config.json** or **Restore
  working settings** shows its ⚠ right after that button in the banner. They're
  recorded under their own keys (`config-file-open`, `config-file-restore`).
  Other config.json failures, such as the Global config **Open** button, stay
  under `config-file`, and their ⚠ follows the page title.
  `settings/recovery.rs` was approved for this only.
- **D6, plan review.** The ⚠ follows **Approve**, **Send back** (in the note)
  or **Reload plan**, whichever the bar shows. Otherwise it ends the bar.
- **D4, memory note.** The ⚠ follows the button whose action failed. If that
  button isn't showing any more, it ends the note's actions.
- **R4, overlap peer.** The ⚠ follows **Resolve** / **Ignore**. With neither
  showing, it follows **Tell agent**.
- **S7, poll errors.** The poll error (often "Reconnecting… …") shows as the
  ⚠ on the project row only in the unmanaged projects panel, where it used to
  show at the bottom. Managed windows already show it on the title bar's
  connection mark.
- **S1, S5, S7, sidebar rows (step 6, 2026-11-09).** Row ⚠s join the row's
  marks at its right end instead of following the name. Home's ⚠ sits right
  before its +. A project row's actions appear on hover, so its check-wait
  clock and ⚠ stay to the right of them: a mark left of the actions would move
  out from under the pointer when the row is hovered.
- **Sidebar row layout (step 6).** Workspace and agent rows put the waiting
  age with the marks, right before the count: "name ……… 0m ◐ 0/2". The name
  takes the rest of the row. Counts are only as wide as their text, in both
  trees, so `SPEC_COUNT_WIDTH` is gone.
- **"Waiting for daemon…" (step 6).** After a failed attach nothing retries,
  so the project's tree shows only the row with its ⚠. Restart or Start server
  retries: that clears the ⚠ and shows "Waiting for daemon…" until the attach
  ends.
- **Guard test.** `ui/kit/error_mark.rs`
  `no_view_renders_error_text_in_red` scans `app/src` for red text. It allows
  deletion counts, the confirm-delete button and the kit. `ui/mod.rs` isn't in
  Scope, so the test sits with the mark instead of beside `ui/tooltip_tests.rs`.
