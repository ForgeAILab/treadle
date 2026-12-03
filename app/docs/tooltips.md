# Tooltips and long text

Task t438. This is the inventory of every tooltip in the macOS app, with the
proposed short text and where the detail goes when the user clicks. It also
lists every place that shows text taken from documents or agents and proposes
one length limit per kind of place (rule 6).

Line numbers are from `0d59dd4f`. "Today" examples come from the code and its
tests and fixtures. "Same" in the A11y column means the accessible label uses
the proposed tooltip text.

## For your approval

The answers of 2026-11-03 are under Settled below. Two tables here need your
approval: the path actions this plan adds (Q1), and a visible place for each
detail that leaves a tooltip (Q2). Rows marked **Add** are new and are part of
step 9 on the board.

### Path actions (Q1)

No tooltip shows a path. For every place that had a path tooltip, this is the
action that gives the path.

| # | Place | Tooltip now | Where the path comes from | Status |
|---|---|---|---|---|
| P2 | Spec row | The spec title, `Terminals` | The click opens the spec preview. Its metadata line shows the path (`app/src/ui/specs/spec_preview.rs:229`) and `Open in editor` opens the file (`:203`). Add `Copy path` and `Reveal in Finder` icon buttons beside `Open in editor`, the same icons as the file viewer header. | **Add** |
| P6 | Specs task row (worktree path, accessible label only) | `<name> (<id>): <title>` | The row's right-click menu: `Copy worktree path`, `Copy branch`, `Reveal in Finder` (`app/src/ui/commands.rs:889`, `:898`, `:908`) | Exists |
| S4 | Sidebar workspace row (branch) | `<name> (<id>)` | The same right-click menu | Exists |
| I3 | Changes file row | The file name, `sidebar.rs`, in both the tree and the flat list | The click or Enter opens the file's diff tab. Its header has `Open file`, `Copy path`, `Reveal in Finder` and `Open in editor`. Shift-click opens the file tab; images open the image viewer. A conflicting file keeps the Report Files action. | Exists |
| R5 | Report Changes file row | None. The row already shows the name with its folder under it (`changes.rs:709`). | The diff header shows the path and `Open workspace file`, which opens the file tab | Exists |
| I5 | Plan review document switch | The file name, `app-terminals.md` | Add `Copy path` and `Reveal in Finder` for the selected document to the plan tab's right-click menu. Today that menu ends before any path items for plan tabs (`tab_menu.rs:472`). | **Add** |
| X1 | File tab | The file name, which is the tab title | Tab menu `Copy Path` and `Reveal in Finder`; header `Copy path` and `Reveal in Files` | Exists |
| X1 | Plan tab | The tab title | The same menu items as I5 | **Add** (with I5) |
| X1 | Shell, agent and Check tabs (working directory) | The tab title, or the check state | Tab menu `Copy Working Directory` and `Reveal in Finder` (`tab_menu.rs:577`, `:587`) | Exists |
| G6 | Native profile source tag | `Native, read only` | View (read only) shows the config path (`app/src/settings/pages/profiles.rs:33`) with no action. Add `Copy path` and `Reveal in Finder` icon buttons beside it. | **Add** |

Files tree status letters and folder dots show exactly one status name:
`Added`, `Untracked`, `Modified`, `Deleted`, `Renamed` or `Conflict`. They never
show a path. A changed file's right-click menu adds `Open changes` beside the
shared path actions. Diff tabs use their basename as their tooltip; their header
buttons say `Open file`, `Copy path`, `Reveal in Finder` and `Open in editor`.

### Places for details that leave tooltips (Q2)

All six details leave their tooltips (settled). Each one gets a visible place
in a view the user opens, as minimal muted text, with no new tooltip.

| # | Detail | Proposed place | Text | Notes |
|---|---|---|---|---|
| a | Which branch and commit a settled file shows | The file viewer header, as muted text in the actions group left of `Open on main` (`app/src/file_viewer/header.rs:148`, `app/src/file_viewer/snapshot.rs:181`). Settled files only. | `treadle/example @ aaaaaaa`. When the saved commit is gone: `main (commit unavailable)`. While loading: `treadle/example`. | The branch is clipped at `Limit::Menu`. The breadcrumb collapses first, as it does today. |
| b | `Reloaded` after an automatic reload | The same header, as muted `Reloaded` for two seconds, left of the action icons | `Reloaded` | Same style as the Report diff header's `Refreshing…` (`changes.rs:779`) |
| c | The exact settle time | The settled Report's settlement line (`app/src/workspace_report/summary.rs:132`). The Settled tasks row keeps the relative time, and clicking that row opens this Report. | `Merged abc1234 · Settled 2026-11-02 14:03:12 PST` (today `… · Settled 2m ago`) | `absolute_time` (`app/src/settings/settled.rs:108`) moves next to `relative` in `crate::relative_time` so both views share it. |
| d | The agents that Hibernate finished pauses | **Recommended:** a confirm popover on click, built like the existing bulk-close confirmation (`app/src/ui/tab_menu.rs:331`). Heading `Hibernate these agents?`, then the agent names as muted rows, each clipped at `Limit::Row`, then `Hibernate` and `Cancel`. | `Hibernate these agents?` | This makes the button two clicks instead of one. Scope rules out click changes, so this needs your approval. The alternative keeps one click: each target row shows muted `Will hibernate` after its status (`app/src/monitor.rs:496`). Either way, `BulkTooltip` (`monitor.rs:842`), which reads the target list, goes away. |
| e | A shell tab's working directory and terminal title | The tab's right-click menu. The working directory already has `Copy Working Directory` and `Reveal in Finder` there (`tab_menu.rs:577`, `:587`). Add the terminal title as a muted heading at the top of that menu (`MenuEntry::Label`, `app/vendor/gpui-cn/src/menu/entry.rs:380`), clipped at `Limit::Menu`. | `vim README.md` | The heading shows only when the terminal title differs from the tab title. Unnamed shells already use the terminal title as their tab title (`app/src/ui/workspace_ui.rs:1246`), so in practice it shows for renamed shells. |
| f | The Run command | A muted heading at the top of the Run commands menu (`run_items`, `app/src/ui/run_controls.rs:203`), clipped at `Limit::Menu` | `npm run dev` | That menu already lists the ports. The Run tab is a terminal with no header, so the menu is the place. |

