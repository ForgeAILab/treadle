# Compact iPhone evidence

Captured on an iPhone 16 Pro simulator with iOS 18.6, using the checked-in mobile contract fixtures. Standard text size is Dynamic Type Large. The before and after views use the same fixture selection and viewport. No physical device was used.

| Screen | Before light | After light | Before dark | After dark |
|---|---|---|---|---|
| Board | [Before light](before/t443-before-board-light.png) | [After light](after/t443-after-board-light.png) | [Before dark](before/t443-before-board-dark.png) | [After dark](after/t443-after-board-dark.png) |
| Needs you | [Before light](before/t443-before-needs-light.png) | [After light](after/t443-after-needs-light.png) | [Before dark](before/t443-before-needs-dark.png) | [After dark](after/t443-after-needs-dark.png) |
| Merge | [Before light](before/t443-before-merge-light.png) | [After light](after/t443-after-merge-light.png) | [Before dark](before/t443-before-merge-dark.png) | [After dark](after/t443-after-merge-dark.png) |
| Workspace detail | [Before light](before/t443-before-workspace-light.png) | [After light](after/t443-after-workspace-light.png) | [Before dark](before/t443-before-workspace-dark.png) | [After dark](after/t443-after-workspace-dark.png) |

The after Board fits all nine Fixture Alpha workspaces. Each row has a title and one status line; prompts and daemon details stay in the workspace screen. Standard rows measure 44 points at 320- and 390-point widths and grow at accessibility3.

[Mac marks, light](after/t443-after-icons-light.png) and [Mac marks, dark](after/t443-after-icons-dark.png) show the bundled agent logos, active and quiet badge dots, attention marks, waiting-check Clock, merged check and settled mark.

The screenshot harness is `CompactScreenTests`. `I2ScreenTests` also exercised approval, merge, permission, reply, document switching, loading, error and cached states in both appearances at accessibility3. `CompactLayoutTests` verifies capped previews and preservation of the full Unicode source, including content beyond the visible preview. `BoardLargeTextTests` verifies that multi-megabyte files and patches remain paged off the main thread.

An XCTest UI probe switched Needs you, Merge and Board in both appearances, opened Workspace status from its text preview and returned to the workspace. The probe uses the normal `--fixtures` app launch; it does not submit decisions.

| Running app | Light | Dark |
|---|---|---|
| Needs you with tabs | [Light](after/t443-after-tabs-needs-light.png) | [Dark](after/t443-after-tabs-needs-dark.png) |
| Board with tabs | [Light](after/t443-after-tabs-board-light.png) | [Dark](after/t443-after-tabs-board-dark.png) |
| Merge with tabs | [Light](after/t443-after-tabs-merge-light.png) | [Dark](after/t443-after-tabs-merge-dark.png) |
| Full text after tapping | [Light](after/t443-after-full-text-light.png) | [Dark](after/t443-after-full-text-dark.png) |

Workspace harness captures explicitly set sample Codex and Claude identities on
the detail read. The app's normal fixture mode has no CLI identity field, so its
unknown agents correctly retain Terminal until a real identity is read.
The committed-tree project check result is recorded by Treadle step 6.

The existing UI regression cases also verify native context-menu actions,
terminal-picker selection and Home's remembered-update announcement. Menu items
keep standard SwiftUI `Label` types with Lucide image assets, and the remembered
state remains available to VoiceOver without adding a third visual row line.

## Design gate

- PASS, hard gate: app-owned text has no added em dashes or invented claims; fixtures are labeled Sample data. Compact row and Unicode tests, native UI navigation, both-theme captures and explicit loading/error/cached state tests passed. Native controls retain focus, disabled and pending behavior.
- PASS, purpose: every icon matches its Mac row or the documented closest navigation action. Flat lists, adaptive ink, smaller system type, full-row touch targets and bounded previews serve the supervising-work flow. New text links open their full source; no unrelated navigation or decoration was added.
- PASS, liveliness: ENERGY 1 / RHYTHM 1 / MOTION 1 follows the existing design. Workspace titles and pending decisions lead; row structure repeats consistently; blue identifies actions, while semantic marks identify activity and attention.
- PASS, craftsmanship: full source text remains available on tap; unknown identity uses Terminal; only explicit daemon state can show activity or verified merge/check marks. All 32 corresponding Mac table rules are checked directly, all 37 template vectors load, bundled notices are readable, and small status inks exceed 4.5:1 on plain and grouped surfaces in light and dark.
