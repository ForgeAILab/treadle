# Server busy fixture captures

- [Starting server popup](starting-popup.png): the kit Spinner replaces the
  title warning. The popup retains the verified stop time/reason and disables
  its Starting server button. The status bar reports the same running start.
- [Updating server popup](updating-popup.png): the title says Updating server…,
  while both the popup and status bar say Reattaching terminals…. The banner
  retains Details, Update server and Later, with duplicate update activation
  disabled. The popup offers only Details.
- [Update details](update-details.png): activating the popup's Details button
  closes the popup and opens the existing dialog, showing phase `attaching`
  and the fixture's host/terminal inventory. Escape dismisses it.

These are isolated `--fixture` release launches at the default 1440 by 920
workspace size. Both fixtures were closed after capture. No live project or
agent was started. The starting fixture stops its private server after four
seconds and holds the existing start flag for a deterministic capture; it
does not attempt a real recovery.

From the worktree root, build and launch the running-start fixture:

```sh
mkdir -p /tmp/t852-server-busy-mark
'/Applications/Treadle.app/Contents/MacOS/treadle' cua launch app/target/release/treadle-app \
  --build 'cargo build --offline --manifest-path Cargo.toml && cargo build --release --offline --manifest-path app/Cargo.toml' \
  --env TREADLE_BIN="$PWD/target/debug/treadle" \
  -- --fixture /tmp/t852-server-busy-mark --projects 1 --server starting
```

Wait for Starting server…, use `cua ax --pid <pid> --frames --actionable`,
then activate the named title button with
`cua click --pid <pid> --element <snapshot>:<index>`. Capture with
`cua screenshot --pid <pid>` and close with `cua close <pid>`.
Native accessibility activation opened the start popup in this run.

Reuse the built app for the update fixture:

```sh
'/Applications/Treadle.app/Contents/MacOS/treadle' cua launch app/target/release/treadle-app \
  --env TREADLE_BIN="$PWD/target/debug/treadle" \
  --env TREADLE_FIXTURE_UPDATE=attaching \
  -- --fixture /tmp/t852-server-busy-mark --projects 1
```

Open the title popup, capture it, activate its Details button and capture the
dialog. In this run the inactive app initially exposed only window controls
through accessibility; a foreground pointer click on the title button opened
the popup and populated its accessibility tree. Details activation and Escape
were then verified through native input.

The launch-time spawn remains unchanged: `main` calls `ensure_machine()` before
creating a GPUI window, and the new endpoint/lease is unavailable until its
marker is published. Showing that interval would need a startup lifecycle
change or an additional pre-lease fact. Manual and automatic starts use the
existing `ServerStatus.starting` without adding a connection state.

Native regression coverage is in `ui/window_chrome/server_tests.rs` and
`ui/daemon_update.rs`: manual/automatic starts, duplicate blocking, start
failure/retry, all pending update phases, Reconnecting during detachment,
legacy restart, popup Details, completion, failure, and agreement between the
title, banner and status bar. Existing keyboard/Escape and inert Connected
tests also pass in the focused check.

Visual checks:

- Hard gate PASS: both captured popups fit the window, state text is readable,
  start activation disables during work, and Details/Escape were exercised.
- Purpose gate PASS: the existing Spinner replaces the status glyph to expose
  active work; existing Button, POPOVER, TEXT/MUTED and spacing tokens are reused.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 preserve the compact native
  workbench; the kit's progress motion identifies ongoing work.
- Quality locks PASS: no new visual tokens or decorative assets; phase details
  stay in the popup, and native tests verify the connection and failure states.
