# Remote access with Treadle TLS

Task t314, 2026-11-01. The native page uses the daemon's read-only numeric
origin, availability and pinned self-probe. The QR encodes the complete daemon
payload, including `tls_spki_sha256`.

All captures come from disposable `cua launch` fixtures. Addresses, machine IDs
and pairing material are synthetic, from the shared `docs/mobile/` fixtures.
No user window, Tailscale configuration or live remote server was used.

## Capture setup

From the worktree root, with an existing `/private/tmp/t314-remote-review`
directory:

```sh
'/Applications/Treadle.app/Contents/MacOS/treadle' cua launch \
  "$PWD/app/target/debug/treadle-app" \
  --build 'cargo build --offline && cd app && cargo build --offline' \
  --env "TREADLE_BIN=$PWD/target/debug/treadle" \
  --env TREADLE_FIXTURE_REMOTE_DISCONNECTED=1 -- \
  --fixture /private/tmp/t314-remote-review \
  --screen settings --page remote --remote-state unverified
```

Capture the launched process's Settings window with `cua screenshot --window`.
Omit `TREADLE_FIXTURE_REMOTE_DISCONNECTED` for the unverified fixture; its
Verify connection and Pair iPhone controls advance through the other states.
Close every launched fixture with `cua close` after inspection.

## Inspected captures

| Capture | Ruling |
| --- | --- |
| [Tailscale not connected](tailscale-not-connected.png) | Access remains on. No address is invented; port 57420 is visible. Copy, Verify connection and Pair iPhone are disabled. Labels, row alignment and help fit within the 901 × 750 Settings window. |
| [Not verified](not-verified.png) | The daemon's numeric origin and port fit beside Copy. Status remains muted and pairing disabled before the probe. There is no origin input, Save button or Serve command. |
| [Available](available.png) | Verify connection changes the fixture's observed state to green Available and enables Pair iPhone. The address and section alignment remain stable. |
| [Pairing QR](pairing-qr.png) | Pair iPhone displays the daemon payload as a 207 × 207 QR with its white quiet zone. Scan help, countdown and Cancel are visible without clipping; later sections continue in the existing scroll area. |

The live fixture actions Verify connection, Pair iPhone and Cancel each returned
`rung: ax`, `verification: ax_tree`, `verified: true`. Both launched processes
were closed through `cua close` after their capture sessions.

## Native verification

`cd app && cargo test --offline remote::`: **12 passed** against D2's canonical
TLS fixtures. The tests exercise enabling without an origin, the daemon probe
requests, Not verified and Available labels, copying only the returned origin,
pairing QR payload/pin, expiry and navigation cleanup, pending confirmation and
denial, device revocation, retry reads and failed confirmed-state writes.

The page retains the existing Settings rows, Switch, buttons, inline errors,
semantic colors and spacing. ENERGY 1 / RHYTHM 1 / MOTION 1 follows
`app/DESIGN.md`: the access switch is the focal control; section rules group
connection, pairing, devices and recent actions. No new visual tokens or
decorative assets are introduced.

## UI delivery gate

- Hard gate PASS: four inspected captures have no escaped text or clipped
  connection/pairing controls; the displayed address and QR use canonical
  synthetic fixtures, and native tests verify pending, empty and error states.
- Purpose gate PASS: existing rows separate observed connection facts from
  actions; green is reserved for fresh daemon verification. No decorative
  technique or new visual token was added.
- Liveliness PASS: the declared 1/1/1 dials, access switch focal point, section
  spacing and existing workbench typography match all four captures.
- Craftsmanship PASS: 12 native tests verify control behavior and exact QR
  contents; live AX actions confirm verification, QR creation and cancellation.
  The page retains the existing keyboard-capable Switch and Button components.