## Settled by the user

These are decided. They aren't open for review here.

The trailing overlap icon appears only when the pair cannot merge cleanly.
Its tooltip is `Merge conflict`. Left-click opens `Overlap: <peer>` (the first
conflicting peer when several exist); right-click keeps Open overlap, Resolve
and Ignore. Clean overlaps add no icon or muted row line. Report overlap links
and Mac overlap notifications open that same per-pair tab. The top-right
`Tell agent` button sends only on user action, disables for an unchanged
paths/functions/risk fingerprint, and shows muted `Told <relative time>` after
verified delivery. Settings offers Off and Show; detection never tells agents.

| Item | Decision | Owner |
|---|---|---|
| Specs activity dot (`spec-activity-*`) | `In progress` or `Needs you`. Today: `1 queued #1 · 1 queued #2 · 1 review queued · 3 working`. | t437 |
| Conflict and overlap detail | The click target is the new **Overlap tab**. The conflict mark's menu item is renamed `Open overlap`. | overlap-tab |
| Sidebar and Merge tab workspace rows | `<name> (<id>)`, for example `clean-tooltips (t438)`. The gray task id leaves the sidebar row. Merge tab rows share `workspace_tooltip` and get the same text. | id-in-tooltip |
| Specs task rows (Q4) | `<name> (<id>): <task title>`, with the title clipped at `Limit::Tooltip`, for example `clean-tooltips (t438): Clean up tooltips - every tooltip in the app says…`. At 60 characters the cut falls after `one short…`. When the name is the title (the task has no label or branch), the tooltip is `<name> (<id>)` alone, so the title isn't repeated. The sidebar and Merge tab rows stay `<name> (<id>)`. These are the only tooltips that show an id. | This task, after id-in-tooltip merges |
| Paths (Q1) | No tooltip shows a path, anywhere. A file row's tooltip is the file name; other tooltips name the thing or the action. Wherever a path matters, an action gives it: Copy path, Reveal in Finder or Open, from the item's right-click menu or a header button. The path actions table above covers every place that had a path tooltip. | This task |
| Details with no click target (Q2) | All six (a–f) leave their tooltips. Each gets a visible place in a view the user opens; the places table above is for approval. | This task |
| Merge tab tooltip (Q3) | The dot's state: `Merge needs you` (amber dot), `Merges waiting` (accent dot), or `Merge` with no dot. | This task |

## Rulings that apply to many rows

1. **One fact.** A tooltip doesn't append a second fact on a new line. Today
   the project row, the workspace row and the overlap mark all add
   `\nWaiting for check`. The check-wait mark already says that with its own
   tooltip, so the extra line goes.
2. **Status tooltips show only the status name.** `LiveTooltip`
   (`app/src/ui/mod.rs:1002`) renders a bold name, then the daemon's `detail`,
   then every overlap context line. Status tooltips become one line with the
   short name and no detail or context. This fixes the biggest group of long
   tooltips in one place: P7, S5, S8, and the Specs and sidebar marks that use
   `TooltipText::Status` and `TooltipText::AgentStatus`.
   Agent row tooltips name the agent instead: `<name> · <profile> · <status name>`,
   using the same task-based, numbered name as its terminal tab. Owners and
   manual Default agents keep their profile name; reviewers read `Review` or
   `Review · <member task name>`. The whole description is clipped at
   `Limit::Tooltip` and is also the row's accessible label. Status marks keep
   the status name alone. No status text follows an agent's visible name.
3. **The daemon's status `name` isn't always short.** `display()` in
   `src/workspace_status.rs:198` builds the names below. Tooltips use a new
   `WorkspaceStatus::short_name()`, which reads the `DEFINITIONS` name for the
   status `key`. Row text keeps `name`, and `detail` stays for the Report.
   This is a small edit to the shared `src/workspace_status.rs`, which Scope
   allows for exactly this case.

   | `name` today | Comes from | Tooltip `short_name()` |
   |---|---|---|
   | `Checking with #1, #2 ahead · cargo test (1 of 3) · 4m` | check overlay | `Checking` (worker check) or `Merging` (train check) |
   | `Waiting for a check slot` | check overlay, `slot_wait` | `Waiting for check` |
   | `Queued #3` | merge position | `Queued` |
   | `Conflicts with main` | interruption | `Conflicts` |
   | `Check failed · cargo test` | interruption | `Checks failed` |
   | `Stopped by the user` | interruption | `Checks failed` |
   | `Plan ready · approve` | `DEFINITIONS` | `Plan ready` (the only `DEFINITIONS` name with `·`) |
   | `Needs you`, `Ready to merge`, `Awaiting your review`, … | `DEFINITIONS` | unchanged |

4. **Paths.** No tooltip shows a path (settled, Q1). A file row's tooltip is
   the file name, which is the full text of a name the row may cut off
   (Changes files, the plan review document switch, file tabs). The path
   comes from Copy path, Reveal in Finder or Open, as the path actions table
   lists.
5. **Counts that repeat a visible number or mark** drop the number:
   `3 memory notes` becomes `Memory notes`, `Merge · 2 waiting, 1 needs you`
   becomes the dot's state, and `3 settled tasks in Terminals` becomes
   `Settled tasks`.
6. **Instructions become the action name.** `Running. Ctrl-C stops the check`,
   `Merges when ready · click to cancel` and `<error> · click to retry` become
   `Check running`, `Cancel merge` and `Retry merge`.
