---
id: app-terminals
type: submodule-design
title: Terminals
parent: module-app
paths: ["app/src/terminal_pane.rs", "app/src/terminal_input.rs", "app/src/terminal_path.rs", "app/src/terminal_preferences.rs", "app/src/snapshot.rs", "app/src/terminal_copy_tests.rs", "app/src/terminal_pane_interaction_tests.rs", "app/src/panes.rs", "app/src/tab_actions.rs", "app/src/ui/terminal_panel.rs", "app/src/ui/terminal_panel_dim_tests.rs", "app/src/ui/terminal_panel_shell_tests.rs", "app/src/ui/pane_ui.rs", "app/src/ui/tab_menu.rs", "app/src/ui/tab_menu/", "app/src/ui/run_controls.rs", "app/src/ui/port_chips.rs", "app/docs/input-investigation.md"]
status: draft
---

## Responsibility

Own native terminal panes, panel tabs/splits, input, preferences and saved-grid
snapshot replay. Display Core's terminal streams and frozen previews.

## Owned files

Paths are repository-relative; this spec also owns its own document.

- `app/src/terminal_pane.rs`, `app/src/terminal_input.rs`,
  `app/src/terminal_path.rs`: terminal engine, input and path interactions.
- `app/src/terminal_preferences.rs`, `app/src/snapshot.rs`: preferences
  and saved-grid replay.
- `app/src/terminal_copy_tests.rs`, `app/src/terminal_pane_interaction_tests.rs`:
  terminal interaction coverage.
- `app/src/panes.rs`, `app/src/tab_actions.rs`: split layout and tab actions.
- `app/src/ui/terminal_panel.rs`, `app/src/ui/terminal_panel_dim_tests.rs`,
  `app/src/ui/terminal_panel_shell_tests.rs`: panel rendering and tests.
- `app/src/ui/pane_ui.rs`, `app/src/ui/tab_menu.rs`, `app/src/ui/tab_menu/`,
  `app/src/ui/run_controls.rs`, `app/src/ui/port_chips.rs`: panes, menus,
  run controls and shell listener links.
- `app/docs/input-investigation.md`: terminal behavior reference.

## Interfaces

Workspaces sidebar supplies selected sessions and tab memory. App transport
carries input/streams; Settings supplies terminal preferences. Core Terminals
owns PTYs, history and the shared snapshot/color sources compiled by the app.

## Invariants

- Preserve engines across selection/frozen state with stable geometry and
  ordered replay. A guest never borrows its owner's saved preview.
- Cold previews read the shared `TREADLE2` envelope even if its native model
  format is unknown or its model is corrupt. Format 0 names ghostty-vt 0.8.0;
  the portable VT screen and history remain usable without that model.
  Fit uses Ghostty at the saved grid before resizing to the pane, discards
  generated events and replaces only the final screen. Original replay and
  scrollback stay before it, and buffered live output stays after it. The app
  uses Ghostty for both cold fitting and terminal rendering.
- Saved content stays read-only until explicit typing or Wake resumes the
  recorded session. Selection, copy, scrolling and protocol replies do not wake.
- Core owns process lifecycle and terminal query replies; viewer engines do
  not create a second process or responder policy.
- Keep pending, exited, missing-snapshot and stream errors visible while
  preserving terminal content and bounded replay.
