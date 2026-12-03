# Settings scope navigation

Native window captures from the isolated fixture. The default fixture opens
`treadle` and `sample-app`; each daemon has its own lifetime supervisor.
All captures use the existing Settings palette, type, spacing and controls.
Fixtures activate once on launch so hover and keyboard focus remain visible
when the computer-use input helper restores the previous foreground app.

| Capture | Check |
| --- | --- |
| `all-projects-review.png` | Global Review breadcrumb, selected global segment and the four page groups. |
| `project-monitor.png` | Project Monitor breadcrumb and selected project segment. |
| `project-picker-two.png` | Both open projects in the plain Select menu. |
| `project-permissions.png` | App-only page in project scope with “Applies to all projects” under the title. |
| `project-name-one.png` | One project shows its name without a picker chevron. |
| `project-combobox-six.png` | Six projects use the shared searchable Combobox. |
| `project-combobox-filtered.png` | Typing the exact name `project-6` keeps that project as the sole result. |
| `project-combobox-selected.png` | Enter selects the filtered project's endpoint and keeps Monitor open. |
| `projects.png` | Projects replaces Connection and retains the daemon/config-file content. |
| `project-permissions-minimum.png` | A 740×579 window keeps the scope control, title, note and permission rows aligned; the sidebar scrolls. |
| `scope-keyboard-focus.png` | Tab from search focuses All projects with a visible accent outline. |
| `scope-picker-keyboard.png` | Tab then Enter opens the project picker; Escape dismisses it and keeps the current page. |
| [All selected, project hovered (4×)](all-selected-project-hover-scope-4x.png) | All projects selected; the hovered project half has one full-height hover fill. |
| [Project selected, All projects hovered (4×)](project-selected-all-hover-scope-4x.png) | Project selected; All projects has the same full-height hover shape. |
| [Project keyboard focus (4×)](project-keyboard-focus-scope-4x.png) | Keyboard focus outlines the entire project half. |
| [Project menu open (4×)](project-menu-open-scope-4x.png) | Opening the menu retains the selected project's single blue pill. |

Files ending in `-scope-4x.png` are nearest-neighbor crops of the corresponding
native captures. The one-, two- and six-project crops verify equal segment
geometry, label baselines and centered project/chevron groups. The open Select
and Combobox crops also include the popup to verify its left edge aligns with
the project half. Native accessibility frames place both 16px label boxes at
y=86 within the 28px scope control at y=80; the project trigger and menu both
start at x=112. The selected segment has an even 2px inset and a 24px height.

Glyph measurements in all four state crops: All projects has bounds y=68–116
and center y=92 at 4×; treadle has bounds y=68–108 and center y=88. The crop
origin is native y=72, so the centers are native y=95 and y=94: a 1px difference.
The boxes use half-open bounds and mean RGB > 120 in text-only regions; the
chevron is excluded. Both labels have the same baseline and 16px line box;
the descender in “projects” accounts for its taller glyph box.
The 2,392 solid blue fill and glyph pixels in the selected project half are
identical with its menu closed and open; the comparison excludes antialiased
outer corners. [Measurement data](scope-measurements.json) records each crop.

Build the CLI and app, then launch through the installed CLI:

```sh
cargo build --offline
(cd app && cargo build --release --offline)
fixture_dir=$(mktemp -d /tmp/treadle-scopes.XXXXXX)
app_pid=$('/Applications/Treadle.app/Contents/MacOS/treadle' cua launch \
  "$PWD/app/target/release/treadle-app" \
  --env "TREADLE_BIN=$PWD/target/debug/treadle" -- \
  --fixture "$fixture_dir" --screen settings --page all-projects/review)
```

Use `--page monitor`, `permissions` or `projects` for project scope. Use
`--projects 1` or `--projects 6` for the picker thresholds; the default is two.
Capture the process's window titled Settings, then close that fixture with
`treadle cua close "$app_pid"`. Never capture the main workbench as Settings
evidence.

Tests exercise scope selection without moving the workspace, current-scope
profile search, stable `Profiles/<id>` anchors, retained page/scroll position,
global/project PATCH routing and file isolation, and the 0/1/2/6-project states.
The Combobox keyboard test types `project-6`, checks its sole highlighted result,
then confirms that Enter selects its endpoint.
Scope picker tests also cover pointer selection, type-ahead, Space confirmation,
Escape, Tab dismissal and retaining trigger focus across scope changes.
Override markers and per-scope Reset for the other overridable pages belong to
the subsequent overrides task.

Validation: root `cargo test --offline` passed 288 tests; app `cargo test
--offline` passed 295 unit tests and 2 integration tests, with zero compiler
warnings. The offline release build passed. The app test script's final
process-leak inspection could not run because this worker's sandbox denies
process listing; its Cargo suites passed. Every captured fixture was closed
through `cua close`, and `cua close --all` reported no remaining task-owned apps.

Native input verified All projects/project switching, selecting the current
project from the menu without moving Monitor, opening the picker with Tab/Enter,
dismissing it with Escape, filtering and selecting `project-6`, and reopening the
Settings window from the project window. Visual review checked all captures for labels,
alignment, clipping and the 1/2/6-project control variants.

Design verification:

- Hard gate PASS: the new scope controls navigate real pages and scopes; unit
  tests and native input cover selection and file routing, including no projects.
  Captures show normal controls and bounded navigation geometry.
- Purpose gate PASS: the existing palette, system type, spacing and control
  primitives keep navigation consistent; Projects uses the existing folder icon
  to identify project folders. No decorative assets or motion were introduced.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 follows DESIGN.md, with the page
  title as the focal point, groups separated by whitespace and selection tint
  identifying the active destination.
- Quality locks PASS: the documented native design system governs each capture;
  labels fit at default and narrow sizes, and search anchors keep one page id
  across scopes. The screenshots contain actual disposable fixture state.
