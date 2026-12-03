# Native computer-use acceptance

Use a rebuilt, signed Treadle.app and its matching daemon. Keep this task
unsettled while checking its launched fixture. Run these from the task worktree
inside a Codex worker sandbox, after the manager installs the rebuilt app.
The absolute CLI sends localhost requests to the app-owned daemon. Complete
Settings → Permissions → Set up… in the installed app first; the readiness
wait below uses Accessibility as well as Screen Recording for the PNG.
Both `cargo build` commands below require Zig 0.17.x (`brew install zig`),
including the root CLI/daemon build. Set `ZIG` for a custom installation.

```sh
cli=/Applications/Treadle.app/Contents/MacOS/treadle
export TREADLE_TASK=t50
zig version   # 0.17.x; or "$ZIG" version for a custom installation
cargo build
(cd app && cargo build --release --offline)
fixture_dir=$(mktemp -d /tmp/treadle-cua-check.XXXXXX)
app_pid=$("$cli" cua launch "$PWD/app/target/release/treadle-app" --env "TREADLE_BIN=$PWD/target/debug/treadle" -- --fixture "$fixture_dir" --screen workspace)
"$cli" cua apps
# Once this pid's window exists and its geometry settles, make the first AX query.
"$cli" cua ax --pid "$app_pid"
"$cli" cua wait --pid "$app_pid" --text Connected --timeout 30
"$cli" cua screenshot --pid "$app_pid"
```

Open the returned PNG and confirm that it contains only the fixture window,
including when another app covers it. `cua apps` reports the window size and
origin; the PNG uses one pixel per logical point. The default fixture is
1440 × 920. If it was resized, use `cua ax --frames` to find the Settings control's frame.
Grant both permissions in the installed app's setup popup before input.
Bring another application to the front before each input command and confirm
that background actions leave focus there throughout, or foreground fallback restores it afterwards.

```sh
"$cli" cua ax --pid "$app_pid"
"$cli" cua click --element <snapshot>:<settings-index> --pid "$app_pid" --mode background
# If the control has no AX action, inspect its receipt and use coordinates:
"$cli" cua click 1420 17 --pid "$app_pid" --mode background
"$cli" cua apps
```

On the first query, GPUI activates AccessKit and publishes the controls on its
next frame. `cua ax` polls every 50ms for a labelled content descendant, up to
the existing five-second deadline. That first command should return names
when GPUI publishes its accessible frame within the deadline. Check sidebar labels
including `Settled, collapsed`, the selected terminal tab, Settings, and a
Settings page such as Review. Output includes a zero-based `index` and native `role`, `label`, `value`
and `help` when supplied. An app without accessible names returns its last native
tree after the bounded wait. See `app/docs/accessibility.md` for the backend
and activation details.

For this first-query check, use only `cua apps` to observe window startup before
`cua ax`. Do not run `cua wait` first: it queries AX and warms the adapter.

The click targets the gear at the right end of the default fixture's title
bar. Confirm Settings opens. Copy its window id from `cua apps`, then close
and reopen it through real shortcuts:

```sh
settings_window=$("$cli" cua apps | python3 -c 'import json,sys; pid=int(sys.argv[1]); print(next(w["id"] for w in json.load(sys.stdin) if w["pid"]==pid and w["title"]=="Settings"))' "$app_pid")
"$cli" cua screenshot --window "$settings_window"
"$cli" cua key cmd+w --window "$settings_window"
"$cli" cua key 'cmd+,' --pid "$app_pid"
"$cli" cua wait --pid "$app_pid" --text Settings --timeout 30
"$cli" cua screenshot --pid "$app_pid"
```

Also check these native behaviors:

- The live worker row shows Controlling and the status bar identifies its task
  and target during input. A short action remains visible for five seconds. The labelled agent cursor glides, pulses and fades with it.
- A missing grant produces an error naming it. The setup dialog appears once
  per app session after a new failure and sends a notification if backgrounded.
  Not now dismisses it. Settings → Permissions → Set up… reopens it. On the first
  launch after this feature it appears unless both grants were already present.
- Each Allow… button requests the app's native grant, opens the exact matching
  macOS pane, and never toggles a setting. Change a grant manually and check
  the Granted/Missing text updates within about one second.
