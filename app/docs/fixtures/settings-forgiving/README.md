# Forgiving Settings fixtures

Captured in disposable native fixtures on 2026-10-29 through Treadle's
computer-use CLI. The user's real settings were not changed.

| Capture | Verified behavior |
| --- | --- |
| [Font picker](terminal-font.png) | Search, per-family previews, selected check, scrolling and upward placement |
| [Review picker](review-menu.png) | Group spacing, profile names, source column and selected check |
| [Review search](review-search.png) | Query narrows profiles while preserving their source group |
| [Custom model](model-custom.png) | One combobox with a `Use "…"` row |
| [Short Select](approval-select.png) | Compact approval enum with a selected check |
| [Hover and description](profile-hover-description.png) | Full trigger hover fill; larger description with space from the dividers |
| [Grouped steppers](number-steppers.png) | Joined minus, editable value and plus; units outside the outline |
| [Minimum window](minimum-window.png) | Controls and wrapped descriptions fit at 720×560 |
| [Config recovery](config-recovery.png) | One error banner, retained values and scoped restore action |

The native restore action was clicked after corrupting only the fixture's
project config. It restored the exact saved bytes, preserved the malformed
bytes in `config.json.broken-<timestamp>`, and cleared the banner. Unit tests
also cover recovery after restart and migration cleanup with an exact backup.
Hand-ordered global and project files retain all untouched formatting and key
order after a scoped UI edit.

Validation:

- CLI: 251 unit tests and 32 integration tests passed; one existing test ignored.
- Config tests were rechecked after final semantic validation and cross-scope
  reviewer repairs: 37 passed, including both new regressions.
- App: 287 unit tests and two protocol tests passed.
- After deferring font discovery until Terminal opens, all 56 Settings tests
  passed again. A native Review fixture finished its settings reads in 36ms.
- Picker keyboard tests passed again after the final formatting changes:
  arrows, Enter, Escape, disabled items, type-ahead, search focus and custom values.
- Release app build and both Rust formatting checks passed, with no compiler warnings.
- Native Escape dismissal keeps Settings open. At the minimum size there is no
  horizontal overflow; longer row descriptions wrap beside the controls.

Design gate:

- Hard gate PASS: native captures show working controls, readable text, focus
  and selected states, no clipped layout at minimum size; restore and keyboard
  behavior were exercised. No new assets or unsupported claims.
- Purpose gate PASS: outlines group editable values; muted source labels explain
  scope; the selection tint and check identify the active choice.
- Liveliness PASS: existing Settings direction, ENERGY 1 / RHYTHM 1 / MOTION 1;
  shared workbench palette, compact rows and structural spacing retained.
- Craftsmanship PASS: release build and tests pass; the user-requested hover fill,
  textarea spacing, picker formatting and joined steppers were checked natively.

The sandboxed release build required writable Zig caches and a writable temporary
directory in Ghostty's generated build-output script. This build-only adjustment
is outside tracked product source.
