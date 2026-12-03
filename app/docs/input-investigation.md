# Synthetic Unicode keystrokes on macOS

Inspected the locally installed gpui-pre-macos 0.3.9 and gpui-cn 0.7.2.

`gpui-pre-macos/src/events.rs::parse_keystroke` reads
`charactersIgnoringModifiers` to recognize special keys. For printable keys,
it then computes both `Keystroke.key` and `Keystroke.key_char` with
`chars_for_modified_key(native_event.keyCode(), ...)`. A CGEvent containing
Unicode text but keycode 0 therefore reaches the app as key `a`, text `a` on
the tested keyboard layout. The original Unicode string is already lost.

`gpui-pre-macos/src/window.rs::handle_key_event` sends that event through
GPUI's callback before Cocoa text interpretation for ordinary printable
keys. `gpui-cn/src/terminal/state.rs::on_key_down` consumes it to avoid
duplicating printable input through the IME path. `terminal/keys.rs::key`
passes `key_char` through as `KeyInput.text`; the Ghostty encoder respects
that text. A headless test verifies a key named `a` with text `ñ` emits `ñ`.

There is no safe app-level characters fallback: `KeyDownEvent` exposes the
already-normalized `Keystroke`, with neither the original NSEvent characters
nor a reliable synthetic-event marker. Intercepting printable events or
forcing all of them through text interpretation would also change real
keyboard shortcuts, terminal key protocols, dead keys and IME composition.
No such interception was added.

The platform fix belongs in `parse_keystroke`: preserve native printable
characters for the text payload while retaining the physical/layout key for
shortcuts. It needs native tests covering CGEvent Unicode strings, keyboard
layouts, Command/Control/Option chords, dead keys and marked-text input.
Registry dependencies were left unchanged under the crate-only edit rule.
