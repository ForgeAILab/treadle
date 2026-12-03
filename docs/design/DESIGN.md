# Treadle Design System: redesign reference

These are static HTML reference pages that GPUI workers copy into `app/src`.
- Every value comes from `tokens.css`, whose names mirror `app/src/theme.rs`. The comment after each value names its Rust constant, and an app test fails when the two differ.
- The primitives are in `components.css`. `components.html` shows their states. The app builds them in `app/src/ui/kit/`, and the fixture's `--screen components` renders that sheet for comparison with `out/components.png`.
- Run `./render.sh <page>.html` to render a page to `out/<page>.png`, at the app's real window sizes.
- The review that motivated these decisions, and its screenshots of the current app, stay in the research notes outside the repository.
- Pages:
  - `main-*.html` use `chrome-main.js` (one shared board) and `main.css`.
  - `settings-*.html` use `chrome-settings.js` (one nav table) and `settings.css`.
  - `NOTES-main.md` and `NOTES-settings.md` list the departures from §8 and the local tokens and primitives proposed for promotion into `tokens.css` and `components.css`. They aren't merged yet.
- `out/` holds every render.

## 1. Atmosphere and identity

A quiet control room for one person supervising many agents.
- The look stays the current dark one.
- What changes: **one way to say each thing.** One status mark per state, one row anatomy, one control column in Settings, and one list on Overview.
- **The signature is the attention order.** What needs you is always first, carries its question and its age, and can be acted on in place.
- Everything else recedes into muted text.

## 2. Color

The palette is `tokens.css` (Surfaces, Text, Status). Tokens marked `add` there are new; the rest match `theme.rs` exactly.
- **Depth is tonal.** From darkest to lightest: `--background` (content), `--panel` (sidebars, inspector, Settings nav), `--field`, `--tab-bar` (title bar), then `--hover`, `--selected` and `--chrome`.
- **Accent** marks interactive or selected things only: focus rings, on switches, the active tab underline, links and the primary button. Never decoration.
- **Status colors carry meaning:**
  - amber: needs you;
  - red: failed or stopped;
  - green: passed, ready or added;
  - accent: working.
- `--claude` is used only for the Claude agent glyph.
- **No raw hex in pages.** If a page needs a color, add a token to `tokens.css` first and list it here.

## 3. Typography

| Role | Size and weight | Token |
|---|---|---|
| Page title | 18 / 500, line 24 | `--text-page-title` |
| Section heading | 13 / 600, sans | `--text-section` |
| UI text | 13 / 400 | `--text-ui` |
| Secondary, descriptions | 12 / 400, muted | `--text-small` |
| Meta, ages, group labels | 11 | `--text-detail` |
| Stat value | 20 / 500 | `--text-stat` |

- The UI font is the system font. Mono (`--font-mono`) is for code, paths, branches, commands and terminal text **only**.
- **Section headings are sans.** The current monospace Settings headings ("Workflow", "Check commands") are a defect.
- Numbers that change (counts, ages, steppers) use `tabular-nums`.

## 4. Spacing and layout

- **Spacing:** a 4px base (`--space-*`). Rows are 28px, icon buttons and segments 24px, fields 28px, the title bar 34px, the status bar 28px and tabs 32px.
- **Main window, 1440 × 920:**
  - title bar;
  - left sidebar, 250px (`--project-width`);
  - center;
  - right inspector, 380px (`--inspector-width`);
  - status bar.
- **Settings window, 900 × 750:** a 226px nav and content with 32px padding. Every control sits in **one right-hand column 220px wide** (`--settings-control`); steppers are 88px with the unit inside.
- **Reading width** is at most 680px (`--body-max`) for report and overview content.

## 5. Components (see `components.css`; states in `components.html`)

- **Row** (`.row`): tree, list, nav and menu items.
  - Anatomy: lead (disclosure, mark or icon) · label (flexes and truncates first) · trail (age, count).
  - Trail order: icons (check wait, overlap, needs-you) come before the count, so the `n/m` count is always rightmost and counts line up down the list.
  - States: hover covers the whole row (`--hover`); selected is a fill (`--selected`), not an outline; keyboard focus is a 1px inset accent ring; dim uses muted text.
  - The trail shows an **age only on needs-you rows, and only at 1 minute or more**. It never shows `0m`.
- **Status mark** (`.mark`): one 14px slot with the app's existing glyphs.

  | Class | Glyph | Meaning |
  |---|---|---|
  | `mark-needs` | half circle | blocked on you |
  | `mark-held` | circle-alert | merge held |
  | `mark-failed` | triangle-alert | failed |
  | `mark-working` | loader | working |
  | `mark-ready` | circle-check | ready or done |
  | `mark-idle` | dashed circle | draft or queued |

  - `.is-seen` is the quieter form (t317): full strength means unseen.
  - **Never add a badge.** The reason ("Plan ready", "Changes requested") is text: on the Overview row, in the tooltip and in the title chip.
