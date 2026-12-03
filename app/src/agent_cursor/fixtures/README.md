# Native cursor proof

Captured on macOS on 2026-10-30 using this worktree's debug app and daemon.
The app ran with `--fixture` in an isolated temporary HOME. A separate AppKit
fixture supplied the target and covering window. The background coordinate
click was delivered and verified through the process rung; its response is
in [receipt.json](receipt.json).

The workspace branch was `treadle/fixture-workspace`. The app received and
displayed `fixture-workspace`, rather than the task id or full request title.

| State | On-screen cursor panels | Observed result |
|---|---:|---|
| [Uncovered](uncovered.png) | 1 | One-line short workspace label beside the arrow |
| [Covered](covered.png) | 0 | Both cursor and label hidden |
| [Uncovered again](returned.png) | 1 | Same cursor restored before the original five-second expiry |

ScreenCaptureKit composed only the fixture windows and the app's cursor panels,
using the current on-screen window ids and the target's bounds. Unrelated
desktop windows and the user's real pointer are excluded from the PNGs. These
images were visually inspected at their native 640 by 382 resolution.

The panels used level 3. Normal-level `orderWindow:relativeTo:` did not retain
cross-process adjacency on this Mac, so the renderer selected its guarded
floating fallback. A separate native probe linked the same model and renderer:
uncovered, covered, uncovered again and target closed all passed their visibility
checks. Space/minimize absence and reused ids are covered by fake-list tests;
no live Space switch is claimed.

Delivery gate:

- Hard gate PASS: app and CLI suites passed; inspected captures show one-line
  labels with no wrapping; the overlay adds no controls or fabricated content.
- Purpose gate PASS: existing task colors identify ownership; the bounded panel
  and 180 pt measured label avoid covering unrelated content.
- Liveliness PASS: existing ENERGY 1 / RHYTHM 1 / MOTION 2 remain unchanged;
  glide, click pulse and fade mark actual input and expire after five seconds.
- Craftsmanship PASS: real background delivery is recorded, cover/uncover
  behavior is visible in the captures, and closure and font widths have tests.
