# Ghostty 1.4 upgrade review

Compared the local Cargo registry sources for gpui-cn 0.7.2 and 0.8.0,
including the entire `src/terminal/` tree. Cargo metadata resolves gpui-kit
0.8.1, GPUI Fast 0.1.12, and ghostty-vt/ghostty-vt-sys
`0.8.0+ghostty.1.4.0-main.83fb956`. The embedded Ghostty revision is
`83fb95624b0439ee660c2679b43b38c8b63769cd`, a 1.4.0-main snapshot rather than
the release tag itself.

## Changes relevant to Treadle

| Area | Registry source comparison and effect |
| --- | --- |
| GPUI backend | gpui-kit alone defaults to gpui-pre 0.3.10. gpui-cn 0.8.0 enables its new default `gpui-fast` feature, selecting Fast throughout the app. Kit test support forwards to that backend; direct gpui-pre test types do not match. |
| Default keys | Bindings are unchanged. macOS Cmd-K still invokes Clear; Cmd-C/V/A, Shift-page/home/end/arrow scrolling, and Cmd-plus/minus/zero remain. Zoom chords now use static strings. Treadle still extends `default_key_bindings()` in `menu_bar::bindings`. |
| Input, IME, paste | `keys`, `ime`, and input encoders keep the same runtime policy. `TerminalState::send_keystroke` now parses with the platform OS via `parse_with_os`. Native events, marked-text handling, commit handling, plain paste newline conversion, and bracketed paste code are unchanged. Fast supplies a different platform implementation, so native IME needs a manual check. |
| Protocols | The adapter's `core.rs` and `engine.rs` are identical. Kitty flags/key encoding, device attributes, status/cursor reports, size reports, colors, XTGETTCAP and XTVERSION remain delegated to Ghostty. XTVERSION now identifies `gpui-cn 0.8.0`; the underlying VT implementation changed. |
| Clipboard | OSC 52 writes still become clipboard-write events. Reads stay denied: ghostty-vt installs no clipboard-read callback, and the Ghostty C API defaults a missing callback to denial. There is no adapter path that reads the system clipboard for a terminal query. Integration tests check BEL- and ST-terminated reads produce no reply, followed by a DSR completion marker. |
| Scrolling | Wheel handling moved from a bubbling `on_scroll_wheel` listener to a canvas hitbox listener in the capture phase, using `ScrollEvent`. It claims wheel events over the terminal before they reach surrounding scroll content. Check nested panes and full-screen mouse-reporting programs. |
| Scrollback and selection | `options.rs`, `selection.rs`, frame/geometry code, engine/core, stream and parking code are unchanged. The default stays 10,000,000 scrollback bytes, without a line cap. The existing cold-preview scroll/copy regression passes with the new VT. |
| Called APIs | No terminal API Treadle calls was removed or renamed. The private wheel event type changed. Bounds helpers used by other gpui-cn components moved into gpui-base; the release build verifies the app's call sites. |

The Settings test backend mismatch is fixed through the Kit facade. No terminal
adapter source change was needed. `tests/terminal_protocols.rs` checks clipboard
read denial, Kitty push/query/pop negotiation, status replies, and XTVERSION
against the embedded engine without touching the user's clipboard.

The full suite also exposed an Objective-C debug type-checking failure when
comparing Swift-backed notification identifiers. That test now compares their
string contents, preserving its uniqueness assertion. Daemon fixtures require
a root debug CLI built at the same Git commit as the app's test binary.

## Manual checks for the manager

Use the isolated fixture described in [DESIGN.md](../DESIGN.md), plus a live
terminal for keyboard and protocol checks. These checks are pending; headless
tests and a signed bundle build do not verify native input or painting.

- Rendering: resize panes and windows, toggle the dock, change font size and
  display scale; check cursor, colors, wrapping, and retained snapshots.
- CJK and emoji: wide characters, combining marks, joined emoji, selection and
  copy across wraps; confirm cell alignment and cursor placement.
- IME: compose Japanese/Chinese text, move/cancel the marked range, commit once,
  switch focus, and repeat while waking a frozen terminal.
- Paste: plain and bracketed multiline text, a large paste, Cmd-V and the native
  Edit menu; ensure one delivery and correct line endings.
- Claude: Shift+Enter inserts a newline; Enter submits; repeat with Kitty
  keyboard negotiation active and after returning to a shell.
- Scrolling and selection: trackpad and wheel over nested terminal panes,
  scrollback while output arrives, Shift-scroll keys, drag selection and copy,
  full-screen mouse reporting and Shift's selection bypass. Check Cmd-K Clear.
- Protocol probes: Kitty flag query/push/pop, primary/secondary DA, DSR and
  cursor position, XTGETTCAP, XTVERSION, window/cell pixel reports, and color
  queries; confirm replies reach the program once without appearing as text.
- Clipboard: copy a disposable sentinel, query OSC 52 with both BEL and ST
  terminators and confirm no contents are returned. Check OSC 52 writes and
  Cmd-C/Cmd-V still work with disposable text.

## Sandbox verification environment

The sandbox required `ZIG_GLOBAL_CACHE_DIR` under `app/target`, a writable Cargo
cache there for newly downloaded test dependencies, and a temporary `mktemp`
shim on PATH that directs Ghostty's bare `mktemp -d` calls into `/tmp`. macOS's
default temporary directory was not writable, even with `TMPDIR` set. These are
local build aids, not bundled files or source patches. Zig itself came from
Homebrew at version 0.17.0.