7. **Icon buttons** keep their action name and add the shortcut only when the
   button runs that same action: Settings `⌘,`, New workspace `⌘N`, Open
   project `⌘O`. Menu triggers such as `Add shell or agent` get no shortcut.
8. **Accessibility labels (rule 5).**
   - By default the label is the visible text for rows, or the tooltip text
     for icon-only controls.
   - Labels never carry text that only the tooltip had, such as daemon
     detail, overlap context, step summaries or worktree paths. Tab labels
     that read the working directory or file path today use the tab title.
   - Exceptions, marked in the tables:
     - Agent rows and tabs use `<name> · <profile> · <status name>`, clipped at
       `Limit::Tooltip`, so their task name retains its CLI profile and status.
     - An icon-only button repeated in a list keeps the target's name, for
       example `Open config for treadle` or `Configure profile claude`.
     - A control whose visible text is only a number spells that number out,
       for example `3 memory notes`, `Waiting 42 min` or `Settled (3)`.
   - Status glyph labels change from `primary_description()` or
     `description()` to `short_name()`.
9. **Truncated labels.** `gpui_cn::Button` already shows the full label as a
   tooltip when the label is cut off (`app/vendor/gpui-cn/src/button.rs:763`).
   That's allowed by rule 3 and doesn't change.

## Inventory

### Sidebar

| # | Where | Today | Proposed | On click | A11y |
|---|---|---|---|---|---|
| S1 | Project row, `app/src/ui/sidebar.rs:142` → `ActivityHistory::project_hint` (`app/src/workspaces.rs:545`) | `treadle · 1 needs you, 2 working`<br>`Waiting for check` | `Needs you`, `In progress` or `Idle` | Expanded row lists the workspaces and their marks | Keeps `Project treadle, expanded, <activity>` (names the row) |
| S2 | Check-wait mark, `app/src/ui/workspace_ui.rs:319` | `Waiting for check` | unchanged | Check tab, or the Report when there's no Check tab | Same |
| S3 | Overlap mark, `app/src/ui/sidebar.rs` → `overlap_tooltip` | `Merge conflict` | `Merge conflict` | Click opens the peer's Overlap tab; right-click keeps Open overlap, Resolve and Ignore | `Merge conflict` |
| S4 | Workspace row, `app/src/ui/sidebar.rs:629` → `workspace_tooltip` (`:799`) | `clean-tooltips · Clean up tooltips - every tooltip… · treadle/clean-tooltips · 1/3 · Working: The agent is working.`<br>`Waiting for check` | **Settled:** `clean-tooltips (t438)` | Selects the workspace | Owned by id-in-tooltip |
| S5 | Workspace status glyph, `app/src/ui/sidebar.rs:683` (uses `TooltipText::Workspace`, the same long text as S4) | Same as S4 | `short_name()`, for example `Needs you` or `Ready to merge`. Switch it to `TooltipText::Status` so S4's id text doesn't reach the glyph | Report | Today `primary_description()` → `short_name()` |
| S6 | Need age, `app/src/workspaces.rs:77` (also used in Home and Monitor rows) | `Waiting 42 min` | `Waiting for you` | The age is the visible `42m` | Keeps `Waiting 42 min` (the visible text is only a number) |
| S7 | Agent row, `app/src/ui/workspace_ui.rs` → `phase_hint` / `agent_hint_as` (`app/src/workspaces.rs`) | Profile name and status | `<name> · <profile> · <status name>`, for example `report-spec-page · codex · Working`, clipped at `Limit::Tooltip` | Selects the agent's terminal | Same |
| S8 | Agent status mark, `app/src/ui/workspace_ui.rs:1594` (`TooltipText::AgentStatus`) | **Needs you**<br>`The agent is waiting for your response.` plus context lines | `Needs you` or `Stuck` | Selects the agent's terminal | Today `description()` → `short_name()` |
| S9 | Projects header, `app/src/ui/sidebar.rs:283`, `app/src/ui/project_window.rs:1081`, `:1088` | `Hide Projects`, `Open project…` | `Hide Projects`, `Open project… ⌘O` | — | Same, without the shortcut |
| S10 | Project row actions, `app/src/ui/project_actions.rs:61`, `:84` | `New workspace`, `More actions` | `New workspace ⌘N`, `More actions` | — | Same, without the shortcut |
| S11 | Home, New workspace, `app/src/ui/home/local.rs:36` | `New workspace` | `New workspace ⌘N` | — | Same, without the shortcut |

### Specs

| # | Where | Today | Proposed | On click | A11y |
|---|---|---|---|---|---|
| P1 | Activity dot, `app/src/ui/specs/specs_panel.rs:236` | `1 queued #1 · 1 queued #2 · 1 review queued · 3 working` | **Settled (t437):** `In progress` or `Needs you` | — | t437 |
| P2 | Spec row, `specs_panel.rs:281` → `spec_row_tooltip` (`app/src/ui/specs/spec_tree.rs:429`) | `Terminals · docs/modules/app-terminals.md · draft` | Title only, `Terminals`, capped at the tooltip limit | The spec preview: its metadata line shows the path, with `Open in editor` and the new `Copy path` and `Reveal in Finder`. The row's tag shows the status. | Same (title) |
| P3 | Memory note capsule, `specs_panel.rs:192` | `3 memory notes` | `Memory notes` | Settings › Memory, filtered to the area | Keeps `3 memory notes` (the visible text is only a number) |
| P4 | Unassigned row, `specs_panel.rs:74` | `Unassigned tasks` | unchanged | — | unchanged |
| P5 | Settled group row, `specs_panel.rs:338` (hint `:305`) | `3 settled tasks in Terminals` | `Settled tasks` | The expanded group lists the tasks | `Settled (3), collapsed` (visible text plus state) |
| P6 | Task row, `specs_panel.rs:482` (hint `:418`) | `Clean up tooltips · Agent 1 · claude · Working` | **Settled:** `<name> (<id>): <task title>`, title clipped at `Limit::Tooltip`; `<name> (<id>)` alone when the name is the title | Selects the workspace, or opens the plan review when a plan is pending. The right-click menu has `Copy worktree path` and `Reveal in Finder`. | `workspace_description()` loses the status detail and worktree path: `<name>, <title>, <short_name>` |
| P7 | Task status mark, `specs_panel.rs:765` (`TooltipText::Status`) | **Ready to merge**<br>`All steps are finished and the review passed.` plus context lines | `short_name()`, for example `Ready to merge` | Report | Today `description()` → `short_name()` |
| P8 | Step row, `specs_panel.rs:541` → `step_hint` (`spec_tree.rs:448`) | A done step shows its whole `--summary` (test: `All formatter cases pass`; real summaries run to several sentences). Other steps show the title, `Write tests`. | Step title, capped | Report steps | Today `Step 2: Write tests, done. <summary> <verification> <note>` → `Step 2: Write tests, done` |
| P9 | Review row, `specs_panel.rs:680` → `TaskReview::hint` (`spec_tree.rs:120`) | `Review · changes: Fix this`; with a reviewer, `Review · codex · passed: A long summary that must remain complete in the review tooltip, even beyond fifty characters.` (the whole review summary) | Review state: `In review`, `Review passed`, `Changes requested`, `Review failed` or `Review not started` | The reviewer's terminal, or the Report | Same |

