# Default's Overview tab

Task t642, module `app-workspaces`. Plan for approval.

Today Default opens to the empty page: the wordmark, the New workspace and
project-folder cards, and shortcut hints. Nothing on it shows how the project
is doing. Only the window-level Home page does that, through
`app/src/ui/home/summary.rs` (`Summary`, `Need`) and the rows in
`app/src/ui/home.rs` and `app/src/ui/home/focused.rs`.

This plan gives Default a pinned **Overview** tab. It reuses Home's summary and
rows and keeps Default's two cards below the status.

## What the Overview shows

The page uses the empty page's frame: 24px outer padding, a 540px maximum
content width and vertical scrolling. Content starts at the top instead of
being centred, because it can now be long. From top to bottom:

1. **Caption**: `<project folder> · <branch>` in the existing 12px MUTED caption
   style, the same text Default's empty page shows today.
2. **Counts**: `N working · N needs you · N ready to merge`, from
   `Summary::counts()` as on Home.
3. **Needs you** (section heading): one row per need, oldest first, sorted by
   `(since, source)`. Each row has the status glyph, the workspace name, the
   one-line detail and the compact age (`workspaces::need_age`). When the list
   is empty it says `Nothing needs you.`, as Home does.
4. **Workspaces** (section heading): every unsettled workspace except Default,
   in snapshot order, as on Home. Each row has the workspace icon with its
   activity dot, the name, the short status name (`WorkspaceStatus::short_name`)
   and the needs glyph when the workspace needs you. When there are none it
   says `No other workspaces.`
5. **Default's cards**: New workspace and Work in the project folder, rendered
   exactly as on today's Default and plain-folder empty pages (same sizes,
   focus, labels and actions).
6. **Shortcut hints**: New shell (⌘T) and Settings (⌘,).

Everything comes from `Project::state`, the same snapshot the sidebar renders,
so the Overview updates on the same polls as the sidebar. Settled workspaces are
left out of both lists.

**Default never lists itself.** The Overview drops needs whose workspace is
`root`, and Default is not a row under Workspaces. The `needs you` count is
taken from the filtered list, so the count and the list always agree. Agents
hosted in Default keep their marks on their own tabs. The separate core task
`default-notices-not-needs` stops the false `Needs you` on Default's own row.

### Clicks

- A workspace row calls `Project::select(&workspace)`, the same call the sidebar
  row makes.
- A need row calls `Project::select(&workspace)` and then
  `Project::select_tab(&source)`. This is the same pair that Home's
  `open_home_workspace` runs inside the project, so the need opens where it is
  answered.
- The cards keep their current handlers (`open_workspace_form` and the
  agent-choice buttons).

## The tab

All of this goes in `app/src/workspace_tabs.rs`, which this module owns.

- **Kind and id.** Add `Kind::Overview`. The tab id is `overview:root`, so it
  matches the `report:<workspace>` form and can't clash with task or shell ids.
  The title is `Overview`.
- **Only Default.** Add `WorkspaceTabs::sync_overview(default: bool)`, which
  mirrors `sync_report`. `Project::sync_workspace_ui` calls it with
  `owner.id == "root"` for every owner. Other workspaces never get the tab, and
  the method removes it if one ever appears there. It pushes the tab directly
  instead of using `add_file`, because `add_file` sets `selected` and would take
  the selection back on every poll.
- **First.** `sync_overview` runs before `sync_agents`. The sort key in
  `sync_agents` ranks the Overview before agents (Overview 0, agents 1, the rest
  2), so the tab stays first after every poll and every new agent or shell.
- **Pinned.** `Tab::pinned()` also returns true for `Kind::Overview`. Existing
  checks then cover everything:
  - `WorkspaceTabs::remove` ignores pinned tabs;
  - `tab_actions::close_state` returns `Closing`, so bulk close skips it;
  - `close_tab` in `commands.rs` returns early, so ⌘W does nothing;
  - the tab bar hides the close button, and `tab_menu.rs:532` disables Close.

  `tab_actions.rs` and `tab_menu.rs` need no edits; tests will prove it.