- After granting Screen Recording, Reopen Treadle appears. Record the project
  daemon pid and an agent pid before using it, then confirm both are unchanged
  and the conversation remains available afterwards. Use the installed app for
  this check; fixture exit intentionally stops its private fixture daemon.
- Compare `/api/cua/permissions` (daemon preflight) with Settings (app preflight).
  After a successful screenshot, inspect `capture_backend` in `treadle status
  --json`. `daemon` proves the child used Treadle's grant; `app` proves the
  app-process fallback was needed. This attribution has not been established
  by worker tests and must be recorded from this signed-app run.
- Launch a fixture under a disposable task and stop or settle that task;
  confirm its pid exits. Open a second disposable fixture independently, or
  launch it from another task. This task may read its AX tree and capture it,
  but click/type/key/scroll/drag must fail with `input_not_task_launched` and
  `retry:safe`, including after selecting it with screenshot or AX. Never use
  the user's own windows for this check. Confirm that stopping this task leaves
  the second fixture alive, then close it through its owner.
- On the owned fixture, `cmd+q`, `cmd+shift+q`, and `cmd+opt+esc` must fail with
  `shortcut_requires_force` and `retry:safe`. Check modifier aliases and order
  too. Check forced-shortcut parsing in the unit suite; do not deliver logout
  or force-quit shortcuts to the desktop. `--force` must still refuse input to
  the second fixture because it belongs to another task.
- Compare `cua ax`, `cua ax --frames`, and `cua ax --actionable` on one fixture.
  All output is compact JSON. Frames appear only when requested; actionable
  nodes keep their full-tree indexes and ancestors. Use `<snapshot>:<index>`
  from the response to open Settings, then read AX again and verify that the
  old qualified ref fails with `snapshot_mismatch` before sending input. A bare
  index remains compatible with the latest snapshot. Change a control's label
  in a test fixture and verify that its old ref fails with `stale_element`.
- Inspect `changes` in every input receipt: opening/closing Settings reports
  same-pid windows, and typing/toggling reports AX values before and after.
  A non-changing or unverified action still includes the section. Check each
  section's `available`/`truncated`; missing readback is not an empty successful
  diff. Text is clipped at 160 characters and details share a 32-item/8 KiB cap.
- Launch another fixture and send SIGTERM directly to its app pid. Within about
  one second, confirm the launching daemon has reaped the app (no zombie) and
  the fixture's private daemon has exited. The fixture supervisor watches pipe
  closure, so it must also stop its daemon if the app's parent never reaps it.
- Launch one Claude and one Codex profile with computer_use enabled and check
  the eleven MCP tools appear. Profiles without it receive no added Treadle MCP
  configuration. MCP screenshot must display the PNG itself.

Automated checks cover CLI/MCP argument parsing, coordinate offsets and bounds,
key codes, missing-grant errors, task process cleanup, external-kill reaping,
fixture shutdown with an unreaped app, permission-popup session rules, and native
component/state tests. `bash app/scripts/test.sh` also checks for leaked temporary
project daemons after the app suite. They do not replace this GUI pass.

## Background delivery and overlay fixture

Run the normal root and app suites through `treadle check` on a committed tree.
The unit suites cover ladder ordering, mode boundaries, receipts, CLI/MCP
forwarding, element/coordinate validation, cursor interpolation, duplicate
polls, pulse/fade and disconnected-session expiry. Native GUI acceptance is
an explicitly ignored test because it needs a logged-in desktop and OS grants:
`cua::native::mac::tests::background_fixture_preserves_focus_pointer_and_reports_delivery`.

After `check` builds the test executable, launch that executable through the
installed CLI's `cua launch` with `-- --ignored --exact <test-name> --nocapture`.
Choose the executable under `target/debug/deps/treadle-<hash>` whose `--list`
contains the test name. The test compiles `src/cua/fixtures/native.swift` with
xcrun/swiftc into its own temporary directory. It creates a background AppKit
fixture and a separate cover app, then checks:

- An indexed AX checkbox press and AX text replacement change the covered
  target, report `rung:ax` and verify through readback.
- A coordinate canvas click uses background events. If the OS/AppKit build
  rejects them, the test logs the unverified receipt and requires auto fallback
  to change the canvas while restoring the cover app and real pointer.