### Merge tab

The Merge tab layout is settled: only rows, and errors show on the capsule
icon. Only the tooltip text changes here.

| # | Where | Today | Proposed | On click | A11y |
|---|---|---|---|---|---|
| M1 | Merge inspector tab, `app/src/ui/files_panel.rs:664` (label `:603`) | `Merge · 2 waiting, 1 needs you` | **Settled:** `Merge needs you` (amber dot), `Merges waiting` (accent dot), or `Merge` with no dot | The Merge tab lists the rows | Same |
| M2 | Merge row, `app/src/ui/merge_panel.rs:176` | The task title | **Settled:** `<name> (<id>)` | Selects the row | id-in-tooltip |
| M3 | Merge row status line, `merge_panel.rs:215` | `Checks failed: The merge checks failed.` | `short_name()`, for example `Checks failed` | Check tab | Keeps the visible status text |
| M4 | Capsule, Auto, `app/src/workspace_report/merge_ui.rs:273` (Merge tab and Report header) | `Merge when ready` | unchanged | — | unchanged |
| M5 | Capsule, Retry, `merge_ui.rs:214`, `:273` | `<request error> · click to retry` (the test uses an error starting `Checks changed`), or `Checks failed · click to retry` | `Retry merge` | The Report shows the error | Same |
| M6 | Capsule, armed or cancel, `merge_ui.rs` | `Merges when ready · click to cancel`, `Cancel merge` | `Cancel merge` | — | Same |

### Report

| # | Where | Today | Proposed | On click | A11y |
|---|---|---|---|---|---|
| R1 | Short name in the header, `app/src/workspace_report.rs:812` | Full task title | Full title, capped | The Report heading shows the full title | unchanged |
| R2 | Merge status in the header, `merge_ui.rs:460` | `Checking with #1 ahead · cargo test (1 of 3) · 4m: Watch the Check tab. Ctrl-C stops this check.` | `short_name()`, for example `Checking` | Check tab | Keeps the visible status text |
| R3 | Overlap row, `app/src/workspace_report/overlaps.rs:340` (text `:269`–`:270`) | `src/a.rs · src/b.rs · Agent told 4m ago` | No tooltip; the Overlap tab shows the file list in its body | Overlap tab | Owned by overlap-tab, which is moving this code |
| R4 | Agents list row, `app/src/workspace_report/agents.rs:169` | `Fix login · claude · 12m · Agent · 1.2M tokens · Working · <meta> · 87% cache hit` | The agent's title, capped | The agent's page shows its time, tokens and cache use | Keeps the visible row text |
| R5 | Changes file row, `app/src/workspace_report/changes.rs:677` | `app/src/ui/sidebar.rs` | No tooltip; the row already shows the name with its folder under it | The file diff, whose header has `Open workspace file` | Keeps the visible name and folder |
| R6 | "While you were away" row, `app/src/workspace_report/away.rs:331` | `<entry title> · <detail>` | Entry title, capped | Opens the entry | Keeps title and age |
| R7 | Status chip badge, `app/src/workspace_report/status_chip.rs:56` (accessible label only) | `description()` | — | — | `short_name()` |

### Status bar

| # | Where | Today | Proposed | On click | A11y |
|---|---|---|---|---|---|
| B1 | Dock buttons, `app/src/ui/status_bar.rs:12`, `:54`, `:64` | `Toggle Projects dock`, `Toggle Specs panel`, `Toggle Changes panel` | unchanged | — | unchanged |

The status bar text has no tooltip. It's listed under rule 6 below.

### Title bar

| # | Where | Today | Proposed | On click | A11y |
|---|---|---|---|---|---|
| T1 | Workspace title, `app/src/ui/title_bar.rs:31` | Full task title | Full title, capped | — | unchanged |
| T2 | Settings button, `app/src/ui/window_chrome.rs:78`, `:86` | `Settings`; when disabled, `Open a project to edit its settings` | `Settings ⌘,`; when disabled, `Open a project first` | Settings | Same, without the shortcut |
| T3 | Connection mark, `app/src/ui/window_chrome.rs` | `Connected` or `Reconnecting…` | One short phrase, with the readable error while reconnecting, for example `Reconnecting… Connection timed out after 2s` or `Reconnecting… Terminal stream closed`. No request path. The visible label stays `Reconnecting…`; both label and dot use AMBER for stale state or a stalled terminal stream. | None | Same as tooltip |

### Terminals

