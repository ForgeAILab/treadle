# Server recovery fixture captures

- [Stopped popup](stopped-popup.png): the red TriangleAlert replaces the title
  bar dot. Its state-only label opens the right-aligned popup with the verified
  stop time, reason and Start server button. The status bar remains unchanged.
- [Connected after Start server](connected.png): the existing green dot and
  static label return, and the popup disappears.

Build the CLI and app from the same committed tree, then launch through Treadle:

```sh
mkdir -p /tmp/t843-server-stopped-popup
'/Applications/Treadle.app/Contents/MacOS/treadle' cua launch app/target/debug/treadle-app \
  --build 'cargo build --offline --manifest-path Cargo.toml && cargo build --offline --manifest-path app/Cargo.toml' \
  --env TREADLE_BIN="$PWD/target/debug/treadle" \
  -- --fixture /tmp/t843-server-stopped-popup --projects 1 --server stopped
```

Wait for Server stopped, inspect the fixture's AX tree, then activate the named
title-bar button. Native accessibility activation and a foreground pointer
activation opened the popup; Escape dismissed it. Activating the popup's Start
server button showed a spinner and the accessible Starting label before the
server returned to Connected. Each fixture was closed immediately after capture.
Background coordinate delivery was not consistently verified by the input tool.

Visual review at the fixture's 1440px desktop size found no clipping: the 252px
popup stays inside the right edge, the warning uses the existing Changes glyph,
and reason/time appear only inside the popup at the top right. The stopped
label uses MUTED for text contrast; its triangle uses RED. Reconnecting retains
AMBER. Existing POPOVER, Button, ErrorMark and spacing tokens are reused.
ENERGY 1 / RHYTHM 1 / MOTION 1: the recovery action is the popup's focal control.

Regression coverage lives in `server_lease.rs` and
`ui/window_chrome/server_tests.rs`: foreign app quit, shutdown, the ten-minute
limit, shared-action dispatch, duplicate blocking, retry, hover-only errors,
keyboard activation, Escape and Connected remaining inert.
