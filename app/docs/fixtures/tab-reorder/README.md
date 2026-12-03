# Tab reorder

Task t770 lets you reorder tabs. Drag a tab over any tab strip, or use the tab
menu's Move Left and Move Right. Once a workspace has been reordered, its order
survives refreshes and restarts. New tabs join at the right end.

## Fixture

The app and CLI were both debug builds at `a28e5318`, launched in the isolated
`--fixture` project. [`scene.py`](scene.py) adds three shells to Fixture
workspace through `POST /api/tasks/workspace/shells`. They show up as Build,
Tests and Logs, in the default order.

```sh
cargo build --offline
(cd app && cargo build --offline)
root=/private/tmp/t770-tab-reorder
mkdir -p "$root" && : > "$root/tab-menu"
'/Applications/Treadle.app/Contents/MacOS/treadle' cua launch "$PWD/app/target/debug/treadle-app" \
  --env "TREADLE_BIN=$PWD/target/debug/treadle" \
  --env "TREADLE_FIXTURE_TAB_MENU=$root/tab-menu" -- \
  --fixture "$root" --screen workspace
python3 -I app/docs/fixtures/tab-reorder/scene.py "$root"
```

Background input can't open a GPUI context menu. To open one, write a tab id
(`workspace.2` is Tests) to the `TREADLE_FIXTURE_TAB_MENU` file. That tab's
menu opens on the next render, and it opens again each time the file changes.
The hook only works in fixture runs. Menu rows were pressed through AX. There
was no foreground input, and the fixture was closed with `treadle cua close`.

## Captures

All four are 1440 × 920 native captures of the fixture window.

- [Tab menu](tab-menu.png): the menu for Tests, the middle tab. Move Left and
  Move Right open the group that holds Move to New Pane Right and Down. Both
  are enabled, and neither has a shortcut.
- [Menu on the last tab](tab-menu-last.png): on Logs, Move Right is disabled
  because Logs is at the end of the strip. Close to the Right is disabled too.
- [Strip after the move](strip-after-move.png): Move Left was pressed twice on
  Logs, so the strip reads Logs, Build, Tests, with Logs selected. The Projects
  shell rows follow the same order, since they come from the workspace's tabs.
- [A new tab appends](new-tab-appends.png): a fourth shell, Deploy, created
  through the daemon after the reorder. It joins at the right end, and Logs,
  Build and Tests keep their places.

## Drag coverage (no capture)

The lead waived the drag captures on 2026-11-07. Background `cua drag` doesn't
start a GPUI tab drag (one attempt left the strip unchanged), and foreground
input was declined. These GPUI tests cover the drag path instead:

- `ui::pane_ui::tests::dragging_a_tab_over_a_strip_drops_it_at_the_nearest_gap`
  renders the panes and drags with gpui-kit's pointer helper. Dragging `a.2`
  onto the left edge of `a` gives `a.2 a a.1`. Dragging into
  the other pane's strip, before `a.1`, gives `a.2 a.1`, and the workspace
  order becomes `a a.2 a.1`. Dropping on the right edge of the terminal area
  still splits off a new pane, and no marker stays behind after a drop.
- `ui::pane_ui::tests::a_reordered_strip_holds_through_reselection_new_tabs_and_a_restart`
  covers a reorder that survives selecting another workspace and coming back,
  a new shell that appends at the end, and a restart from the serialized layout.
- `panes::tests`, `workspace_tabs::tests`, `ui::tab_menu::order_tests` and
  `project_store::tests::a_reordered_tab_order_survives_save_and_restore`
  cover gap inserts within a pane and across panes, the kept order, Overview
  staying first, Move Left/Right at the ends, and save and restore.

The marker is a 2 px `ACCENT` line at the gap nearest the pointer. It's drawn
in `Project::strip_tab` and shows only while a drag is active.
