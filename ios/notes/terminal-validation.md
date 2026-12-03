# I3 terminal verification

The committed-tree gate is `treadle check`, which selects
`bash ios/scripts/check.sh`. Its reusable result belongs to the task board and
the checked tree; this note is committed before that single gate invocation.

Focused evidence on iPhone 16 / iOS 18.6, Xcode 27:

- 14 TerminalSessionTests passed: guarded keys, one-shot Ctrl, keyboard bytes,
  no local echo, paste confirmation, clipboard/query suppression, Type/Mac
  takeover, exact 60-second idle boundary, resize debounce/clamp, larger Mac
  grids, fresh reconnect without input replay, hidden-view deallocation,
  revocation, departure during takeover and saved-terminal opening.
- TerminalSessionSmokeTests passed with one view/subscription while selected
  and zero after stopping. TerminalScreenTests passed after actual SwiftUI
  navigation removal, with the keyboard present and assertions that Type
  resets Watch zoom without leaving a transformed or displaced grid.
- Four TerminalSpikeTests passed: C0 replay/split Unicode, actual disposable
  daemon export/live frames, alternate screen/scrollback and fixture capture.
  An earlier combined focused invocation passed 17 tests. The new departure
  and saved-terminal cases then passed in the final 14-case session run.
- `python3 ios/Tests/Terminal/capture-daemon.py` regenerated the real daemon
  capture successfully: 6,554-byte export and 37/28-byte live frames. It owns
  its temporary home, repository, daemon and shell and cleans them up.

The final gate additionally includes an IME marked-text fixture: composition
updates send no bytes; unmarking commits the composed Japanese text once.

Inspected simulator PNGs, all captured under `/private/tmp` before copying:

- [Real daemon export/live output](../Tests/Terminal/Evidence/terminal-spike.png)
- [Light Watch with the remote 20 × 6 grid](../Tests/Terminal/Evidence/terminal-watch-light.png)
- [Dark Type, largest accessibility text and keyboard](../Tests/Terminal/Evidence/terminal-type-dark-large.png)

The first and third captures are also attached to the task board. SwiftTerm's
per-revision build plugin approval was completed through Xcode. The normal
validation path works without changing the foundation check or disabling
plugin validation globally.

This is representative simulator coverage against C0 exchanges and disposable
daemon output. I4 owns composition with the concurrently implemented D1/M1
flows and the physical-device pass. No physical-phone CPU/memory claim is made.
Notes live outside `Treadle/` so they cannot collide as bundled app resources.

## Design delivery gate

Scope: terminal chrome and host behavior, under the existing ios/DESIGN.md.
Terminal cell colors/content remain the daemon's VT data. The screen is a
work destination for agent supervision, with ENERGY 1 / RHYTHM 1 / MOTION 1.

- R-02 PASS: new UI copy uses ordinary punctuation.
- R-03 PASS: inspected light and largest-text dark captures; grid and accessory
  overflow stay within their intentional pan/scroll containers.
- R-17 PASS: dimensions and ownership come from control responses; no invented statistics.
- R-18 PASS: no testimonials or personal imagery.
- R-23 PASS: only the task's specified Watch/Type, keys, paste and Close controls.
- R-24 PASS: Close dismisses the real destination; no placeholder navigation.
- R-25 PASS: native label/system surfaces follow the approved design; metadata
  uses its documented 9.3:1 adaptive ink. Remote VT colors are preserved.
- R-26 PASS: fixture tests exercise the controls' input/control handlers.
- R-27 PASS: loading/unavailable/reconnecting/revoked states are explicit; an
  empty remote grid remains an empty terminal rather than invented output.
- R-28 PASS: no FAQ.
- R-32 PASS: native controls retain keyboard focus; terminal special keys use
  SwiftTerm's keyboard path or the daemon's named-key path.
- R-33 PASS: UI behavior is authored in the Swift sources; no UI patch script.
- R-34 PASS: inspected light Watch and dark largest-text Type captures.
- R-35 PASS: built and ran app-hosted workflows and inspected composed captures.
- R-36 PASS: no security, compliance or performance claims in the screen.
- R-37 PASS: existing ios/DESIGN.md supplies direction and all three dials.
- R-38 PASS: fixture captures identify fixture content; production status is daemon-owned.
- R-01 PASS: no decorative gradient or glow.
- R-04 PASS: SF Symbol arrows send the indicated key; terminal symbol identifies the resource.
- R-06 PASS: monospaced body is confined to the actual terminal.
- R-07 PASS: no decorative grid or pattern.
- R-08 PASS: arrows are executable terminal keys, not CTA decoration.
- R-09 PASS: the native segmented control selects Watch/Type; no badges.
- R-10 PASS: no custom glass surfaces.
- R-12 PASS: no custom shadows.
- R-13 PASS: no glow.
- R-14 PASS: no feature cards.
- R-19 PASS: only system navigation/keyboard/presentation motion.
- R-22 PASS: no illustrations.
- Dials PASS: calm native controls and no custom animation match 1/1/1.
- Focal point PASS: terminal grid is the primary content in both captures.
- Whitespace PASS: 4/8/16 pt system spacing separates connection, mode and grid.
- Accent PASS: native blue identifies actions.
- Motif PASS: system words and flat full-width controls follow the existing companion UI.
- Design read PASS: recorded in ios/DESIGN.md and the integration notes.
- C-1 PASS: integration notes explain type, spacing, surfaces and authorization hierarchy.
- C-2 PASS: every control connects to guarded session behavior.
- C-3 PASS: every visible section serves connection, control or terminal input.
- C-4 PASS: light/dark, largest text, keyboard, reconnect and teardown were exercised.
- C-5 PASS: verified state and measured test/capture evidence only.
- R-05 PASS: a terminal destination follows its data, with no marketing template.
- R-11 PASS: native segmented/button geometry, no decorative capsule containers.
- R-15 PASS: Watch, Type, Paste, Close and Reconnect state their actions.
- R-16 PASS: no marketing buzzwords.
- R-20 PASS: existing Treadle typography, native surfaces and factual control state.
- R-21 PASS: chrome follows system appearance; terminal colors follow the daemon.
- R-29 PASS: system neutral surfaces plus the established blue action accent.
- R-30 PASS: no borrowed brand layout.
- R-31 PASS: design reasons are recorded in the integration notes.
