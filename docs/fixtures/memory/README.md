# Memory review fixture

The disposable fixture seeds two project notes in `fixture-app` and two user
notes: a tab preference and a sample tools directory. All content is labeled
as fixture data. It starts on the Memory inspector with no agent processes.

Build the daemon and native app, create a temporary directory, then launch:

```sh
mkdir -p /tmp/treadle-memory-review
treadle cua launch /absolute/path/to/app/target/debug/treadle-app \
  --env TREADLE_BIN=/absolute/path/to/target/debug/treadle -- \
  --fixture /tmp/treadle-memory-review --screen memory --projects 1
```

Capture Project, User, a search for `tabs`, and the Add note form. Click a note
to inspect the read-only center tab, then Edit and Cancel. Retire and Promote
operate only on disposable fixture notes. Close the fixture with
`treadle cua close <pid>` after inspection.

The t165 capture attempt on 2026-10-30 launched successfully. Screenshot capture
returned `window capture failed; check Screen Recording permission for
Treadle.app and reopen Treadle`. AX also could not match the fixture window.
**Visual check skipped: no Screen Recording permission.** No screenshots or
visual pass are claimed. The fixture was closed and its supervisor stopped
the disposable daemon.

Headless coverage is in
`ui::memory_panel::tests::scopes_search_center_tabs_and_add_form_keep_details_out_of_rows`:
Project/User filtering, search, center tabs, edit validation and add cancellation.
Inspector geometry is covered at the 240px minimum by the existing tab test.
The root tests cover concurrent agent events, user-layer writes across projects,
index-only/offline search, recall bounds, tracking exclusions and promotion.

Design decisions follow `app/DESIGN.md`: existing colors and type preserve the
workbench; grouped two-line rows keep knowledge scannable; center tabs keep
details out of lists; notification bubbles separate note counts from progress.
ENERGY 1 / RHYTHM 1 / MOTION 1.

The visual delivery gate remains pending the permission-dependent capture.
The implemented controls and states are exercised by the headless interaction
test; no rendered-layout, contrast or pixel-fidelity pass is inferred from it.