- **Selected on open.** When nothing was remembered, `fix_selection` picks the
  first non-check tab, which is now the Overview. A remembered tab survives
  through `WorkspaceTabs::selected` and the saved pane layout (`reconcile` keeps
  the active tab). This adds no new persistence. An older saved layout that has
  no Overview gains the tab on the first sync and keeps its active tab.
- **Tab label.** The icon is the existing House mark, which is Default's row
  icon (DESIGN Status marks). The tooltip and accessible label say `Overview`.
  It has no close button and no status dot.
- **Grid view.** The grid shows only agent and shell tabs
  (`project.rs:398`), so it is unchanged.

### Routing and focus

- **Rendering.** `terminal_panel.rs` already renders the empty page when the
  active tab has no terminal session. That branch keeps the tab bar and the
  command-error banner, which the project-folder card's launches need. The test
  in that branch changes from `self.empty_variant_for(workspace).is_some()` to an
  owned, pane-aware helper in `empty_workspace.rs`. The helper returns Default
  or Folder when the pane's active tab is the Overview, and otherwise keeps
  today's answer. Deciding per pane keeps a split layout right: an agent tab
  that is still connecting in another pane keeps its `Connecting…` text. For
  `root`, `empty_workspace` then renders the Overview page, which lives in
  `app/src/ui/default_overview.rs` and holds the cards.
- **Empty-page rules.** `empty_workspace::variant` ignores the Overview tab when
  it checks whether a workspace is empty. Default with only its Overview open is
  still `Variant::Default` (or `Folder`). `focus_empty_page` therefore still
  focuses the first card when ⌘W closes Default's last other tab, as DESIGN's
  Empty states require. Other workspaces keep the current rules.
- **Plain folders.** A plain-folder project's Default gets the Overview too. Its
  cards stay exactly as the Folder page renders them today.

## Reusing Home without changing it

- **`home/summary.rs`.** `Summary`, `Need`, `Summary::new` and
  `Summary::counts` widen from `pub(super)` to `pub(in crate::ui)`. Their logic
  does not change. The Overview calls `Summary::new(state, None)` and does not
  read `digest`.
- **Need row.** The row layout inside `Attach::home_needs` (glyph, title,
  detail, age) moves to a pure builder in `home/summary.rs`. It takes the `Need`
  and an optional project-name prefix: Home passes the project name, and the
  Overview passes none. Home keeps its `TreeButton` wrapper, its id
  `home-need-{project}-{source}`, its accessibility label and its listener, so
  what Home renders stays byte-for-byte the same.
- **Workspace row.** In `home/focused.rs`, the code that works out the projected
  task, status and badge, and builds the icon, name, status and glyph line,
  becomes a pure builder. It takes the task, the state, the tree activity and
  the status text. Home passes `status.name` and keeps its ids
  (`home-workspace-row-…`, `home-workspace-…`, `home-report-…`), its Report
  button and its listeners. The Overview passes `short_name()` and has no Report
  button.
- **Proof that Home is unchanged.** The existing `app/src/ui/home/tests.rs` and
  `home/summary.rs` tests pass without edits. Step 3 adds one check that Home's
  need and workspace rows keep their ids and labels.

If the lead declines the `home.rs` edits, the fallback still reuses `Summary`
and `Need`. The Overview then builds its own rows from `Need` data with the same
tokens, which needs only the visibility lines below.

## Tooltips, tokens and DESIGN

- The Overview tab's tooltip says `Overview`. Row text has no tooltips. The age
  keeps its existing `Waiting for you`.
- Task text arrives already clipped by `short_text::clip(.., Limit::Row)` in
  `Summary`. Workspace names in Overview rows are clipped the same way. The page
  shows no paths, so the project path from Home's card is not used.
- The page uses only existing tokens: `section_heading`, `note`, `truncated`,
  `PANEL`, `HOVER`, `ACCENT` focus, `ROW`, and `SPACE_1/2/3`. Hover sits on the
  outer row element. There are no new colours, badges or icons.
- `app/DESIGN.md` gains one short paragraph under Empty states describing the
  Overview.

## Decisions for approval

Each of these is my proposal. Change any of them when you approve.

