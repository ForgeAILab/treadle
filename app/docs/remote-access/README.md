# Remote access verification

t264, November 1, 2026. These are disposable Mac fixtures backed by the frozen
Remote v1 examples in `docs/mobile/`. They do not prove phone reachability or a
live Tailscale configuration. The normal app uses the real private-socket
management routes; only `--fixture ... --remote-state ...` starts the synthetic
management socket. No Tailscale settings or user projects were changed.

| State | CUA capture |
| --- | --- |
| Off, first setup and empty lists | [off.png](off.png) |
| Verified HTTPS and pairing available | [verified.png](verified.png) |
| Scannable QR, countdown and Cancel | [pairing.png](pairing.png) |
| Phone name, matching code, Pair and Deny | [confirm.png](confirm.png) |
| Device scope/times/Revoke and recent actions | [devices.png](devices.png) |

All five PNGs were opened and inspected. Settings is 900 × 750 logical points;
long pages scroll vertically. Captures target the launched fixture's Settings
window, including when covered by another fixture. Fixture processes were
closed with `treadle cua close --all` after inspection.

## Checks performed

- Native Remote tests: **9 passed**. These cover private socket routing without
  tenant headers, fresh verification, confirmed enable/address writes, failure
  rollback, QR expiry/page close, matching-code approval, Deny, armed revoke,
  bounded action metadata and retries preserving verified lists.
- Native terminal handoff tests: **2 passed**. A Unix WebSocket fixture proves
  Mac input reaches the daemon while a phone owns control, passive fits wait,
  and the latest Mac fit follows the daemon's Mac-control observation.
- Settings page tests: **10 passed**, including app-only navigation, adjacency
  to Projects, search aliases and shared page/scope tables.
- Settings search tests: **6 passed**. The generic connection query retains
  Projects; remote connection, Tailscale, HTTPS and iPhone select Remote access.
- The normal native app built successfully through `cua launch --build
  'cargo build --offline --manifest-path app/Cargo.toml --bin treadle-app'`.
  The sandboxed dependency build had a temporary-directory restriction; the
  managed native build succeeded without source workarounds.
- Actual CUA Accessibility reads exposed the QR, countdown, phone name,
  confirmation code and actions. Duplicate metadata node IDs found during
  inspection were fixed before the retained pairing/confirmation captures.
- ZXing decoded the displayed QR from `pairing.png` and verified exactly the
  five Remote v1 fields, version 1, the synthetic origin and a 43-character
  secret. The secret was not printed. This is a scanner check, not pairing
  with a real phone.
- `git diff --check` passed. The final committed-tree project check is recorded
  by Treadle separately.

Focused test filters are `remote::`, `daemon::tests::mac_`,
`settings::pages::tests` and `settings::search::tests`, using `cargo test --offline --manifest-path
app/Cargo.toml --bin treadle-app <filter>`.

To reproduce a screen, first create a temporary directory, then run:

```sh
'/Applications/Treadle.app/Contents/MacOS/treadle' cua launch \
  "$PWD/app/target/debug/treadle-app" \
  --env TREADLE_BIN=/Applications/Treadle.app/Contents/MacOS/treadle -- \
  --fixture /private/tmp/t264-example --screen settings --page remote \
  --remote-state confirm
```

Supported fixture states are `off`, `unverified`, `verified`, `pairing`,
`confirm`, `devices` and `error`. Select the returned process's Settings window
from `cua apps`, then use `cua ax --window <id>` and `cua screenshot --window
<id>`. QR and confirmation deadlines remain real 120-second deadlines.

## Delivery gate

The design follows `app/DESIGN.md`: ENERGY 1 / RHYTHM 1 / MOTION 1. Existing
settings rows, body type, spacing, switches and buttons provide the hierarchy;
green indicates a fresh daemon verification. The QR's black/white modules and
quiet zone serve scanner contrast.

| Rule | Result and evidence |
| --- | --- |
| R-01 | PASS: no new gradients or glows. |
| R-02 | PASS: added product copy has no em dashes. |
| R-03 | PASS: five native captures show contained content and vertical scrolling. |
| R-04 | PASS: navigation reuses the bundled Link glyph. |
| R-05 | PASS: sections follow access, connection, pairing, devices and actions. |
| R-06 | PASS: existing body/metadata type; monospace identifies the comparison code. |
| R-07 | PASS: no decorative background patterns. |
| R-08 | PASS: no decorative arrows. |
| R-09 | PASS: connection state is plain text. |
| R-10 | PASS: no added glass surfaces. |
| R-11 | PASS: existing Switch/Button radii. |
| R-12 | PASS: no new shadows. |
| R-13 | PASS: no new glows. |
| R-14 | PASS: compact rows display device/action records. |
| R-15 | PASS: Save, Copy, Verify HTTPS, Pair, Deny, Revoke and Retry name actions. |
| R-16 | PASS: product copy describes access and verification without marketing claims. |
| R-17 | PASS: no invented statistics. |
| R-18 | PASS: no testimonials. |
| R-19 | PASS: countdown explains expiry; no decorative animation. |
| R-20 | PASS: captures match the existing Treadle Settings language. |
| R-21 | PASS: uses the app's established theme. |
| R-22 | PASS: no added illustrations. |
| R-23 | PASS: navigation and QR are explicitly required by M1. |
| R-24 | PASS: page/scope/search navigation tests pass. |
| R-25 | PASS: existing MUTED/GREEN/RED/ACCENT contrast is 7.67/9.56/5.81/8.12 against BACKGROUND. |
| R-26 | PASS: native click tests exercise the daemon, clipboard and retry actions. |
| R-27 | PASS: empty captures, loading labels and tested inline failures retain confirmed data. |
| R-28 | PASS: no FAQ. |
| R-29 | PASS: existing neutral surfaces and semantic ink only. |
| R-30 | PASS: extends the repository's design system. |
| R-31 | PASS: row hierarchy, state ink and QR geometry have stated purposes above. |
| R-32 | PASS: existing focusable controls; Escape cancels pairing or disarms Revoke; live AX exposes phone/code. |
| R-33 | PASS: changes are in Rust source; no runtime source patching. |
| R-34 | PASS: no separate theme implementation. |
| R-35 | PASS: normal app build, native control tests, CUA captures and scanner decode completed. |
| R-36 | PASS: verified labels come from daemon facts; synthetic evidence is identified. |
| R-37 | PASS: direction and dials come from the existing app design and approved M1 plan. |
| R-38 | PASS: fixture content comes from the shared contract and is identified as synthetic. |
| Liveliness | PASS: access is the focal control; section spacing, accent and row motif follow the stated dials. |
| C-1 through C-5 | PASS: existing primitives, functional native actions, content-led sections, explicit failure states and identified fixture evidence. |
