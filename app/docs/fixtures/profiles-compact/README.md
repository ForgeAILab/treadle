# Compact profile rows

Isolated fixture captures for task t92:

- [Treadle Profiles](profiles-global.png): global rows and the native catalog.
- [Project Profiles](profiles-project.png): Global, Project, Overridden here and
  Native tags, with the three scope operations in the same column.
- [Native section](native-section.png): the read-only row and its reserved slots.
- [Delete confirmation](delete-confirm.png): the 64px confirmation grows leftward
  while the switch stays aligned.
- [Native tooltip](native-tooltip.png): the tag exposes its config path.
- [Configure tooltip](configure-tooltip.png): the icon's action remains named
  on hover.

The default Settings captures are 901 by 750 logical points. Accessibility
frames measured five rows at 55px, including their separators, and Configure
buttons at 28 by 28px in one aligned column. The name and source share the first
line; the recipe, approval and description share the second. The Native row has
no path line. Long metadata elides within the available width.

## Verification

- Root `cargo test --offline`: 288 passed, one existing ignored test, zero
  compiler warnings.
- App `cargo test --offline`, invoked by `bash app/scripts/test.sh`: 291 unit
  tests and two terminal tests passed, zero compiler warnings. The wrapper's
  final process-leak inspection could not run because this sandbox denies
  process listing (`pgrep` exited 3); that inspection is not claimed as passed.
- App `cargo build --release --offline`, run from `app/` with a writable Zig
  cache: passed. Both crates' formatting and `git diff --check` passed.
- Rendered profile tests check row heights, fixed slots, stable accessibility
  labels and search anchors, a disabled legacy-referenced profile, Enter/Space
  activation, and Escape, outside-click, row-blur and four-second cancellation.
- Live CUA checks opened Configure and the native detail page, verified the
  native config path, overrode a global profile and opened its editor, reset an
  override, moved a project profile to global, and toggled a native profile off
  and on. Each write was checked against the isolated fixture daemon.
- A single live trash activation preserved the profile. CUA's restoration of
  the previous app's focus cancelled confirmation; two activations in the same
  focus session removed the global entry. The rendered tests exercise the
  confirmation and its cancellation paths without that focus restoration.

## Design review

- Hard gate PASS: rendered keyboard tests cover focus, activation and cancel;
  live checks verify the existing actions; captures show contained two-line
  text. The task explicitly specifies the metadata em dash and 28px controls.
- Purpose PASS: source tags communicate scope, fixed slots align operations,
  and each glyph depicts its operation. The compiled `trash` substitutes for
  `trash-2`, as documented in DESIGN.md.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 follows the existing workbench;
  section rules and spacing organize the catalog, with the existing accent for
  selection and enabled switches.
- Craftsmanship PASS: existing semantic colors, type, source surfaces and error
  slots remain in use. Fixture content is explicitly sample data. Full suites
  and the live action checks provide the functional evidence above.