1. **No digest.** "Since you last looked" needs Home's visit baseline, which
   lives at window level (`Attach`) and not in `Project`. Without it,
   `Summary::new(state, None)` would list every past outcome as new. The
   Overview shows counts, needs and workspaces only.
2. **No wordmark, no ⌘W hint.** The muted `treadle` wordmark is dropped, and the
   caption becomes the first line. `Close tab (⌘W)` is left out of the hints
   because the Overview can't be closed. Other workspaces' empty pages keep all
   three hints.
3. **Default is not a row** and its own needs are not listed (see above).
4. **No Report button on Overview rows.** Clicking a row selects the workspace,
   and the Report stays in that workspace. One click target per row.
5. **House icon** and the tooltip `Overview` for the tab.

## Files

Owned by this task: `app/src/workspace_tabs.rs`, `app/src/ui/empty_workspace.rs`,
the new `app/src/ui/default_overview.rs` (declared from `empty_workspace.rs`
with `#[path]`, so `ui/mod.rs` is untouched), and this document.

Shared, as the task allows:
- `app/src/ui/workspace_ui.rs`: the `sync_overview` call in
  `sync_workspace_ui`, and the tab label's icon and tooltip;
- `app/src/ui/home/summary.rs` and `app/src/ui/home/focused.rs`: visibility and
  the pure row builders only;
- `app/DESIGN.md`: one paragraph;
- `app/src/ui/pane_ui.rs` and `app/src/tab_actions.rs`: tests only, with no
  production edits expected.

**Allowances requested.** These files are outside the task's Scope, and the
change can't be built without them:

| File | Module | Edit |
|---|---|---|
| `app/src/ui/terminal_panel.rs` | app-terminals | One line: the empty-page test in `terminal_pane` calls the pane-aware helper. |
| `app/src/ui/project.rs` | app-projects | Add `TabKind::Overview` to the non-terminal kinds in `open_terminal` (about L506 and the exhaustive `match` at about L600). Without it the new variant won't compile. |
| `app/src/ui/project_window.rs` | app-projects | `mod home;` becomes `pub(super) mod home;`, so `ui` can reach the summary. |
| `app/src/ui/home.rs` | app-projects | `mod summary` becomes `pub(in crate::ui)`, and `home_needs` calls the extracted need-row builder. |

Other modules' tests that assume Default has no tabs (for example in
`tab_menu/`, `terminal_panel_*_tests.rs` or `specs/changes_panel.rs`) may need
one-line updates. I will name each one and ask before editing it.

iPhone, the daemon, migrations and repair code are out of scope.

## Tests

Step 2 (`workspace_tabs.rs`, `workspace_ui.rs`, `tab_actions.rs`):
- `sync_overview(true)` adds a pinned Overview first. It stays first after
  `sync_agents` adds agents and shells, and `remove` can't close it.
- With nothing remembered, the Overview is selected. A remembered agent or shell
  selection survives later syncs.
- `sync_overview(false)` never adds the tab. In a project-level test,
  `sync_workspace_ui` gives only `root` an Overview.
- `close_state` returns `Closing` for the Overview, and a bulk close plan
  leaves it open.
- `variant` still returns `Default` or `Folder` for root with only the Overview
  open, and `None` once another tab is open (an extended
  `page_variant_depends_on_open_tabs_and_workspace_kind`).

Step 3 (`default_overview.rs`, gpui tests):
- Needs are listed oldest first. Settled workspaces and Default are left out,
  and the needs count matches the list.
- Workspace rows show every unsettled non-Default workspace, each with its short
  status name.
- Clicking a workspace row selects that workspace. Clicking a need selects the
  workspace and its source tab.
- `empty-new-workspace` and `empty-project-folder` render below the status
  sections.
- Home's scoped view is unchanged: the existing Home tests, plus the row id and
  label check above.

## Steps

1. This plan.
2. Add the pinned Overview tab to Default with its selection and empty-page
   rules, and their tests. One commit.
3. Render the status and needs from Home's summary with the Default cards below,
   extract the Home row builders, write the DESIGN paragraph, and add the tests.
   One commit.
4. Run `treadle check` once on the committed tree and record the result.
