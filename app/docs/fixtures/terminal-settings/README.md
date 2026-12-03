# Terminal settings verification

Captured on 2026-10-29 with a disposable `--fixture` project through Treadle's
computer-use CLI. The real user's configuration was not edited. The fixture
app and daemon were closed and their PIDs confirmed exited after capture.

| Capture | Evidence |
| --- | --- |
| [Terminal page](terminal-page.png) | Default colors, swatches, palette action, font and environment rows |
| [Environment and behavior](environment-behavior.png) | All environment and behavior controls, including Program default cursor options |
| [Behavior overrides](behavior-overrides.png) | COLORFGBG/COLORTERM off, bar cursor, blink off and Option as Meta off |
| [ANSI palette](ansi-palette.png) | Separate palette page with numbered colors and swatches |
| [Palette search](palette-search.png) | `ansi blue` finds normal and bright blue on the palette page |
| [Minimum window](terminal-minimum-window.png) | 720×560 client size, wrapping descriptions and labels without horizontal overflow |
| [Terminal before](terminal-before.png) | Default `#0c0f14` background, 13pt font and 48×99 PTY grid |
| [Terminal color after](terminal-color-after.png) | Same shell after the Settings background changes to `#203040` |
| [Terminal font after](terminal-font-after.png) | Same shell at 18pt and 140% line height; `stty size` changes to 24×72 |
| [Global Profiles](global-profiles.png), [project Profiles](project-profiles.png) | Configure and Delete use matching outlines and 28px heights |

Settings captures are 901×750 PNGs; the minimum-window PNG is 721×561,
including the native window edge. Workspace captures are 1441×920.

Live interaction checks:

- Edited background, font size and line height through the Settings fields;
  confirmed persistence, visible changes and the resized PTY grid.
- Reset Background through its row's Undo control and confirmed the original
  color returned before recording the before/after captures.
- Opened the installed monospace font list, the ANSI sub-page and palette
  search; used the breadcrumb to return to Terminal.
- Changed cursor style/blink, COLORTERM, COLORFGBG and Option as Meta through
  their controls. Their values were confirmed in the fixture's global file.
- Changed scrollback to 3. A request for 100 history lines returned 27 lines
  for a 24-row screen. A shell variable survived the viewer reconnect.
- Changed TERM to `vt100`. A subsequently started shell printed
  `TERM=vt100 COLORTERM=unset COLORFGBG=unset`.
- That shell had no terminal viewer and answered a fresh OSC 11 query with
  `ESC ] 11 ; rgb:2020/3030/4040 BEL`. Its reply bytes were
  `1b5d31313b7267623a323032302f333033302f3430343007`.
- Accessibility frames reported 28px for every Configure/Delete action on
  both Profiles pages. Input, switch and select labels were inspected.

Automated verification:

- CLI `cargo test --offline -- --test-threads=1`: 235 unit and 31 integration
  tests passed; one existing nested-Codex sandbox test is ignored.
- App `cargo test --offline -- --test-threads=1`: 272 unit and 2 protocol
  integration tests passed. Settings tests were rechecked after final polish.
- App `cargo build --release --offline`: passed with zero compiler warnings.
- `git diff --check`: passed.
- Strict `cargo clippy --offline --all-targets -- -D warnings` is not a clean
  repository baseline: it reports existing lints in agent launch code, daemon
  lifecycle/routes, input, project storage, tests and other unchanged code.
  The lint introduced in the new Terminal select callback was fixed. No
  unrelated lint cleanup is included in this task.
- The first parallel Settings run had three socket-fixture timeouts; the
  serial Settings run and complete serial app suite passed.

Builds used the pinned app Rust toolchain from `app/`. Temporary Zig caches
and a temporary `mktemp` wrapper kept dependency build files inside writable
temporary directories; these are not product changes.

Design checks:

- Hard gate PASS: inspected normal/minimum-size screenshots, exercised live
  controls, validation, resets and search, and checked accessible labels.
  Existing text/background pairs measure 14.48:1 (TEXT) and 7.67:1 (MUTED).
- Purpose gate PASS: existing Settings rows organize the four requested
  groups; swatches identify editable colors and the palette breadcrumb names
  the deeper page. No decorative assets or motion were added.
- Liveliness PASS: follows the documented Settings direction,
  ENERGY 1 / RHYTHM 1 / MOTION 1, with the existing selected navigation accent.
- Craftsmanship PASS: native controls, row errors, wrapping descriptions and
  consistent Profiles actions were verified in screenshots and interaction.
