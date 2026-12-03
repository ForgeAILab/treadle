# Agent cursor

This module follows the compact workbench in `app/DESIGN.md`.
ENERGY 1 / RHYTHM 1 / MOTION 2. Motion identifies an agent's action without
moving the user's pointer: a 150 ms glide, a 450 ms click pulse and a 300 ms
fade ending five seconds after input finishes.

The arrow tip marks the action's screen point. The workspace's display label
identifies the owner without relying on colour. The daemon resolves a guest to
its workspace, then sends the workspace's explicit label, or its branch without
`treadle/`, in the action point. A missing branch falls back to the workspace id;
the Default workspace uses `Default`. Request titles never become cursor text.
The task hashes into the existing ACCENT,
GREEN and AMBER palette; dark ink outlines the arrow and labels for contrast.
The label uses the existing 11 pt system detail font, 4 pt corners and a compact
18 pt height. CoreText measures the same font that CATextLayer renders, including
the side padding. Width rounds up to a whole point and stays within 180 pt.
Whitespace is flattened and wrapping is disabled. Long names keep their first
and last slash-separated or hyphen-separated components with a middle ellipsis;
when those cannot fit, shortening keeps characters at both ends. This preserves
recognisable names while keeping the cursor compact.

Each target window gets a separate, bounded, transparent panel. It has no shadow,
ignores mouse events and cannot activate. Action points carry the delivered
window number and owning PID; the PID also protects against reused window ids.
The panel first uses normal level and `orderWindow:relativeTo:` immediately above
the target. If the resulting CGWindowList order does not confirm adjacency,
that panel uses the floating level (3) with the same visibility guard. The live
native check on this Mac used this fallback; cross-process relative ordering
did not stick. There is no level-1000 screen-wide overlay.

Every animation tick queries the front-to-back on-screen CGWindowList. A cursor
and its label hide together if any earlier occluding window contains its action
point or interpolated arrow tip. Our own panels, zero-alpha windows and the
Dock's transparent level-20 desktop host do not count as covers; application
windows, floating panels and menus do. A target absent from the on-screen list
(closed, minimized or on another Space), or moved away from the action point,
also hides the cursor. Visibility failure hides rather than guessing. Joining
Spaces lets the panel accompany an on-screen full-screen target, but never
bypasses this guard. Uncovering restores the cursor within its original fade
deadline, without replaying the pulse or extending the five-second lifetime.

There are no interactive controls. Empty state hides the panel; expired or
disconnected sessions disappear within five seconds. Repeated state polls do
not replay the pulse or restart a glide. Each project endpoint and task has
its own track. Screen geometry is recomputed so displays with negative origins
and different arrangements use the same global coordinate system as CGEvent.

The model tests cover interpolation, repeated state, pulse, fade, disconnect,
session cleanup, target changes, fake window order, cover/uncover, closure,
off-Space absence, PID reuse and desktop hosts. Label tests cover daemon label
precedence, guest ownership, component shortening, Unicode, whitespace and real
font widths. Native proof must capture the uncovered and covered target, and
verify restoration, closure, ordering level and unchanged pointer/focus.

The [native fixture proof](fixtures/README.md) records the app captures and
observed fallback behavior.
