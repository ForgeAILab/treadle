# Sessions memory

These native captures use the rebuilt app and Core daemon with real process
measurements. Three project snapshots share one server; its memory and host
memory are counted once. The seeded agents are stopped, so those groups show
measured zero. A disposable PTY host outside the fixture server's inventory
ensures the leftover line is exercised. Other live hosts can also contribute;
counts and RSS vary between runs.

## Captures and inspection

- [Dark header](header-dark.png) and [breakdown](breakdown-dark.png), 1440 × 920.
- [Aqua header](header-light.png) and [breakdown](breakdown-light.png), 960 × 640.
- [Dark focus](focus-dark.png) and [Aqua focus](focus-light.png), after Escape.
- [Dark keyboard reopening](keyboard-dark.png) and
  [Aqua keyboard reopening](keyboard-light.png), after Enter.

The app intentionally uses its established dark content palette under both
native appearances. `appearance.m` sets only the disposable process's AppKit
appearance to Aqua or Dark Aqua; Aqua also uses the compact window size.
No system appearance preference is changed. The launch log confirmed
`NSAppearanceNameAqua` and `NSAppearanceNameDarkAqua`.

Inspected the header, six breakdown lines and keyboard captures in both sizes.
The total remains one number, the popover fits the compact content area, and
the leftover warning stays muted beside its memory. No row changes or actions
are introduced. The existing table truncates columns at compact widths.

The [light receipts](interactions-light.json) and
[dark receipts](interactions-dark.json) retain native AX labels, bounds and
input delivery evidence. They verify accessible activation of the total,
Escape dismissal, return of focus, Enter and Space reopening, and the exact
warning explanation: `Left behind by tests or another Treadle home`.

## Reproduce

Build through Treadle's check-slot admission, then launch the app's isolated
fixture. Run from the task worktree with the installed CLI:

```sh
fixture_root=$(mktemp -d /private/tmp/sessions-usage.XXXXXX)
clang -dynamiclib -fobjc-arc -framework AppKit \
  app/docs/fixtures/sessions-usage/appearance.m -o "$fixture_root/appearance.dylib"
cli=/Applications/Treadle.app/Contents/MacOS/treadle
"$cli" cua launch "$PWD/app/target/debug/treadle-app" \
  --build 'cargo build --offline && cd app && cargo build --offline' \
  --env "TREADLE_BIN=$PWD/target/debug/treadle" \
  --env "DYLD_INSERT_LIBRARIES=$fixture_root/appearance.dylib" \
  --env TREADLE_USAGE_APPEARANCE=light -- \
  --fixture "$fixture_root" --screen workspace
```

Repeat with `TREADLE_USAGE_APPEARANCE=dark`. Wait for Connected with
`treadle cua wait --pid <pid> --text Connected` before running
`python3 app/docs/fixtures/sessions-usage/scene.py <pid> light` (or `dark`).
The driver captures only that task-launched window. It uses observed native
AX bounds to open Sessions and the AX action to activate the total.

If no leftovers exist, create one disposable host outside the fixture's home.
Use an empty private temporary directory, put 64 random hexadecimal characters
in its `credential` file with mode 0600, and run the built
`target/debug/treadle-pty-host --directory <directory> --machine <uuid> --host <uuid>`.
Wait for the server's ten-second usage cache to refresh. Stop only that host
after capture, and close each launched fixture with `treadle cua close <pid>`.

## Design gate

- Hard gate PASS: native accessible activation, Escape, Enter and Space work;
  compact captures fit; measurements come from the daemon; there are no dead
  controls or fabricated values.
- Purpose gate PASS: existing system type, spacing, ghost Button and popover
  tokens preserve the header hierarchy. The requested warning explains only
  the leftover group.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 follows the workbench. Session
  status remains the semantic accent; memory detail appears only on activation.
- Craft and accessibility PASS: both native appearances and compact width are
  captured; focus returns to the total. MUTED on POPOVER is 6.75:1 and MUTED on
  PANEL is 7.66:1, computed with the antislop contrast checker. The focused
  button keeps its dark surface: sampled focused text contrast is 7.50:1 and
  its existing outline has 3.81:1 non-text contrast.

`treadle check --focused` passed Core's 1,303 active unit tests, the app's 843
active tests, its separate performance test and daemon leak verification.
The final committed tree is also checked with the full `treadle check`.