| # | Where | Today | Proposed | On click | A11y |
|---|---|---|---|---|---|
| X1 | Center tabs, `app/src/ui/workspace_ui.rs:1270` (text `:1233`–`:1262`) | Agent: `Agent 1 · claude · Running cargo test`. Shell: `Shell 1 · Running · /repo/.treadle/worktrees/x · zsh · /repo/src`. Check: `Check · Running. Ctrl-C stops the check · /repo`. Report: `Report · pinned for settled workspace`. File or plan: the path. | Agent and shell: the full tab title. Check: `Check running`, `Check passed`, `Check failed`, `Waiting for check` or `Check idle`. Report: `Report` or `Pinned report`. File or plan: the tab title (the file name for file tabs). | The tab's content. The tab menu gives the path or working directory (Q1) and shows the terminal title (Q2e). | Same; today the file and plan tab labels are the path |
| X2 | Add terminal, `workspace_ui.rs:1414` | `Add shell or agent` | unchanged | — | unchanged |
| X3 | Terminal commands, `app/src/ui/terminal_panel.rs:74` | `Terminal commands` | unchanged | — | unchanged |
| X4 | Run button, `app/src/ui/run_controls.rs:164` | `Run: npm run dev`<br>`http://localhost:3000` | `Run app` or `Stop app` | The Run tab, and the Run commands menu, whose new muted heading is the command (Q2f) and which lists `Open localhost:3000` | Already `Run app` / `Stop app` |
| X5 | Run commands, `run_controls.rs:187` | `Run commands` | unchanged | — | unchanged |
| X6 | Port chip, `app/src/ui/port_chips.rs:39` | `http://localhost:3000`<br>`http://localhost:5173`<br>`http://localhost:8080` | `Open localhost:3000` (the chip's first port) | The Run commands menu lists every port | Already `Open localhost:3000` |

### Inspector, Changes and file viewer

| # | Where | Today | Proposed | On click | A11y |
|---|---|---|---|---|---|
| I1 | Inspector tabs Specs and Files, `app/src/ui/files_panel.rs:664` | `Specs`, `Files` | unchanged | — | unchanged |
| I2 | Hide inspector, `files_panel.rs:741` | `Hide inspector` | unchanged | — | unchanged |
| I3 | Changes file row, `app/src/ui/specs/changes_panel.rs:266` | `app/src/ui/sidebar.rs`, or `No longer in the current changes` | The file name, `sidebar.rs`; the gone case becomes `No longer changed` | The file tab, with `Copy path` and `Reveal in Files` in its header | unchanged |
| I4 | Hide Changes, `changes_panel.rs:394` | `Hide Changes` | unchanged | — | unchanged |
| I5 | Plan review document switch, `app/src/ui/plan_review.rs:740` | `docs/modules/app-terminals.md` | The file name, `app-terminals.md` | The document; the plan tab menu gets `Copy path` and `Reveal in Finder` | unchanged |
| F1 | Open on main, `app/src/file_viewer/snapshot.rs:181` | `Showing treadle/example at aaaaaaa; open the main version`, `…; this file isn't on main`, `Loading treadle/example; open the main version` | `Open on main`; when disabled, `Not on main` | Opens the main version. The branch and commit move to muted header text (Q2a). | Already `Open on main` |
| F2 | Reveal in Files, `app/src/file_viewer/header.rs:154` | `Reveal in Files` | unchanged | — | unchanged |
| F3 | Copy path, `header.rs:164` | `Copy path · Reloaded` for two seconds after a reload | `Copy path` | `Reloaded` moves to muted header text (Q2b) | unchanged |

### Settings

| # | Where | Today | Proposed | On click | A11y |
|---|---|---|---|---|---|
| G1 | Disabled picker row, `app/src/picker.rs:458` | The item's description, which the row already shows, for example `Disabled in Profiles` (`app/src/settings/pages/review.rs:147`) | The description, capped at the tooltip limit; `Unavailable` when there's none | — | unchanged (row text) |
| G2 | Monitor › Open, `app/src/monitor.rs:532` | `Open clean-tooltips · PID 48213` | `Open workspace` | Opens the workspace | Same |
| G3 | Monitor › Session actions, `monitor.rs:554` | `Session actions` | unchanged | — | unchanged |
| G4 | Monitor › Hibernate finished, `monitor.rs:736` (`BulkTooltip`, `:860`) | `Hibernate these agents:` followed by one name per line; when empty, `No finished, idle, resumable agents are eligible` | `Hibernate idle agents`; when empty, `No idle agents`. The hover wrapper keeps fixed text, and `BulkTooltip` goes. | The agent names move to the confirm popover, or to muted row text (Q2d) | Keeps the visible `Hibernate finished (3)` |
| G5 | Settled tasks, time, `app/src/settings/settled.rs:318` (`absolute_time`, `:108`) | `2026-11-02 14:03:12 PST` | No tooltip | The row opens the settled Report, whose settlement line shows the exact time (Q2c) | Keeps the visible text |
| G6 | Profiles, native source tag, `app/src/settings/pages/profiles.rs:234` | `Native, read only: ~/.codex/config.toml` | `Native, read only` | View (read only) shows the config path, with the new `Copy path` and `Reveal in Finder` | Same |
| G7 | Profiles, recipe summary, `profiles.rs:260` | `claude · opus · auto · Plans, designs and writes specs and docs; no product code` | The same text, capped (it's the row's own text, cut off) | Configure | unchanged |
| G8 | Profiles, scope action, `profiles.rs:299` | `Override for this project`, `Reset to global`, `Move to Treadle (global)` | unchanged | — | Keeps `<label>: <profile>` (repeated icon) |
| G9 | Profiles, Configure or View, `profiles.rs:327` | `Configure`, `View (read only)` | unchanged | — | Keeps `Configure profile claude` (repeated icon) |
| G10 | Profiles, Delete, `profiles.rs:380` → `app/src/settings/rows.rs:49` | `Delete`, `Confirm delete`, `Wait for settings to load.`, `Close the profile editor before deleting.` | `Delete`, `Confirm delete`, `Settings loading`, `Close the editor first` | — | Keeps `Delete profile claude` (repeated icon) |
| G11 | Projects, icon actions, `app/src/settings/pages/projects.rs:405` (labels `:619`–`:639`) | `Open config for treadle`, `Reveal treadle in Finder`, `Close treadle` | `Open config`, `Reveal in Finder`, `Close project` | — | Keeps the target's name (repeated icon) |
| G12 | Projects, Restart server, `projects.rs:755` → `restart_tooltip` (`:212`) | `3 agents are working`, `Restart server`, `Server is unreachable` | `Agents are working`, `Restart server`, `Server unreachable` | Each project row shows `N working` | Same |

The tooltips built into vendor components (`Close tab`, `Back`, `New tab`) are
already short and don't change.

## Text from documents and agents (rule 6)

### Helper and limits

All text the app takes from documents or agents goes through one helper,
`short_text::clip(text, Limit)` in a new `app/src/short_text.rs`. It keeps the
first non-empty line, collapses whitespace, cuts at the last word boundary
inside the limit and adds `…`. Text that already fits is returned unchanged,
without `…`. Limits are in characters, not bytes, so CJK text is cut the same
way.

| Kind | Limit | Why |
|---|---|---|
| `Limit::Tooltip` | 60 | Fits about two lines at the 320px tooltip width. Used for titles and names shown in full in a tooltip. Short label tooltips stay at about 4 words. |
| `Limit::Row` | 80 | Rows already cut off visually. The cap bounds rows that wrap (Home needs, Report rows) and the status bar. |
| `Limit::Notification` | 120 | About two lines in a macOS banner. Applies to the body; the notification title uses `Row`. |
| `Limit::Menu` | 40 | Fits the 200–240px menus. |

The full text stays where the user clicks: the Report, the plan or spec view,
the Check tab or the Overlap tab. Those views aren't capped:

- Spec bodies appear only in the spec preview
  (`app/src/ui/specs/spec_preview.rs:250`) and the plan review.
- Plan notes and step notes appear in the plan review
  (`app/src/ui/plan_review.rs:795`) and the Report steps
  (`app/src/workspace_report.rs:1388`). Outside those views they appear only
  in the step accessible label, which is listed below.
- Review summaries and daemon `detail` appear in full in the Report.

### Places

| Place | Where | Source text | Today | Limit |
|---|---|---|---|---|
| Spec row label | `app/src/ui/specs/specs_panel.rs:276` (`spec_row_text`, `spec_tree.rs:425`) | Spec document title | Cut off visually only | Row |
| Spec row tooltip | P2 | Spec title | `Title · path · status` | Tooltip |
| Task row label | `specs_panel.rs:458` | `workspace_name`, which falls back to the full task title when there's no label or branch | Cut off visually only | Row |
| Task row tooltip | P6 | Task title | Title plus agent hint | `<name> (<id>): ` plus the title clipped at Tooltip |
| Step row label | `specs_panel.rs:534` | `<id>. <step title>` written by the agent | Cut off visually only | Row |
| Step hint | P8, `spec_tree.rs:448` | Step summary | Full summary | Tooltip (title only) |
| Step accessible label | `specs_panel.rs:520` | Summary, verification and note | All three in full | Row (title and status only) |
| Review hint | P9, `spec_tree.rs:120` | Review summary | Whole summary appended | Tooltip (state only) |
| Workspace name, at every `workspace_name` call site | Sidebar `app/src/ui/sidebar.rs:834`, title bar `app/src/ui/title_bar.rs:23`, Merge rows `app/src/ui/merge_panel.rs:192`, Specs task rows `specs_panel.rs:458`, Home needs, Monitor, Settled | `crate::workspaces::workspace_name`, which falls back to the full task title when there's no label or branch | Cut off visually only | Row, through one capped wrapper that every call site uses |
| Changes file note | `app/src/ui/specs/changes_panel.rs:304` | The file's daemon note or conflict note | Cut off visually only | Row |
| Title bar title | T1 | Task title | Full | Tooltip |
| Report header short name | R1 | Task title | Full | Tooltip |
| Merge row status line | `app/src/ui/merge_panel.rs:215` | Daemon status `name` | Full name, for example `Checking with #1, #2 ahead · cargo test (1 of 3) · 4m` | Row |
| Home needs rows | `app/src/ui/home.rs:326`–`:327` (`summary.rs:52`–`:53`) | `<name> · <title>` and `primary_description()` (daemon detail) | Detail wraps with no limit | Row for both |
| Notifications | `app/src/notifications.rs:286`, `:292`–`:293`, batch `:359`–`:366` | `task_title` and `body = workspace_status.description()` (name, detail and every overlap context line) | Full | Title `Row`; body `Notification`, using `short_name()` and `detail` without context lines |
| Status bar | `app/src/ui/status_bar.rs:77` (`control_summary`) | Workspace names joined with `·` | Full | Row |
| Report "While you were away" rows | R6 | Entry title and detail | Full | Row |
| Report agent rows | R4 | Agent title | Full | Row |
| Settled tasks rows | `app/src/settings/settled.rs:33` | Task title | Cut off visually only | Row |
| Monitor rows | `app/src/monitor.rs:570` | Task title or worktree | Cut off visually only | Row |
| Memory note rows | `app/src/ui/memory_panel.rs:160`, `:167` | Note body | Cut off visually only | Row (first line) |
| Overlap menu header | `app/src/ui/commands.rs:982` (`With <name>`) | Workspace name | Full | Menu |
| Add agent menu items | `app/src/ui/workspace_ui.rs:1460` | Profile label (already capped at 32 by `validate_label`) | — | Menu |
| Profile recipe summary | G7, `profiles.rs:421` | Profile `about` text from config | Full | Row; Tooltip for the tooltip |
| Settled file provenance (Q2a) | File viewer header | Branch name | New | Menu |
| Shell tab menu heading (Q2e) | Tab right-click menu | The terminal's own title, set by the running program | New | Menu |
| Run commands menu heading (Q2f) | `run_items` | The configured Run command | New | Menu |
| Hibernate finished confirm (Q2d) | Monitor | Task titles | New | Row per name |

## Keeping tooltips short

### Rule for `app/DESIGN.md`

This paragraph replaces the tooltip lines near `app/DESIGN.md:920`:

> Tooltips say one short thing in about four words: a state (`Needs you`,
> `Merge conflict`), an action name with its shortcut (`New workspace ⌘N`), or
> the full text of a name that the row cuts off. They never show counts, queue
> positions, peer names, timestamps, durations, daemon detail, a second line,
> or facts joined with `·`. They don't show ids either, except
> `<name> (<id>)` on workspace rows and `<name> (<id>): <title>` on Specs task
> rows. They never show a path: a file row's tooltip is its file name, and the
> path comes from Copy path, Reveal in Finder or Open in the item's
> right-click menu or header. The detail lives where the user clicks: the Report,
> the Check tab, the Overlap tab, the Changes panel or the expanded row. Text
> from documents and agents goes through `short_text::clip` with its place's
> limit: 60 characters for a tooltip, 80 for row text, 120 for a notification
> body and 40 for a menu item. Accessible labels follow the same text. Icon
> buttons repeated in a list also name their target, and labels whose visible
> text is only a number spell it out.

### Guard

The guard has three small parts and no new framework.

1. **Helper.** Add `app/src/short_text.rs` with `clip(text, Limit)` and
   `Limit::{Tooltip, Row, Notification, Menu}`, as described under rule 6. Its
   unit tests cover:
   - keeping only the first line;
   - collapsing whitespace;
   - cutting at a word boundary and adding `…`;
   - returning text that fits unchanged, without `…`;
   - text with no spaces, including CJK, which gets a hard cut at the limit;
   - empty text.
2. **Tooltip types.** Remove the free-form variant from `TooltipText` in
   `app/src/ui/mod.rs:841`, so each call site has to say what kind of text it
   shows:
   - `Label(&'static str)` for fixed short text;
   - `Name(String)` for a title or name, never a path, passed through
     `clip(_, Limit::Tooltip)`;
   - the live variants (`Status`, `AgentStatus`, `Project`, `Review`,
     `Workspace`, `File`). `File` stays only because the row can go stale:
     it shows the file name, or `No longer changed` once the file leaves the
     changes.

   `LiveTooltip::render` shows one line for every variant. The status branch
   (`:1002`–`:1018`) renders `short_name()` only. `Name` can wrap at 320px.
   `WorkspaceStatus::short_name()` goes in `src/workspace_status.rs` with a
   test over every `DEFINITIONS` key.
3. **One test,** `tooltips_say_one_short_thing`, in the `app/src/ui` tests. It
   runs the pure text functions and checks each result: 4 words or fewer, no
   `·`, no newline, and within `Limit::Tooltip`. The functions are:
   - `short_name()` for every `DEFINITIONS` key, plus the check, slot-wait,
     queued and interruption cases from ruling 3;
   - `overlap_tooltip`;
   - the project and review tooltip functions that replace `project_hint` and
     `TaskReview::hint`;
   - `check_hint`;
   - `restart_tooltip`;
   - `settings_control`;
   - the merge capsule hints;
   - `profile_delete_reason`;
   - `file_tooltip`, the one helper that turns a path into its file name for
     I3, I5 and X1, which must return no `/`;
   - `spec_task_tooltip` (P6), which must drop `: <title>` when the name is
     the title.

   The same test also scans the `.rs` files under `app/src` for
   `.tooltip(format!(` and `managed_tooltip(format!(`. Those are where
   multi-fact tooltips came from. Tooltips that need a value build it in a
   named helper that this test checks, so none of them call `format!` inside
   `.tooltip(`. For example, X6 uses `port_chips::open_label(port)` for
   `Open localhost:3000`. `Name` text, `<name> (<id>)` and P6's
   `<name> (<id>): <title>` are exempt from the word count. They are checked
   for the newline, and their clipped part for the limit.

This guard leaves out a ban on digits, because `Open localhost:3000` and
`(t438)` need them. It also doesn't add a lint for gpui `Button::tooltip`
string literals. The rule in `app/DESIGN.md` and review cover those.

### Design and spec lines to rewrite

The implementing agent rewrites these lines to match the approved tables:

| Line | Says today | Becomes |
|---|---|---|
| `app/DESIGN.md:17` | "Waiting N min" in the tooltip | `Waiting for you`; the label keeps the minutes |
| `app/DESIGN.md:83` | Full titles stay in tooltips | Full titles, capped at the tooltip limit |
| `app/DESIGN.md:105` | The Check tab tooltip explains Ctrl-C | It names the result only |
| `app/DESIGN.md:117` | Retry tooltip: the reason followed by "· click to retry" | `Retry merge`; the Report shows the reason |
| `app/DESIGN.md:124` | Auto-merge adds "Merges automatically when ready" to the tooltip detail | Status tooltips have no detail |
| `app/DESIGN.md`, `app/src/workspace_report/SPEC.md` | "Merges when ready · click to cancel" | `Cancel merge` |
| `app/DESIGN.md:157` | Tooltip counts summarize the queue | No counts |
| `app/DESIGN.md:254` | Status tooltips use the daemon's name and explanation | `short_name()` only |
| `app/DESIGN.md:259`–`:260` | The conflict mark's tooltip still includes "Waiting for check" | `Merge conflict` only |
| `app/DESIGN.md:287` | The Run tooltip names the command and URLs | `Run app` or `Stop app`; the command is the Run commands menu's muted heading (Q2f) |
| `app/DESIGN.md:445`–`:446` | Open on main shows the commit it came from | `Open on main`; the header shows muted `branch @ sha` for settled files (Q2a) |
| `app/DESIGN.md:485` | Reloaded appears in the Copy path tooltip | `Copy path`; the header shows muted `Reloaded` for two seconds (Q2b) |
| `app/DESIGN.md:561` | Completed-step summaries belong in tooltips | The step title; summaries live in the Report |
| `app/DESIGN.md:596` | Workspace rows name the phase in their tooltip | `<name> (<id>)` (settled) |
| `app/DESIGN.md:600`, `:603`, `:854` | Review tooltips name the reviewer, profile, block reason and full summary | The review state only |
| `app/DESIGN.md:625` | The native tag tooltip includes the config path | `Native, read only`; View (read only) has `Copy path` and `Reveal in Finder` beside the path |
| `app/DESIGN.md:791` | Tab tooltips keep the title, status and working directory | The tab title. The tab menu gives the working directory and shows the terminal title as a muted heading (Q2e). |
| `app/DESIGN.md:441`, `:466` | File tab menu actions | Plan tabs also get `Copy path` and `Reveal in Finder` for the selected document (Q1) |
| `app/DESIGN.md:910`, `app/src/ui/specs/SPEC.md:39` | Spec row tooltip and label show the full path | The title; the preview shows the path, with `Open in editor`, `Copy path` and `Reveal in Finder` |
| `app/DESIGN.md:924`–`:925` | Tooltip content other than tree hints can wrap | Every tooltip is one line; only `Name` wraps |
| `app/DESIGN.md:1072`–`:1075` | Hibernate finished has a count and a target-list tooltip | `Hibernate idle agents`; the names are in the confirm popover or the row text, as approved (Q2d) |
| `app/DESIGN.md:1156` | "3 memory notes" tooltip | `Memory notes`; the label keeps the count |
| `app/DESIGN.md:1296` | "N agents are working" | `Agents are working` |
| `app/DESIGN.md:1334`, `app/src/settings/SPEC.md:169` | The time tooltip has the absolute date and time | No time tooltip; the settled Report's settlement line shows the exact time (Q2c) |
| `app/DESIGN.md:1555` | The overlap tooltip names the peer, path, line, files and notice time | `Merge conflict`; detail in the Overlap tab |
| `app/DESIGN.md:1565` | Badges use the parent's tooltip so multi-line context wraps | No multi-line context |
| `app/DESIGN.md:1611` | Daemon detail is in accessible labels and the status tooltip | Daemon detail is in the Report only |

## Coordination

- **overlap-tab** owns `app/src/workspace_report/overlaps.rs` and the conflict
  menu (R3, S3). This task doesn't edit them. R3's tooltip removal goes to
  overlap-tab, or waits until it merges.
- **id-in-tooltip** owns `workspace_tooltip` and the Merge row tooltip (S4,
  M2). This task changes only the glyph (S5), so it stops using
  `TooltipText::Workspace`. P6's `spec_task_tooltip` calls
  `workspace_tooltip` without changing it, so P6 lands after id-in-tooltip
  merges.
- **t437** owns the Specs activity dot (P1).
- Tests that check today's text and need updating include:
  - `app/src/ui/specs/spec_tree.rs` (`spec_row_tooltip`, `review.hint`,
    `step_hint`);
  - `app/src/ui/status_marks/tests.rs` (`TooltipText::Workspace` and
    `Project`);
  - `app/src/ui/workspace_ui.rs` (agent tooltip, and the
    `open_status_tooltip_follows_every_status…` test);
  - `app/src/notifications.rs` (`body == description()`);
  - `app/src/workspace_report/merge_ui.rs` (`click to retry`);
  - `app/src/file_viewer/snapshot.rs` and `header.rs`;
  - `app/src/settings/pages/projects/tests.rs`;
  - `app/src/settings/settled.rs`;
  - `app/src/settings/pages/profiles.rs`;
  - `app/src/ui/specs/specs_panel.rs` (`memory notes`);
  - `app/src/ui/files_panel.rs` (the Merge tab label);
  - `app/src/ui/window_chrome.rs`;
  - `app/src/monitor.rs` (the bulk tooltip and `bulk_tip_pause`);
  - `app/src/ui/tab_menu.rs` and the `context_menus_have_one_panel…` test in
    `app/src/ui/workspace_ui.rs` (plan tab and shell tab menu items);
  - `app/src/ui/run_controls.rs` (Run commands menu items);
  - `app/src/ui/specs/spec_preview.rs` (header buttons);
  - `app/src/workspace_report/summary.rs` (the settlement line).
- The fixtures that capture tooltips (`TREADLE_FIXTURE_COLLISION_TOOLTIP` and
  `TREADLE_FIXTURE_MERGE_TOOLTIP`) need their expected text updated.

## Implementation steps

These are on the board. Step 9 is new and runs after step 6.

| Step | Work |
|---|---|
| 4 | `short_text::clip` with its four limits, and `WorkspaceStatus::short_name()`, with unit tests |
| 5 | One-line tooltips: reshape `TooltipText` and `LiveTooltip`, then apply the sidebar, Specs and title bar rows. P6 waits for id-in-tooltip. |
| 6 | Apply the Merge tab, Report, terminals, inspector, file viewer and Settings rows |
| 9 | Add the approved path actions (the **Add** rows: spec preview, plan tab menu, native profile) and the approved Q2 places (file viewer header text, shell tab and Run menu headings, the settlement line, the Hibernate finished list) |
| 7 | Cap document and agent text in rows, notifications, the status bar and menus through `short_text::clip` |
| 8 | The `tooltips_say_one_short_thing` guard, the `app/DESIGN.md` and SPEC.md rewrites, tests and fixtures, then `treadle check` |

Step 9 adds buttons, menu items and, if approved, a confirm popover. Those go
beyond tooltip text, which Scope covers, so approving this plan is the
allowance for them. They stay in `app/src/`, inside module-app.