- **Button** (`.btn`): secondary by default, with `.btn-primary` (one per view, for the main action), `.btn-ghost`, `.btn-danger`, `.btn-sm` and `.btn-link`.
  - States: hover, active, focus ring and disabled.
- **Icon button** (`.icon-btn`): 24px; muted until hover; `.is-on` for an active dock toggle.
- **Switch** (`.switch`): a 28×16 capsule for every on/off setting. Accent when on.
- **Fields:**
  - `.field` (select, input, search);
  - `.stepper` (−, value, unit, +);
  - `.textarea` (mono, for path lists).
  - States: hover, focus, error, disabled.
- **Segmented** (`.segmented`): the scope switch, List/Tree and the report sub-tabs.
- **Tabs** (`.tabs` `.tab`): inspector tabs use an accent underline; editor tabs (`.tab-editor`) use a background fill.
- **Chip** (`.chip`, plus accent, amber, green and red variants): 18px. Used for state names and scope labels. Keep chips to one or two words.
- **Setting row** (`.setting`): name plus a 12px description on the left, the control on the right.
  - An override is a 6px accent dot before the name, plus a reset icon that shows on hover. Don't use the "Overridden here" chip.
- **Menu and tooltip:** `--popover` with `--shadow-float`.
  - Menus, dropdowns and popovers use the select's radius (`--radius-control`), never larger. Menu rows use `--radius-row`.
  - **Agent hover card** (`app/src/ui/glance.rs`): the tooltip surface at the tooltip's 320px width, shown after the pointer rests 400 ms on an agent row, agent tab or Overview row, and gone when it leaves.
    - Line 1: the agent glyph · the chat title the agent set (else the agent's name), truncating first · the status word in its status ink.
    - Body: the agent's latest words, up to three lines at the small size in muted ink; mono at the detail size only when they are screen lines.
    - Footer: faint detail text, `updated 2m ago`, then `waiting 4m` when the agent needs you (from 1 minute on, never `0m`); a hibernated agent's saved screen says `hibernated`.
    - No spinner and no placeholder: until the words arrive the card shows the last ones it had, or only line 1. It asks for them when it opens and again every 5 s while open, never from the board poll.
- **Callout** (`.callout`): a single inline notice, amber or red, used for "needs you" detail and errors.
- **Empty state** (`.empty-line`): one muted line. Never a full section for "nothing here".

## 6. Motion

- 120ms for micro changes (hover, switch, press) and 200ms for panels, both with `--ease`.
- Only `opacity` and `transform` animate. The working mark may rotate slowly.
- Nothing moves on its own when the human isn't acting. No auto-advance, no attention-grabbing pulses.

## 7. Depth and surface

- **Tonal shift plus 1px `--border` rules.** Shadows only on floating layers (menus, tooltips, popovers).
- **No cards for list content.** Cards (`.card`) are reserved for distinct choices, such as the start options.

## 8. Screen decisions (the redesign)

### Decisions the user can veto
These change behavior or structure, not just style:
1. **Delivery** merges into Notifications, and **Safety** (the yolo switch) merges into Profiles as an Approval section. Both stop being pages.
2. **Permissions** is renamed **Computer use**.
3. Five nav icons change so no two pages share one: Memory, Agent skills, Profiles, Workspaces and Remote access.
4. **Overview drops the second "Workspaces" list.** Each workspace appears once, in its tier.
5. **The sidebar selection becomes a fill** instead of an outline.
6. **Settings shows a page's sections in the nav** only for the selected page, and only when it has three or more.
7. **The "Overridden here" chip becomes a dot plus a reset icon**, with one summary line per page.
8. **Ages show only on needs-you rows, at 1 minute or more.**
9. **The connection text disappears while connected** (a green dot with a tooltip) and becomes `Server stopped · Start server` when stopped.
10. **The report's "Worth a look" lists only flagged items:** failed checks, blocking review findings and conflicting overlaps. Changed files leave this list (they're in the header's diffstat). This changes `worth_items` and the app-report SPEC.
11. **Profiles expand in place** instead of opening a breadcrumb sub-page. Delete and "Move to All projects" go in the editor footer.
12. **Settled tasks lists one row per settled workspace**, not one per task.
13. **Settings search shows every hit across pages** with live controls, grouped by page. Today it opens the best-matching page.
14. **"Edit config.json" shows only on pages backed by config keys.**
15. **The override summary reads `N settings override All projects`.** A key can be set in the project at the same value it inherits, so "differ" isn't true in every case.
16. **The Home (scratch) project stays first and keeps `house`.** Default rows and the Overview tab use `folder-root`.
17. **Settings sections are regrouped where a page's only section repeated its title:**
    - Review: Reviewers / After a verdict.
    - Monitor: Agents / Hibernation.
    - Notifications: Task events / Delivery.
    - Remote access: Connection merged into Access.

### User decision, 2026-11-06: Sub-agents are not sidebar rows
- Sub-agents (and any future workflow fan-out) never get rows in the sidebar or Monitor; that's too many agents to manage.
- If the feature comes back, a leader's Sub-agents live in one **collection tab** on the leader's workspace, opened on demand. See `.treadle/tasks/later/sub-agent-collection.md`.
- Until then the feature is parked (t699).

### Product rules (from the user; these override taste)
- One daemon-computed status. Every surface shows the same state words and the same mark.
- Show only verified status.
- Compact rows and short words.
- Change an existing icon rather than add one.
- Hover covers the whole row.
- Secondary switches are capsules.
- Nothing auto-advances.

### Main window
- **Title bar.**
  - Content: traffic lights · `project › workspace` · a state chip (for example `Plan ready`).
  - Show the branch only when it differs from `treadle/<workspace>`; otherwise it goes in the tooltip.
  - Right side:
    - Connected: a quiet green dot with the tooltip "Server connected".
    - Stopped: red text `Server stopped 21:27` and a **Start server** button (t697).
- **Left sidebar.**
  - Projects (folder icon, name, amber dot if anything needs you) → Default (house), then workspace rows (mark · name · age · `n/m` steps), then a collapsed **Settled** row with its count.
  - Names get the width.
- **Overview** (selecting a project or Default):
  - Header `treadle · main` and one summary line: `4 need you · 1 ready to merge · 2 working`.
  - **One list, grouped by tier, each workspace once:**
    - **Needs you**, oldest first. Each row has the mark, the name, the reason and question in one muted line, the age, and one **Open** button.
      - Approving happens on the plan view after reading it, never from the list.
    - **Ready to merge.**
    - **Working.**
    - **Drafts and idle.**
  - There's no second "Workspaces" list.
  - **Start**, at the bottom: one row with **New workspace** and "Work in the project folder" plus compact agent buttons (Claude, Codex, Smith, Grok, pi, Shell). These are buttons with full-contrast labels, not uneven cards.
- **Workspace with an agent running:** an editor tab strip (agent tab active), then the terminal (mono, `--background`).
  - When the agent needs you, a one-line callout sits above the terminal: the question, its age and the option buttons.
- **Empty workspace** (no agent yet): workspace name and branch, then **Start an agent**: compact buttons with the icon plus a full-contrast label, then shortcuts (`.kbd`).
- **Report:** sub-tabs Summary, Agents, Commits and Files (segmented); a header with the state chip and actions; then sections.
  - Any empty section is one muted line under its heading.
  - "Since you last looked" (t320) comes first when the workspace is unseen.
- **Plan view** scrolls as one page: the approval switch, document switcher, plan, steps, pickers and the Approve / Send back actions scroll together, with no fixed top or bottom bar.
- **Right inspector:**
  - Tabs: Specs, Files, Merge (with a dot when the merge queue needs you).
  - **Changes** is a collapsible section at the bottom with the same 32px header style. When there are no changes, it collapses to one header row reading `Changes · none`.
  - Tooltips appear only on hover; nothing is pinned open.
- **Status bar.**
  - Left: the sidebar toggle, then `4 need you · 2 running`.
  - Right: `Checks: 1 running` only when nonzero, then the dock toggles.
  - Don't repeat the waiting count in two places.

### Settings
- **Scope switch** at the top of the nav: `All projects | <project> ▾`.
- **Nav groups and pages**, with each icon unique:

  | Group | Page | Icon | Merges in | Scope |
  |---|---|---|---|---|
  | GENERAL | Projects | `folder` | machine server, open projects, global config, quit behavior | All projects only |
  | GENERAL | Notifications | `bell` | task events, hold while typing, **Send test notification** (from Delivery) | |
  | GENERAL | Terminal | `square-terminal` | | All projects only |
  | GENERAL | Remote access | `smartphone` | | All projects only |
  | GENERAL | Computer use | `mouse-pointer-click` | renamed from Permissions | All projects only |
  | GENERAL | Agent skills | `puzzle` | | All projects only |
  | AGENTS | Profiles | `bot` | **Approval** section with the yolo switch (from Safety) | |
  | AGENTS | Review | `check-check` | | |
  | AGENTS | Monitor | `activity` | | |
  | AGENTS | Memory | `brain` | | |
  | WORKSPACES | Workspaces | `git-branch` | | |
  | WORKSPACES | Merge | `git-merge` | | |
  | WORKSPACES | Settled tasks | `archive` | | project only |

  Delivery and Safety no longer exist as pages.
- **Nav children:** only the **selected** page lists its sections, and only when it has three or more.
- **Page header:** breadcrumb, then title. **Edit config.json** is a quiet ghost button.
  - When the project scope overrides anything on the page, show one line under the title: `3 settings differ from All projects · Reset all`. Each overridden row gets the dot and a reset icon.
- **Rows:** name and description left, control right, and every control in the 220px column. Steppers have the unit inside. Text inputs and selects are 220px wide.
- **Lists inside Settings** (check commands, profiles, devices, memory notes) are rows with a summary and a trailing edit or ellipsis. Editing expands the row in place. **Add** is a small secondary button under the list.
- **Copy is plain language.** No raw errors: "Not supported yet" with the detail in a tooltip. Hide controls that can't act (no Copy without an address).