- Explicit foreground input restores both frontmost pid and CGEventGetLocation.
- Scroll returns its rung, verification and attempts, with background invariants.
- Every checked action leaves the cover app frontmost and the pointer unchanged.

To test the app connection too, launch the rebuilt app's normal isolated fixture
with `TREADLE_BIN` selecting the rebuilt CLI. Read its `treadle/.treadle/daemon.json`
marker inside the new `treadle-fixture-*/` directory. Pass these `--env` values
when launching the native test executable:

```text
TREADLE_CUA_FIXTURE_SOCKET=<fixture marker's socket>
TREADLE_CUA_FIXTURE_TASK=workspace
TREADLE_CUA_OVERLAY_PID=<rebuilt app fixture pid>
TREADLE_CUA_PROOF_DIR=<absolute temporary evidence directory>
```

This routes actions through the real task-scoped HTTP endpoint and existing
app state polling. The test captures `background-cursor.png` during repeated
background coordinate actions and `cursor-expired.png` after five idle seconds,
plus `receipts.json`. The diagnostic capture composites only the two owned
fixture windows and that app's overlay panel, cropped to the target window;
it includes no unrelated windows. Inspect both PNGs: the task-labelled cursor
must appear at the canvas point over the cover app in the first and disappear
in the second. Compare the receipt's pointer/frontmost baseline with the test's
per-action assertions. Close the rebuilt app fixture immediately after capture;
its supervisor stops the isolated daemon. The native test kills and reaps both
of its own fixture apps on success or panic.

The reviewer must repeat the mid-action capture with the rebuilt signed app.
An isolated renderer capture alone does not establish the daemon-to-app path,
and a passing portable suite does not establish OS permission attribution.

## Daemon Ghostty terminal verification (t89)

The root suite passed 251 unit tests and 32 integration tests; one existing
nested-Codex sandbox test remains ignored. The app passed 288 unit tests and
two protocol integration tests. Both compiled without Rust warnings. Runs
used `TOKIO_WORKER_THREADS=2` and `--test-threads=1` to keep fixture processes
within the worker's resource limits. The app runner's final `pgrep` check
returned 3 because this sandbox cannot read the process list; its test suites
passed, but that leak check requires a host run.

The portable snapshot test decodes only TREADLE1, with no native payload, then
replays its VT into a fresh terminal. It compares primary/alternate screen,
scrollback, cursor, working directory, origin mode, wraparound, bracketed
paste, focus reporting and cursor visibility. The formatter enables palette,
modes, scrolling region, tabstops, pwd, keyboard, cursor, style, hyperlink,
protection, kitty_keyboard and charset extras. Binary snapshots are confined
to the daemon's separate `.ghostty` companion.

Existing terminal tests changed where their vt100 assumptions no longer apply:

- Live parsers no longer have zero history or reconstruct it from raw replay.
  Tests now check retained ordering/duplicates, live limits including zero,
  unchanged state after reads, and alternate paints from the same model.
- A new subscriber receives a stateful VT export, so the natural-exit test
  compares its replayed screen instead of requiring raw-byte equality.
- Saved VT includes retained history; wake tests compare the visible screen
  rather than requiring old text to be absent from the serialized history.
- A nonempty initial frame can contain a blank terminal; test fixtures wait
  for a visible paint rather than treating any replay bytes as readiness.
- Live viewer DA/CPR/keyboard-flag/size/version replies are now discarded.
  The real websocket test expects keyboard input and exactly one daemon reply.

For the live Codex check, launch the fixture with the matching rebuilt CLI,
start Codex without a kickoff prompt, accept its fixture-folder trust dialog,
and capture its idle input bar. Compare the PNG with `treadle peek <id>` and
check the shaded background. In this worker run, Codex 0.166.0 launched in
an isolated fixture home and `peek`/`wait` reached “Ask Codex to do anything”
with bracketed paste enabled. Window captures remained at an earlier frame.
The native-control tool returned “Computer Use was not approved to use Treadle
Terminal Fixture.” The reviewer, running outside the worker sandbox, owns the
Codex shaded-input-bar capture and comparison with `peek`, plus the process-leak
check above. Per the manager's instruction, worker step 6 is complete with these
two checks handed to the reviewer; neither check is recorded as passed.
