# Home fixture review

Home follows `app/DESIGN.md`: ENERGY 1 / RHYTHM 1 / MOTION 1. System type and
flat PANEL cards preserve the workbench hierarchy. The Settings capsule geometry
keeps project scope distinct from the sidebar's project selection. SPACE_3
padding groups each project's identity, counts and digest. Status ink is reserved
for canonical status marks; a house identifies the requested Home destination.
Paths use JetBrains Mono because they identify filesystem locations.

The native fixture uses three isolated projects and an isolated HOME. No vendor
agent is launched. The Home tests also exercise empty projects, cross-project
attention ordering, focused navigation, Scratch's connection gate and agent
chooser cancellation, and per-project visit persistence.

Focused verification:

```sh
cargo test --manifest-path app/Cargo.toml --offline ui::project_window::home
```

Result: 7 passed, including the 720px single-column reflow check. The earlier
release run passed all 6 tests present before that extra layout check.
`git diff --check` also passed.

Fixture build and launch:

```sh
mkdir -p /private/tmp/t345-home-fixture
'/Applications/Treadle.app/Contents/MacOS/treadle' cua launch \
  "$PWD/app/target/release/treadle-app" \
  --build 'cargo build --offline && cd app && cargo build --release --offline' \
  --env "TREADLE_BIN=$PWD/target/debug/treadle" -- \
  --fixture /private/tmp/t345-home-fixture --screen workspace --projects 3
```

Contrast was calculated from the app's sRGB tokens. MUTED on PANEL is 7.66:1;
MUTED on HOVER is 5.77:1. Focused rows use HOVER and an ACCENT outline rather
than a solid SELECTED fill, so their secondary text stays above 4.5:1. Selected
scope labels use TEXT, which measures 8.46:1 on SELECTED.

## Inspected captures

The captured fixture window is 1441 × 920px. All captures were opened and
inspected. The source changes after capture add only the narrow-window test.

| Capture | Ruling |
| --- | --- |
| [All projects](all-projects.png) | Three quiet cards fit across the center. Names, middle-shortened paths, counts and digests stay inside their cards. Home is above the projects. The combined Needs you list scrolls within the center. |
| [Focused project](focused-project.png) | The selected capsule, digest, Open project, eight active workspace rows, status marks, Report links and project-scoped Needs you use the existing hierarchy. Settled history stays in the ordinary project view. |
| [Keyboard focus](keyboard-focus.png) | Tab produces the visible ACCENT outline on All projects. Two more Tabs and Enter selected sample-app in the live fixture. |
| [Scratch card](scratch-card.png) | The card is reachable at the end of All projects. Both actions fit; the hovered Needs you row includes its trailing age. |
| [Scratch agent chooser](scratch-agent-chooser.png) | The installed-agent chooser fits above the connected Scratch shell. Cancel dismisses it. No vendor agent was started. |

The live Report action opened the requested workspace report. Open project
returned to the project's ordinary view. Scratch's New terminal created the
isolated `home/.treadle/scratch` folder and opened Shell 1. Its `/api/state`
reported `git: false` and one root shell. New agent reused that project and
opened the chooser; `projects.json` still contained exactly the three fixture
projects plus Scratch. The persisted visit file retained three separate
project timestamps. The fixture was closed with `treadle cua close 18047`, which
confirmed that pid was reaped.

## Design gate

Hard gate:

- R-02 PASS: Home copy uses direct labels and ordinary punctuation; source scan has no em dash.
- R-03 PASS: 1441px captures contain the layout; the 720px native test verifies one-column cards remain within the window.
- R-17 PASS: counts come from the same daemon snapshots as the sidebar; the summary tests reject unverified readiness.
- R-18 PASS: the page contains project data and actions, with explicitly requested fixture data in these captures.
- R-23 PASS: the task specifies Home, project cards, Needs you and Scratch; existing house and agent assets are reused.
- R-24 PASS: card, scope, workspace and report navigation have live destinations, verified by native tests and live input.
- R-25 PASS: Home text uses the contrast pairs measured above; focus keeps secondary text on HOVER.
- R-26 PASS: the seven focused tests cover navigation, connection gating and chooser cancellation; live input also opened the report and Scratch shell.
- R-27 PASS: Home renders empty, loading, unavailable and reconnecting states; the empty-project native test verifies its actions remain present.
- R-28 PASS: every section serves the requested project overview or Scratch flow.
- R-32 PASS: live Tab and Enter changed scope, with the focus outline retained in the capture.
- R-33 PASS: the feature is implemented in the Rust UI source and its ordinary event handlers.
- R-34 PASS: the existing workbench theme and shared components supply every rendered state.
- R-35 PASS: the app was built and run in the isolated fixture; controls were checked by native tests and the live actions recorded above.
- R-36 PASS: status text reports daemon facts; there are no security, performance or customer claims.
- R-37 PASS: `app/DESIGN.md` supplies the direction and the declared 1/1/1 dials.
- R-38 PASS: screenshots are explicitly identified as disposable fixture data.

Purpose gate:

- R-01 PASS: existing opaque workbench surfaces keep the project data prominent.
- R-04 PASS: House identifies Home; branch and agent icons retain their existing meanings.
- R-06 PASS: system UI text preserves workbench readability; JetBrains Mono identifies paths.
- R-07 PASS: the existing background keeps the activity and action sections legible.
- R-08 PASS: controls use the requested action names, including Open project and New terminal.
- R-09 PASS: counts remain plain secondary text; canonical status marks carry state.
- R-10 PASS: existing opaque PANEL and BACKGROUND surfaces preserve the workbench material.
- R-12 PASS: flat bordered cards group each project's identity and activity.
- R-13 PASS: the existing ACCENT focus outline identifies keyboard position.
- R-14 PASS: parallel project cards have equal importance; Needs you is a list and Scratch is a separate final card.
- R-19 PASS: immediate selection and hover feedback follow MOTION 1.
- R-22 PASS: project data and the existing icons supply the visual content.

Liveliness:

- Dials PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 match the native captures.
- Focal point PASS: scope selection leads the overview; the focused digest leads the project view.
- Whitespace PASS: section spacing separates summaries, active workspaces, needs and Scratch.
- Accent PASS: ACCENT identifies focus and canonical status ink identifies attention.
- Identity PASS: shared workbench rows, branch marks and monospaced paths repeat the app's established visual language.
- Design read PASS: the work was explicitly framed as a compact operational workbench before implementation.

Craftsmanship and consistency:

- C-1 PASS: the opening paragraph records the reasons for material, layout, type, spacing, cards and icons.
- C-2 PASS: the documented native tests and live actions exercise the feature's destinations and state changes.
- C-3 PASS: all four content groups come directly from the task's requested information and actions.
- C-4 PASS: native captures, the narrow-window test, keyboard input and empty-state test verify the supported Mac layout.
- C-5 PASS: summary values come from daemon state; synthetic data is labeled as fixture evidence.
- R-05 PASS: the overview follows the requested project, attention and Scratch hierarchy.
- R-11 PASS: cards and rows use ROW_RADIUS; the secondary scope control uses the existing capsule style.
- R-15 PASS: actions name their concrete destination or operation.
- R-16 PASS: the interface uses project and workspace vocabulary from the existing app.
- R-20 PASS: canonical status marks and ordinary project navigation keep this part of the Treadle workbench.
- R-21 PASS: the existing dark workbench direction remains consistent across the inspected screens.
- R-29 PASS: all ink and surfaces come from existing theme roles.
- R-30 PASS: the task's existing design contract provides the visual direction.
- R-31 PASS: the documented choices serve hierarchy, readability, navigation or state meaning.
