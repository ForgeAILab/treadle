---
id: module-app
type: module-design
title: App
parent: architecture
status: active
---

## Responsibility

The primary Treadle interface: the native GPUI app with Ghostty-backed
terminals. Own startup, shared rendering/transport, native menus and composition
of the areas below. [DESIGN.md](DESIGN.md) records its UI code map and behavior.

| Feature | Spec |
| --- | --- |
| Windows and projects | [SPEC.md](src/ui/project_window/SPEC.md) |
| Workspaces sidebar | [app-workspaces.md](../docs/modules/app-workspaces.md) |
| Terminals | [app-terminals.md](../docs/modules/app-terminals.md) |
| Workspace report and Merge tab | [SPEC.md](src/workspace_report/SPEC.md) |
| Specs and Changes | [SPEC.md](src/ui/specs/SPEC.md) |
| Settings | [SPEC.md](src/settings/SPEC.md) |
| Sessions | [SPEC.md](src/monitor/SPEC.md) |
| Notifications | [SPEC.md](src/notifications/SPEC.md) |

## Owned files

Paths are repository-relative. This module and its children assign every file
in `app/src/` exactly once; each spec owns itself. Shared use does not transfer
ownership, including the Core history source compiled by the app snapshot code.

- `app/src/main.rs`, `app/src/assets.rs`, `app/src/theme.rs`: startup and
  common assets/tokens.
- `app/src/daemon.rs`: HTTP data/commands, polling and terminal transport.
- `app/src/workbench.rs`, `app/src/menu_bar.rs`, `app/src/command_menu.rs`:
  shared project/Settings context, native menus, key bindings and menu icons.
- `app/src/tree_row.rs`, `app/src/ui/mod.rs`, `app/src/ui/test_support.rs`:
  common tree rows, root view/state/layout and test fixtures.
- `app/src/short_text.rs`, `app/src/ui/tooltip_tests.rs`: surface text limits
  and the short-tooltip regression guard.
- `app/src/ui/status_marks.rs`, `app/src/ui/status_marks/`: shared status-mark
  contract, native observation helpers and rendered matrix guard.
- `app/src/relative_time.rs`, `app/src/panel_widths.rs`,
  `app/src/ui/panel_resize.rs`: shared formatting and dock geometry.
- `app/src/file_data.rs`, `app/src/file_tree.rs`, `app/src/file_viewer.rs`,
  `app/src/file_viewer/`, `app/src/image_viewer.rs`, `app/src/ui/files_panel.rs`,
  `app/src/ui/file_tabs.rs`, `app/src/ui/diff_tab.rs`: shared file/image viewers,
  workspace-base diff tabs and Files inspector. Diff tabs reuse Report's diff
  view (side by side from 900 px, inline below) and are unique per workspace
  and path; Changes opens them by default,
  and changed Files rows offer Open changes. File clicks in Files and Shift-click
  in Changes continue to open file tabs.
- `app/src/evidence.rs`, `app/src/ui/memory_panel.rs`: evidence presentation
  and memory note views.
- `app/src/agent_cursor.rs`, `app/src/agent_cursor/`: agent pointer overlay,
  labels, native window tracking and fixtures.
- `app/src/fixture.rs`, `app/src/fixture/`, `app/src/transport_bench.rs`: isolated app fixtures
  and transport benchmark mode.
- `app/DESIGN.md`, `app/docs/accessibility.md`: shared design references.
- `app/src/ui/kit/`: the redesign's shared primitives (rows, status marks,
  buttons, switch, fields, segments, tabs, chips, headings, setting rows and
  content blocks) and the `--screen components` sheet. They wrap the gpui-cn
  control where gpui-cn has one. Values and states come from the approved
  reference in [docs/design/](../docs/design/DESIGN.md), whose `tokens.css` a
  theme test keeps equal to `theme.rs`. At the user's request every gpui-cn
  menu, select list and popover already takes the select's `CONTROL_RADIUS`,
  with `ROW_RADIUS` rows, through the theme's menu radii.

## Interfaces

Use Core's [HTTP/WebSocket contract](../docs/contract.md) through `daemon.rs`.
The project window routes selection to the workspaces, inspector and Sessions
views; the shared workbench context connects Settings and notification clicks.

## Build and test toolchains

- `gpui-cn` 0.8.0 and `gpui-kit` 0.8.1 provide Ghostty VT 0.8 and the default
  GPUI Fast backend. Tests enable `gpui-kit/test-support` and use the Kit facade
  so their types and macros follow the selected backend.
- `rust-toolchain.toml` pins Rust 1.99.1 with clippy and rustfmt. The root CLI
  stays unpinned: its builds pass on Rust 1.97.1 and 1.99.1.
- Ghostty requires Zig 0.17.x. `scripts/bundle-macos.sh` uses `ZIG` when set,
  otherwise `zig` on PATH, and rejects a missing or incompatible compiler
  before starting Cargo. See the [README](../README.md) for dependency fetching
  and bundle commands.

The [Ghostty 1.4 review](docs/ghostty-1.4.md) records the registry source diff,
clipboard-read policy, protocol regressions and pending native manual checks.

## Packaging

**Licenses.** `scripts/third-party-notices.py` generates Markdown offline from
both Cargo manifests' normal dependency graphs for `aarch64-apple-darwin`,
including package license expressions, deduplicated license and notice texts,
and Ghostty's license. `app/scripts/bundle-macos.sh` copies the repository's MIT
`LICENSE` and generates `THIRD_PARTY_NOTICES.md` in `Treadle.app/Contents/Resources/`
after the release builds and before signing. Missing license information,
licenses outside the allow-list, or a missing Ghostty license fail the bundle.

## Invariants

- Core owns board records and agent processes; App owns their presentation.
- Host-capable server updates use the daemon's canonical capability, phase and
  blockers. Busy compatible agents do not block handoff. Prepare/detach and
  verified lock release precede replacement launch; the app claims its lease and
  acknowledges reattachment before accepting completion. Reopen can finish the
  same pending transaction after launch or acknowledgement failure. Capability-
  absent servers retain the interrupting restart, and TCP attachments remain
  unmanaged. Later defers the whole machine and cancels a waiting/prepared cut;
  intentional Quit retains its existing explicit shutdown behavior.
- Update status uses the existing short status surface. Host/check/failure
  details open in a keyboard-dismissible native dialog; compatible actions say
  Update server, while the first-release fallback says Restart now and names
  interruption. Existing tokens and library focus states apply at compact sizes.
- Shell/Run panes page earlier history using the checkpoint's absolute
  `history_before` and each returned page cursor. The read-only archive view
  retains one page, returns to the memory view at its boundary, and stops at the
  oldest retained line without sending the endpoint's zero/latest sentinel.
  Agent tabs retain memory-only history. Passive viewers parse at the daemon's
  canonical grid and fit a display copy. Daemon-confirmed idle closure and lost
  control have distinct shell banners; loss never offers an implicit respawn.
- Network/process work leaves the UI thread. Poll results remain scoped to
  their project and selection.
- Keep shared visual tokens in `theme.rs` and native menus/key bindings in
  `menu_bar.rs`.
- The status bar shows running, waiting, needs-you, stuck and hibernated agent
  counts without a project-wide step total.
